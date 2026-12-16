use crate::pipeline::{
    AppServices, TranslateOpts, ocr_to_overlay_patches, recognize_image, translate_with_cache,
    vlm_refine_overlay, vlm_refine_text,
};
use crate::ui::overlay::OverlayPatch;
use image::RgbaImage;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use waylens_core::{ContextBuffer, LogicalRect, OutputGeometry, WatchOutputMode};
use waylens_ocr::{FrameFingerprint, text_similarity};
use waylens_wayland::WaylandCapturer;

#[derive(Debug)]
pub enum WatchUpdate {
    Status(String),
    SubtitleUpdate {
        source: String,
        translated: String,
        status: String,
    },
    OverlayUpdate {
        patches: Vec<OverlayPatch>,
        status: String,
    },
    #[allow(dead_code)]
    PausedChanged,
    Stopped,
}

#[derive(Clone)]
pub struct WatchControl {
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    output_mode: Arc<Mutex<WatchOutputMode>>,
    context: Arc<Mutex<ContextBuffer>>,
    vlm_requested: Arc<AtomicBool>,
    force_refresh: Arc<AtomicBool>,
    wake: Arc<Notify>,
}

impl WatchControl {
    pub fn toggle_pause(&self) -> bool {
        let next = !self.paused.load(Ordering::Relaxed);
        self.paused.store(next, Ordering::Relaxed);
        self.wake.notify_one();
        next
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    pub fn set_output_mode(&self, mode: WatchOutputMode) {
        *self.output_mode.lock().unwrap() = mode;
        self.force_refresh.store(true, Ordering::Relaxed);
        self.wake.notify_one();
    }

    pub fn output_mode(&self) -> WatchOutputMode {
        *self.output_mode.lock().unwrap()
    }

    pub fn clear_context(&self) {
        self.context.lock().unwrap().clear();
    }

    pub fn request_vlm_once(&self) {
        self.vlm_requested.store(true, Ordering::Relaxed);
        self.wake.notify_one();
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
        self.wake.notify_one();
    }
}

pub fn spawn_watch_loop(
    svc: AppServices,
    output: OutputGeometry,
    region: LogicalRect,
    initial_mode: WatchOutputMode,
) -> (WatchControl, async_channel::Receiver<WatchUpdate>) {
    let ctx_turns = svc.config.read().unwrap().watch.context_turns;
    let ctrl = WatchControl {
        paused: Arc::new(AtomicBool::new(false)),
        stopped: Arc::new(AtomicBool::new(false)),
        output_mode: Arc::new(Mutex::new(initial_mode)),
        context: Arc::new(Mutex::new(ContextBuffer::new(ctx_turns))),
        vlm_requested: Arc::new(AtomicBool::new(false)),
        force_refresh: Arc::new(AtomicBool::new(true)),
        wake: Arc::new(Notify::new()),
    };

    let (tx, rx) = async_channel::unbounded();
    let loop_ctrl = ctrl.clone();
    let rt = svc.rt.clone();

    rt.spawn(async move {
        let capturer_slot: Arc<Mutex<Option<WaylandCapturer>>> = Arc::new(Mutex::new(None));
        let mut prev_fp: Option<FrameFingerprint> = None;
        let mut stable_frame: Option<RgbaImage> = None;
        let mut dirty_since: Option<Instant> = None;
        let mut last_ocr_text = String::new();

        while !loop_ctrl.stopped.load(Ordering::Relaxed) {
            let watch_cfg = svc.config.read().unwrap().watch.clone();
            let interval = Duration::from_millis(watch_cfg.interval_ms.max(150));

            if loop_ctrl.vlm_requested.swap(false, Ordering::Relaxed) {
                let _ = tx.send(WatchUpdate::Status("VLM 精翻中...".into())).await;
                if let Some(frame_img) =
                    capture_with_reusable(&capturer_slot, &output, region).await
                {
                    let ctx = loop_ctrl.context.lock().unwrap().snapshot();
                    match loop_ctrl.output_mode() {
                        WatchOutputMode::Subtitle => {
                            match vlm_refine_text(&svc, &frame_img, &ctx).await {
                                Ok((tr, st)) => {
                                    let _ = tx
                                        .send(WatchUpdate::SubtitleUpdate {
                                            source: "[VLM 识图]".into(),
                                            translated: tr,
                                            status: st,
                                        })
                                        .await;
                                }
                                Err(e) => {
                                    let _ = tx
                                        .send(WatchUpdate::Status(format!("VLM 失败: {e}")))
                                        .await;
                                }
                            }
                        }
                        WatchOutputMode::Overlay => {
                            match vlm_refine_overlay(&svc, &frame_img, &output, region, &ctx).await
                            {
                                Ok((patches, st)) => {
                                    let _ = tx
                                        .send(WatchUpdate::OverlayUpdate {
                                            patches,
                                            status: st,
                                        })
                                        .await;
                                }
                                Err(e) => {
                                    let _ = tx
                                        .send(WatchUpdate::Status(format!("VLM 失败: {e}")))
                                        .await;
                                }
                            }
                        }
                    }
                }
            }

            if !loop_ctrl.paused.load(Ordering::Relaxed)
                && let Some(frame_img) = capture_with_reusable(&capturer_slot, &output, region).await
            {
                let forced = loop_ctrl.force_refresh.swap(false, Ordering::Relaxed);
                let curr_fp = FrameFingerprint::from_rgba(&frame_img);
                let diff = prev_fp.as_ref().map(|p| p.diff(&curr_fp)).unwrap_or(1.0);
                prev_fp = Some(curr_fp);

                let should_process = if forced {
                    stable_frame = Some(frame_img);
                    dirty_since = None;
                    true
                } else if diff >= watch_cfg.diff_threshold {
                    if dirty_since.is_none() {
                        dirty_since = Some(Instant::now());
                    }
                    stable_frame = Some(frame_img);
                    if dirty_since
                        .map(|t| t.elapsed().as_millis() as u64 >= watch_cfg.debounce_ms * 3)
                        .unwrap_or(false)
                    {
                        dirty_since = None;
                        true
                    } else {
                        false
                    }
                } else if let Some(t) = dirty_since {
                    if t.elapsed().as_millis() as u64 >= watch_cfg.debounce_ms {
                        stable_frame = Some(frame_img);
                        dirty_since = None;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                };

                if should_process && let Some(img) = stable_frame.take() {
                    match recognize_image(&svc, img.clone()).await {
                        Ok(ocr_res) => {
                            let curr_text = ocr_res.full_text();
                            if !curr_text.trim().is_empty() {
                                let sim = text_similarity(&last_ocr_text, &curr_text);
                                if forced || sim < watch_cfg.text_similarity_threshold {
                                    last_ocr_text = curr_text.clone();
                                    let ctx = loop_ctrl.context.lock().unwrap().snapshot();
                                    match loop_ctrl.output_mode() {
                                        WatchOutputMode::Subtitle => {
                                            let (sl, tl, bid) = {
                                                let cfg = svc.config.read().unwrap();
                                                (
                                                    cfg.general.default_source_lang.clone(),
                                                    cfg.general.default_target_lang.clone(),
                                                    cfg.general.default_text_backend.clone(),
                                                )
                                            };
                                            match translate_with_cache(
                                                &svc,
                                                &curr_text,
                                                TranslateOpts {
                                                    source_lang: &sl,
                                                    target_lang: &tl,
                                                    backend_id: &bid,
                                                    mode: "watch",
                                                    allow_auto_copy: true,
                                                },
                                                &ctx,
                                            )
                                            .await
                                            {
                                                Ok((tr, st)) => {
                                                    loop_ctrl
                                                        .context
                                                        .lock()
                                                        .unwrap()
                                                        .push(curr_text.clone(), tr.clone());
                                                    let _ = tx
                                                        .send(WatchUpdate::SubtitleUpdate {
                                                            source: curr_text,
                                                            translated: tr,
                                                            status: format!(
                                                                "OCR {}ms | {st}",
                                                                ocr_res.elapsed_ms
                                                            ),
                                                        })
                                                        .await;
                                                }
                                                Err(e) => {
                                                    let _ = tx
                                                        .send(WatchUpdate::Status(format!(
                                                            "翻译错误: {e}"
                                                        )))
                                                        .await;
                                                }
                                            }
                                        }
                                        WatchOutputMode::Overlay => {
                                            match ocr_to_overlay_patches(
                                                &svc, &img, &ocr_res, &output, region, &ctx,
                                            )
                                            .await
                                            {
                                                Ok((patches, st)) => {
                                                    let joined: String = patches
                                                        .iter()
                                                        .map(|p| p.translated_text.as_str())
                                                        .collect::<Vec<_>>()
                                                        .join(" ");
                                                    if !joined.is_empty() {
                                                        loop_ctrl
                                                            .context
                                                            .lock()
                                                            .unwrap()
                                                            .push(curr_text, joined);
                                                    }
                                                    let _ = tx
                                                        .send(WatchUpdate::OverlayUpdate {
                                                            patches,
                                                            status: st,
                                                        })
                                                        .await;
                                                }
                                                Err(e) => {
                                                    let _ = tx
                                                        .send(WatchUpdate::Status(format!(
                                                            "覆盖更新错误: {e}"
                                                        )))
                                                        .await;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            let _ = tx
                                .send(WatchUpdate::Status(format!("OCR 错误: {e}")))
                                .await;
                        }
                    }
                }
            }

            tokio::select! {
                _ = tokio::time::sleep(interval) => {}
                _ = loop_ctrl.wake.notified() => {}
            }
        }

        let _ = tx.send(WatchUpdate::Stopped).await;
    });

    (ctrl, rx)
}

async fn capture_with_reusable(
    slot: &Arc<Mutex<Option<WaylandCapturer>>>,
    output: &OutputGeometry,
    region: LogicalRect,
) -> Option<RgbaImage> {
    let slot = slot.clone();
    let out = output.clone();
    tokio::task::spawn_blocking(move || {
        let mut guard = slot.lock().unwrap();
        if guard.is_none() {
            match WaylandCapturer::connect() {
                Ok(cap) => *guard = Some(cap),
                Err(err) => {
                    tracing::warn!(error = %err, "failed to connect WaylandCapturer");
                    return None;
                }
            }
        }
        let res = guard
            .as_mut()
            .expect("capturer present")
            .capture_region(&out, region);
        match res {
            Ok(img) => Some(img),
            Err(err) => {
                tracing::warn!(error = %err, "screencopy failed; resetting persistent capturer");
                *guard = None;
                None
            }
        }
    })
    .await
    .ok()
    .flatten()
}
