use crate::pipeline::{
    AppServices, TranslateOpts, ensure_ocr_engine, maybe_unload_idle_ocr, ocr_to_overlay_patches,
    recognize_image, translate_with_cache, vlm_refine_overlay, vlm_refine_text,
};
use crate::tray::spawn_tray;
use crate::ui::card::{CardCallbacks, CardInit, TranslationCardHandle, show_translation_card};
use crate::ui::history::show_history_window;
use crate::ui::overlay::{OverlayCallbacks, OverlayHandle, show_in_place_overlay};
use crate::ui::preferences::show_preferences_window;
use crate::ui::selector::open_region_selector;
use crate::ui::style::install_css;
use crate::ui::subtitle::{SubtitleCallbacks, SubtitleHandle, show_subtitle_bar};
use crate::ui::watch_frame::{WatchFrameCallbacks, WatchFrameHandle, show_watch_frame};
use crate::watcher::{WatchControl, WatchUpdate, spawn_watch_loop};
use anyhow::Result;
use gtk4::glib;
use gtk4::prelude::*;
use image::RgbaImage;
use notify::{EventKind, RecursiveMode, Watcher};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use waylens_core::{
    AppConfig, LogicalRect, OutputGeometry, WatchOutputMode, config_path, db_path, models_dir,
    socket_path,
};
use waylens_ipc::{IpcCommand, IpcResponse, serve};
use waylens_ocr::{ModelManager, OcrEngine};
use waylens_storage::{StorageDb, load_or_init_config, save_config};
use waylens_translate::TranslatorRegistry;
use waylens_wayland::{
    capture_output, capture_output_region, copy_to_clipboard, read_selection_or_clipboard,
};

pub(crate) enum UiEvent {
    Capture,
    Selection,
    Overlay,
    Watch,
    ToggleWatchPause,
    StopWatch,
    CloseOverlay,
    OpenSettings,
    OpenHistory,
    OpenGlossary,
    ReloadConfig,
    Shutdown,
}

#[derive(Default)]
struct UiSessions {
    overlay: Option<OverlayHandle>,
    watch: Option<ActiveWatchUi>,
}

struct ActiveWatchUi {
    ctrl: WatchControl,
    frame: WatchFrameHandle,
    subtitle: Option<SubtitleHandle>,
    overlay: Option<OverlayHandle>,
    output: OutputGeometry,
}

pub fn run_daemon() -> Result<()> {
    let cfg = load_or_init_config(&config_path())?;
    let registry = Arc::new(TranslatorRegistry::from_config(&cfg)?);
    let db = Arc::new(StorageDb::open(&db_path())?);
    if let Ok(pruned) = db.history_prune_older_than(cfg.general.history_retention_days)
        && pruned > 0
    {
        tracing::info!(pruned, "pruned expired history entries");
    }
    let rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?,
    );

    let svc = AppServices {
        config: Arc::new(RwLock::new(cfg.clone())),
        registry: Arc::new(RwLock::new(registry)),
        db,
        ocr: Arc::new(tokio::sync::Mutex::new(None)),
        last_ocr_used: Arc::new(Mutex::new(None)),
        last_self_save: Arc::new(Mutex::new(Instant::now() - Duration::from_secs(10))),
        rt: rt.clone(),
    };

    // Periodically unload idle CUDA OCR sessions when configured.
    let idle_svc = svc.clone();
    rt.spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(30));
        loop {
            ticker.tick().await;
            maybe_unload_idle_ocr(&idle_svc).await;
        }
    });

    // Pre-warm OCR models in background if already downloaded.
    let warm_svc = svc.clone();
    rt.spawn(async move {
        let mgr = ModelManager::new(
            models_dir(),
            warm_svc.config.read().unwrap().ocr.model_pack.clone(),
        );
        let status = mgr.status();
        if status.ready {
            let ocr_cfg = warm_svc.config.read().unwrap().ocr.clone();
            match tokio::task::spawn_blocking(move || OcrEngine::load(&status, &ocr_cfg)).await {
                Ok(Ok(engine)) => {
                    *warm_svc.ocr.lock().await = Some(Arc::new(engine));
                    tracing::info!("OCR engine pre-warmed");
                }
                Ok(Err(e)) => tracing::warn!(error = %e, "failed to pre-warm OCR engine"),
                Err(e) => tracing::warn!(error = %e, "OCR pre-warm task panicked"),
            }
        } else {
            tracing::info!(
                missing = ?status.missing,
                "OCR models not present yet; run `waylens models download` or trigger capture"
            );
        }
    });

    let (ui_tx, ui_rx) = async_channel::unbounded::<UiEvent>();

    let tray_holder = Arc::new(tokio::sync::Mutex::new(None));
    if cfg.general.enable_tray {
        let tray_tx = ui_tx.clone();
        let holder = tray_holder.clone();
        rt.spawn(async move {
            *holder.lock().await = spawn_tray(tray_tx).await;
        });
    }

    // Watch config.toml directory for external edits and trigger hot-reload.
    let _watcher_guard = start_config_watcher(ui_tx.clone(), svc.last_self_save.clone());

    let ipc_svc = svc.clone();
    let ipc_tx = ui_tx.clone();
    rt.spawn(async move {
        let sock = socket_path();
        if let Err(err) = serve(&sock, move |cmd| {
            let s = ipc_svc.clone();
            let tx = ipc_tx.clone();
            async move { handle_ipc(s, tx, cmd).await }
        })
        .await
        {
            tracing::error!(error = %err, "IPC server terminated");
        }
    });

    let app = libadwaita::Application::builder()
        .application_id("io.github.waylens.daemon")
        .flags(gtk4::gio::ApplicationFlags::NON_UNIQUE)
        .build();

    let svc_ui = svc.clone();
    app.connect_activate(move |adw_app| {
        install_css();
        let gtk_app: &gtk4::Application = adw_app.upcast_ref();
        let hold = gtk_app.hold();
        let app_ref = gtk_app.clone();
        let s = svc_ui.clone();
        let rx = ui_rx.clone();
        let sessions = Rc::new(RefCell::new(UiSessions::default()));

        glib::spawn_future_local(async move {
            let _hold = hold;
            while let Ok(evt) = rx.recv().await {
                match evt {
                    UiEvent::Capture => start_capture_flow(&app_ref, &s, &sessions),
                    UiEvent::Selection => start_selection_flow(&app_ref, &s),
                    UiEvent::Overlay => start_overlay_flow(&app_ref, &s, &sessions),
                    UiEvent::Watch => start_watch_flow(&app_ref, &s, &sessions),
                    UiEvent::ToggleWatchPause => {
                        if let Some(w) = &sessions.borrow().watch {
                            let paused = w.ctrl.toggle_pause();
                            w.frame.set_paused(paused);
                            if let Some(sub) = &w.subtitle {
                                sub.set_paused(paused);
                            }
                        }
                    }
                    UiEvent::StopWatch => stop_active_watch(&sessions),
                    UiEvent::CloseOverlay => {
                        if let Some(ov) = sessions.borrow_mut().overlay.take() {
                            ov.close();
                        }
                    }
                    UiEvent::OpenSettings => {
                        open_preferences(&app_ref, &s, None);
                    }
                    UiEvent::OpenHistory => {
                        show_history_window(&app_ref, s.db.clone(), |text| {
                            let _ = copy_to_clipboard(&text);
                        });
                    }
                    UiEvent::OpenGlossary => {
                        open_preferences(&app_ref, &s, Some("glossary"));
                    }
                    UiEvent::ReloadConfig => {
                        let s_rel = s.clone();
                        s.rt.spawn(async move {
                            if let Ok(new_cfg) = load_or_init_config(&config_path())
                                && let Err(e) = apply_config_update(&s_rel, new_cfg).await
                            {
                                tracing::warn!(error = %e, "hot-reload config failed");
                            }
                        });
                    }
                    UiEvent::Shutdown => {
                        app_ref.quit();
                        break;
                    }
                }
            }
        });
    });

    app.run_with_args::<String>(&[]);
    Ok(())
}

async fn handle_ipc(
    svc: AppServices,
    ui_tx: async_channel::Sender<UiEvent>,
    cmd: IpcCommand,
) -> IpcResponse {
    match cmd {
        IpcCommand::Ping => IpcResponse::Ok {
            message: Some("pong".into()),
        },
        IpcCommand::Capture => {
            let _ = ui_tx.send(UiEvent::Capture).await;
            IpcResponse::Ok { message: None }
        }
        IpcCommand::Selection => {
            let _ = ui_tx.send(UiEvent::Selection).await;
            IpcResponse::Ok { message: None }
        }
        IpcCommand::Overlay => {
            let _ = ui_tx.send(UiEvent::Overlay).await;
            IpcResponse::Ok { message: None }
        }
        IpcCommand::Watch => {
            let _ = ui_tx.send(UiEvent::Watch).await;
            IpcResponse::Ok { message: None }
        }
        IpcCommand::ToggleWatchPause => {
            let _ = ui_tx.send(UiEvent::ToggleWatchPause).await;
            IpcResponse::Ok { message: None }
        }
        IpcCommand::StopWatch => {
            let _ = ui_tx.send(UiEvent::StopWatch).await;
            IpcResponse::Ok { message: None }
        }
        IpcCommand::CloseOverlay => {
            let _ = ui_tx.send(UiEvent::CloseOverlay).await;
            IpcResponse::Ok { message: None }
        }
        IpcCommand::OpenSettings => {
            let _ = ui_tx.send(UiEvent::OpenSettings).await;
            IpcResponse::Ok { message: None }
        }
        IpcCommand::OpenHistory => {
            let _ = ui_tx.send(UiEvent::OpenHistory).await;
            IpcResponse::Ok { message: None }
        }
        IpcCommand::OpenGlossary => {
            let _ = ui_tx.send(UiEvent::OpenGlossary).await;
            IpcResponse::Ok { message: None }
        }
        IpcCommand::TranslateText {
            text,
            backend_id,
            source_lang,
            target_lang,
        } => {
            let cfg = svc.config.read().unwrap().clone();
            let sl = source_lang.unwrap_or(cfg.general.default_source_lang);
            let tl = target_lang.unwrap_or(cfg.general.default_target_lang);
            let bid = backend_id.unwrap_or(cfg.general.default_text_backend);
            match translate_with_cache(
                &svc,
                &text,
                TranslateOpts {
                    source_lang: &sl,
                    target_lang: &tl,
                    backend_id: &bid,
                    mode: "cli",
                    allow_auto_copy: true,
                },
                &[],
            )
            .await
            {
                Ok((resp, _)) => IpcResponse::Ok {
                    message: Some(resp),
                },
                Err(e) => IpcResponse::Error {
                    message: e.to_string(),
                },
            }
        }
        IpcCommand::ReloadConfig => match load_or_init_config(&config_path()) {
            Ok(new_cfg) => match apply_config_update(&svc, new_cfg).await {
                Ok(()) => IpcResponse::Ok {
                    message: Some("reloaded config".into()),
                },
                Err(e) => IpcResponse::Error {
                    message: e.to_string(),
                },
            },
            Err(e) => IpcResponse::Error {
                message: e.to_string(),
            },
        },
        IpcCommand::Shutdown => {
            let _ = ui_tx.send(UiEvent::Shutdown).await;
            IpcResponse::Ok {
                message: Some("shutting down".into()),
            }
        }
    }
}

fn start_capture_flow(
    app: &gtk4::Application,
    svc: &AppServices,
    sessions: &Rc<RefCell<UiSessions>>,
) {
    let app_clone = app.clone();
    let svc_clone = svc.clone();
    let sessions_clone = sessions.clone();
    let rt = svc.rt.clone();

    glib::spawn_future_local(async move {
        let cap = rt
            .spawn(async move { tokio::task::spawn_blocking(|| capture_output(None)).await })
            .await;
        let frame = match cap {
            Ok(Ok(Ok(f))) => f,
            Ok(Ok(Err(err))) => {
                tracing::error!(error = %err, "capture_output failed");
                return;
            }
            _ => {
                tracing::error!("capture_output task failed");
                return;
            }
        };

        let app_inner = app_clone.clone();
        let svc_inner = svc_clone.clone();
        let sess_inner = sessions_clone.clone();
        let frame_copy = frame.clone();

        open_region_selector(&app_clone, frame, move |maybe_rect| {
            let Some(rect) = maybe_rect else {
                return;
            };
            let phys = frame_copy.output.logical_to_physical(rect);
            if phys.width < 4 || phys.height < 4 {
                return;
            }

            let cropped = image::imageops::crop_imm(
                &frame_copy.image,
                phys.x,
                phys.y,
                phys.width,
                phys.height,
            )
            .to_image();

            let cfg = svc_inner.config.read().unwrap().clone();
            let backends = svc_inner.registry.read().unwrap().list_text_backends();

            let card_holder: Rc<RefCell<Option<TranslationCardHandle>>> = Rc::new(RefCell::new(None));
            let card_for_vlm = card_holder.clone();
            let cropped_vlm = cropped.clone();
            let svc_vlm = svc_inner.clone();

            let app_ov = app_inner.clone();
            let svc_ov = svc_inner.clone();
            let sess_ov = sess_inner.clone();
            let out_ov = frame_copy.output.clone();
            let cropped_ov = cropped.clone();
            let card_for_ov = card_holder.clone();

            let app_w = app_inner.clone();
            let svc_w = svc_inner.clone();
            let sess_w = sess_inner.clone();
            let out_w = frame_copy.output.clone();
            let card_for_w = card_holder.clone();

            let card = open_card_with_state(
                &app_inner,
                &svc_inner,
                &cfg,
                &backends,
                "正在识别文字...",
                "",
                "本地 PP-OCR 识别中",
                Some(Box::new(move || {
                    let Some(card) = card_for_vlm.borrow().clone() else {
                        return;
                    };
                    card.set_status("正在调用 VLM 识图精翻...");
                    let s = svc_vlm.clone();
                    let rt = s.rt.clone();
                    let img = cropped_vlm.clone();
                    glib::spawn_future_local(async move {
                        let res = rt.spawn(async move { vlm_refine_text(&s, &img, &[]).await }).await;
                        match res {
                            Ok(Ok((tr, st))) => {
                                card.set_translated_text(&tr);
                                card.set_status(&st);
                            }
                            Ok(Err(e)) => card.set_status(&format!("VLM 失败: {e}")),
                            Err(e) => card.set_status(&format!("任务异常: {e}")),
                        }
                    });
                })),
                Some(Box::new(move || {
                    if let Some(c) = card_for_ov.borrow().as_ref() {
                        c.close();
                    }
                    launch_overlay_with_image(
                        &app_ov,
                        &svc_ov,
                        &sess_ov,
                        out_ov.clone(),
                        rect,
                        cropped_ov.clone(),
                    );
                })),
                Some(Box::new(move || {
                    if let Some(c) = card_for_w.borrow().as_ref() {
                        c.close();
                    }
                    launch_watch_session(&app_w, &svc_w, &sess_w, out_w.clone(), rect);
                })),
            );
            *card_holder.borrow_mut() = Some(card.clone());

            let svc_bg = svc_inner.clone();
            let rt = svc_bg.rt.clone();
            glib::spawn_future_local(async move {
                let res = rt
                    .spawn(async move {
                        let _ = ensure_ocr_engine(&svc_bg).await?;
                        let ocr_res = recognize_image(&svc_bg, cropped).await?;
                        let src_text = ocr_res.full_text();
                        if src_text.trim().is_empty() {
                            return Ok::<_, anyhow::Error>((
                                String::new(),
                                String::new(),
                                format!("未检测到文字 (OCR {}ms)", ocr_res.elapsed_ms),
                            ));
                        }
                        let (sl, tl, bid) = {
                            let cfg = svc_bg.config.read().unwrap();
                            (
                                cfg.general.default_source_lang.clone(),
                                cfg.general.default_target_lang.clone(),
                                cfg.general.default_text_backend.clone(),
                            )
                        };
                        let (translated, trans_status) = translate_with_cache(
                            &svc_bg,
                            &src_text,
                            TranslateOpts {
                                source_lang: &sl,
                                target_lang: &tl,
                                backend_id: &bid,
                                mode: "capture",
                                allow_auto_copy: true,
                            },
                            &[],
                        )
                        .await?;
                        let dir_tag = match ocr_res.direction {
                            waylens_core::TextDirection::Horizontal => "横排",
                            waylens_core::TextDirection::Vertical => "竖排",
                        };
                        Ok((
                            src_text,
                            translated,
                            format!("OCR {}ms ({dir_tag}) | {trans_status}", ocr_res.elapsed_ms),
                        ))
                    })
                    .await;

                match res {
                    Ok(Ok((src_text, translated, status))) => {
                        card.set_source_text(&src_text);
                        card.set_translated_text(&translated);
                        card.set_status(&status);
                    }
                    Ok(Err(err)) => {
                        card.set_source_text("");
                        card.set_translated_text("");
                        card.set_status(&format!("错误: {err}"));
                    }
                    Err(err) => {
                        card.set_status(&format!("任务异常: {err}"));
                    }
                }
            });
        });
    });
}

fn start_selection_flow(app: &gtk4::Application, svc: &AppServices) {
    let text = match read_selection_or_clipboard() {
        Ok(t) => t,
        Err(err) => {
            tracing::warn!(error = %err, "no selection/clipboard text available");
            return;
        }
    };

    let cfg = svc.config.read().unwrap().clone();
    let backends = svc.registry.read().unwrap().list_text_backends();
    let card = open_card_with_state(
        app,
        svc,
        &cfg,
        &backends,
        &text,
        "翻译中...",
        "正在请求翻译",
        None,
        None,
        None,
    );

    let svc_bg = svc.clone();
    let rt = svc_bg.rt.clone();
    glib::spawn_future_local(async move {
        let sl = cfg.general.default_source_lang.clone();
        let tl = cfg.general.default_target_lang.clone();
        let bid = cfg.general.default_text_backend.clone();
        let text_bg = text.clone();
        let res = rt
            .spawn(async move {
                translate_with_cache(
                    &svc_bg,
                    &text_bg,
                    TranslateOpts {
                        source_lang: &sl,
                        target_lang: &tl,
                        backend_id: &bid,
                        mode: "selection",
                        allow_auto_copy: true,
                    },
                    &[],
                )
                .await
            })
            .await;

        match res {
            Ok(Ok((translated, status))) => {
                card.set_translated_text(&translated);
                card.set_status(&status);
            }
            Ok(Err(err)) => {
                card.set_translated_text("");
                card.set_status(&format!("错误: {err}"));
            }
            Err(err) => {
                card.set_status(&format!("任务异常: {err}"));
            }
        }
    });
}

fn start_overlay_flow(
    app: &gtk4::Application,
    svc: &AppServices,
    sessions: &Rc<RefCell<UiSessions>>,
) {
    let app_clone = app.clone();
    let svc_clone = svc.clone();
    let sessions_clone = sessions.clone();
    let rt = svc.rt.clone();

    glib::spawn_future_local(async move {
        let cap = rt
            .spawn(async move { tokio::task::spawn_blocking(|| capture_output(None)).await })
            .await;
        let frame = match cap {
            Ok(Ok(Ok(f))) => f,
            Ok(Ok(Err(err))) => {
                tracing::error!(error = %err, "capture_output failed for overlay");
                return;
            }
            _ => return,
        };

        let app_inner = app_clone.clone();
        let svc_inner = svc_clone.clone();
        let sess_inner = sessions_clone.clone();
        let frame_copy = frame.clone();

        open_region_selector(&app_clone, frame, move |maybe_rect| {
            let Some(rect) = maybe_rect else {
                return;
            };
            let phys = frame_copy.output.logical_to_physical(rect);
            if phys.width < 4 || phys.height < 4 {
                return;
            }
            let cropped = image::imageops::crop_imm(
                &frame_copy.image,
                phys.x,
                phys.y,
                phys.width,
                phys.height,
            )
            .to_image();
            launch_overlay_with_image(
                &app_inner,
                &svc_inner,
                &sess_inner,
                frame_copy.output.clone(),
                rect,
                cropped,
            );
        });
    });
}

fn launch_overlay_with_image(
    app: &gtk4::Application,
    svc: &AppServices,
    sessions: &Rc<RefCell<UiSessions>>,
    output: OutputGeometry,
    region: LogicalRect,
    initial_crop: RgbaImage,
) {
    if let Some(prev) = sessions.borrow_mut().overlay.take() {
        prev.close();
    }

    let handle_holder: Rc<RefCell<Option<OverlayHandle>>> = Rc::new(RefCell::new(None));

    let svc_ref = svc.clone();
    let out_ref = output.clone();
    let h_ref = handle_holder.clone();

    let svc_vlm = svc.clone();
    let out_vlm = output.clone();
    let h_vlm = handle_holder.clone();
    let crop_vlm = Rc::new(RefCell::new(initial_crop.clone()));
    let crop_ref_store = crop_vlm.clone();

    let sess_close = sessions.clone();

    let handle = show_in_place_overlay(
        app,
        &output.name,
        Vec::new(),
        "原地覆盖识别中...",
        OverlayCallbacks {
            on_refresh: Box::new(move || {
                let Some(h) = h_ref.borrow().clone() else {
                    return;
                };
                h.set_status("刷新抓屏与 OCR...");
                let s = svc_ref.clone();
                let rt = s.rt.clone();
                let out = out_ref.clone();
                let crop_store = crop_ref_store.clone();
                glib::spawn_future_local(async move {
                    let out_name = out.name.clone();
                    let cap = rt
                        .spawn(async move {
                            tokio::task::spawn_blocking(move || {
                                capture_output_region(Some(&out_name), region)
                            })
                            .await
                        })
                        .await;
                    if let Ok(Ok(Ok(frame))) = cap {
                        *crop_store.borrow_mut() = frame.image.clone();
                        let s2 = s.clone();
                        let rt2 = s2.rt.clone();
                        let img = frame.image;
                        let out2 = out.clone();
                        let res = rt2
                            .spawn(async move {
                                let ocr_res = recognize_image(&s2, img.clone()).await?;
                                ocr_to_overlay_patches(&s2, &img, &ocr_res, &out2, region, &[]).await
                            })
                            .await;
                        match res {
                            Ok(Ok((patches, st))) => {
                                h.set_patches(patches);
                                h.set_status(&st);
                            }
                            Ok(Err(e)) => h.set_status(&format!("错误: {e}")),
                            Err(e) => h.set_status(&format!("异常: {e}")),
                        }
                    } else {
                        h.set_status("抓屏失败");
                    }
                });
            }),
            on_vlm_refine: Box::new(move || {
                let Some(h) = h_vlm.borrow().clone() else {
                    return;
                };
                h.set_status("VLM Set-of-Mark 精翻中...");
                let s = svc_vlm.clone();
                let rt = s.rt.clone();
                let img = crop_vlm.borrow().clone();
                let out = out_vlm.clone();
                glib::spawn_future_local(async move {
                    let res = rt
                        .spawn(async move { vlm_refine_overlay(&s, &img, &out, region, &[]).await })
                        .await;
                    match res {
                        Ok(Ok((patches, st))) => {
                            h.set_patches(patches);
                            h.set_status(&st);
                        }
                        Ok(Err(e)) => h.set_status(&format!("VLM 失败: {e}")),
                        Err(e) => h.set_status(&format!("异常: {e}")),
                    }
                });
            }),
            on_switch_subtitle: None,
            on_close: Box::new(move || {
                sess_close.borrow_mut().overlay = None;
            }),
        },
    );

    *handle_holder.borrow_mut() = Some(handle.clone());
    sessions.borrow_mut().overlay = Some(handle.clone());

    let s = svc.clone();
    let rt = s.rt.clone();
    glib::spawn_future_local(async move {
        let res = rt
            .spawn(async move {
                let ocr_res = recognize_image(&s, initial_crop.clone()).await?;
                ocr_to_overlay_patches(&s, &initial_crop, &ocr_res, &output, region, &[]).await
            })
            .await;
        match res {
            Ok(Ok((patches, st))) => {
                handle.set_patches(patches);
                handle.set_status(&st);
            }
            Ok(Err(e)) => handle.set_status(&format!("错误: {e}")),
            Err(e) => handle.set_status(&format!("异常: {e}")),
        }
    });
}

fn start_watch_flow(
    app: &gtk4::Application,
    svc: &AppServices,
    sessions: &Rc<RefCell<UiSessions>>,
) {
    let app_clone = app.clone();
    let svc_clone = svc.clone();
    let sessions_clone = sessions.clone();
    let rt = svc.rt.clone();

    glib::spawn_future_local(async move {
        let cap = rt
            .spawn(async move { tokio::task::spawn_blocking(|| capture_output(None)).await })
            .await;
        let frame = match cap {
            Ok(Ok(Ok(f))) => f,
            Ok(Ok(Err(err))) => {
                tracing::error!(error = %err, "capture_output failed for watch");
                return;
            }
            _ => return,
        };

        let app_inner = app_clone.clone();
        let svc_inner = svc_clone.clone();
        let sess_inner = sessions_clone.clone();
        let out = frame.output.clone();

        open_region_selector(&app_clone, frame, move |maybe_rect| {
            let Some(rect) = maybe_rect else {
                return;
            };
            if rect.width < 12.0 || rect.height < 12.0 {
                return;
            }
            launch_watch_session(&app_inner, &svc_inner, &sess_inner, out.clone(), rect);
        });
    });
}

fn launch_watch_session(
    app: &gtk4::Application,
    svc: &AppServices,
    sessions: &Rc<RefCell<UiSessions>>,
    output: OutputGeometry,
    region: LogicalRect,
) {
    stop_active_watch(sessions);

    let initial_mode = svc.config.read().unwrap().watch.output_mode;
    let (ctrl, rx) = spawn_watch_loop(svc.clone(), output.clone(), region, initial_mode);

    let sess_toggle = sessions.clone();
    let app_toggle = app.clone();
    let ctrl_pause = ctrl.clone();
    let sess_pause = sessions.clone();
    let ctrl_vlm = ctrl.clone();
    let ctrl_ctx = ctrl.clone();
    let sess_stop = sessions.clone();

    let frame = show_watch_frame(
        app,
        &output.name,
        (output.logical_width, output.logical_height),
        region,
        initial_mode == WatchOutputMode::Overlay,
        WatchFrameCallbacks {
            on_toggle_pause: Box::new(move || {
                let paused = ctrl_pause.toggle_pause();
                if let Some(w) = &sess_pause.borrow().watch {
                    w.frame.set_paused(paused);
                    if let Some(sub) = &w.subtitle {
                        sub.set_paused(paused);
                    }
                }
            }),
            on_vlm_once: Box::new(move || {
                ctrl_vlm.request_vlm_once();
            }),
            on_toggle_output_mode: Box::new(move || {
                switch_watch_output_mode(&app_toggle, &sess_toggle);
            }),
            on_clear_context: Box::new(move || {
                ctrl_ctx.clear_context();
            }),
            on_stop: Box::new(move || {
                stop_active_watch(&sess_stop);
            }),
        },
    );

    let active = ActiveWatchUi {
        ctrl: ctrl.clone(),
        frame: frame.clone(),
        subtitle: None,
        overlay: None,
        output: output.clone(),
    };
    sessions.borrow_mut().watch = Some(active);
    open_watch_output_surface(app, sessions, initial_mode);

    let sess_updates = sessions.clone();
    glib::spawn_future_local(async move {
        while let Ok(upd) = rx.recv().await {
            let guard = sess_updates.borrow();
            let Some(w) = &guard.watch else {
                break;
            };
            match upd {
                WatchUpdate::Status(st) => {
                    w.frame.set_status(&st);
                    if let Some(sub) = &w.subtitle {
                        sub.set_status(&st);
                    }
                    if let Some(ov) = &w.overlay {
                        ov.set_status(&st);
                    }
                }
                WatchUpdate::SubtitleUpdate {
                    source,
                    translated,
                    status,
                } => {
                    w.frame.set_status(&status);
                    if let Some(sub) = &w.subtitle {
                        sub.set_content(&source, &translated, &status);
                    }
                }
                WatchUpdate::OverlayUpdate { patches, status } => {
                    w.frame.set_status(&status);
                    if let Some(ov) = &w.overlay {
                        ov.set_patches(patches);
                        ov.set_status(&status);
                    }
                }
                WatchUpdate::PausedChanged => {
                    let p = w.ctrl.is_paused();
                    w.frame.set_paused(p);
                    if let Some(sub) = &w.subtitle {
                        sub.set_paused(p);
                    }
                }
                WatchUpdate::Stopped => {
                    drop(guard);
                    stop_active_watch(&sess_updates);
                    break;
                }
            }
        }
    });
}

fn switch_watch_output_mode(app: &gtk4::Application, sessions: &Rc<RefCell<UiSessions>>) {
    let next_mode = {
        let guard = sessions.borrow();
        let Some(w) = &guard.watch else {
            return;
        };
        match w.ctrl.output_mode() {
            WatchOutputMode::Subtitle => WatchOutputMode::Overlay,
            WatchOutputMode::Overlay => WatchOutputMode::Subtitle,
        }
    };
    open_watch_output_surface(app, sessions, next_mode);
}

fn open_watch_output_surface(
    app: &gtk4::Application,
    sessions: &Rc<RefCell<UiSessions>>,
    mode: WatchOutputMode,
) {
    let (ctrl, output_name, frame) = {
        let mut guard = sessions.borrow_mut();
        let Some(w) = &mut guard.watch else {
            return;
        };
        if let Some(sub) = w.subtitle.take() {
            sub.close();
        }
        if let Some(ov) = w.overlay.take() {
            ov.close();
        }
        w.ctrl.set_output_mode(mode);
        w.frame.set_mode_label(mode == WatchOutputMode::Overlay);
        (w.ctrl.clone(), w.output.name.clone(), w.frame.clone())
    };

    match mode {
        WatchOutputMode::Subtitle => {
            let app_sw = app.clone();
            let sess_sw = sessions.clone();
            let ctrl_ctx = ctrl.clone();
            let frame_ctx = frame.clone();
            let ctrl_pause = ctrl.clone();
            let sess_pause = sessions.clone();
            let sess_close = sessions.clone();

            let sub = show_subtitle_bar(
                app,
                &output_name,
                SubtitleCallbacks {
                    on_copy: Box::new(|text| {
                        let _ = copy_to_clipboard(&text);
                    }),
                    on_switch_overlay: Box::new(move || {
                        open_watch_output_surface(&app_sw, &sess_sw, WatchOutputMode::Overlay);
                    }),
                    on_clear_context: Box::new(move || {
                        ctrl_ctx.clear_context();
                        frame_ctx.set_status("上下文已清空");
                    }),
                    on_toggle_pause: Box::new(move || {
                        let paused = ctrl_pause.toggle_pause();
                        if let Some(w) = &sess_pause.borrow().watch {
                            w.frame.set_paused(paused);
                            if let Some(s) = &w.subtitle {
                                s.set_paused(paused);
                            }
                        }
                    }),
                    on_close: Box::new(move || {
                        stop_active_watch(&sess_close);
                    }),
                },
            );
            if let Some(w) = &mut sessions.borrow_mut().watch {
                w.subtitle = Some(sub);
            }
        }
        WatchOutputMode::Overlay => {
            let ctrl_ref = ctrl.clone();
            let ctrl_vlm = ctrl.clone();
            let app_sw = app.clone();
            let sess_sw = sessions.clone();
            let sess_close = sessions.clone();

            let ov = show_in_place_overlay(
                app,
                &output_name,
                Vec::new(),
                "实时原地覆盖中...",
                OverlayCallbacks {
                    on_refresh: Box::new(move || {
                        ctrl_ref.set_output_mode(WatchOutputMode::Overlay);
                    }),
                    on_vlm_refine: Box::new(move || {
                        ctrl_vlm.request_vlm_once();
                    }),
                    on_switch_subtitle: Some(Box::new(move || {
                        open_watch_output_surface(&app_sw, &sess_sw, WatchOutputMode::Subtitle);
                    })),
                    on_close: Box::new(move || {
                        stop_active_watch(&sess_close);
                    }),
                },
            );
            if let Some(w) = &mut sessions.borrow_mut().watch {
                w.overlay = Some(ov);
            }
        }
    }
}

fn stop_active_watch(sessions: &Rc<RefCell<UiSessions>>) {
    if let Some(w) = sessions.borrow_mut().watch.take() {
        w.ctrl.stop();
        w.frame.close();
        if let Some(sub) = w.subtitle {
            sub.close();
        }
        if let Some(ov) = w.overlay {
            ov.close();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn open_card_with_state(
    app: &gtk4::Application,
    svc: &AppServices,
    cfg: &AppConfig,
    backends: &[(String, String)],
    initial_source: &str,
    initial_translated: &str,
    initial_status: &str,
    on_vlm_refine: Option<Box<dyn Fn()>>,
    on_to_overlay: Option<Box<dyn Fn()>>,
    on_to_watch: Option<Box<dyn Fn()>>,
) -> TranslationCardHandle {
    let card_holder: Rc<RefCell<Option<TranslationCardHandle>>> = Rc::new(RefCell::new(None));

    let svc_re = svc.clone();
    let holder_re = card_holder.clone();
    let svc_toggle = svc.clone();

    let handle = show_translation_card(
        app,
        CardInit {
            initial_source,
            initial_translated,
            initial_status,
            source_lang: &cfg.general.default_source_lang,
            target_lang: &cfg.general.default_target_lang,
            default_backend_id: &cfg.general.default_text_backend,
            backends,
            auto_copy: cfg.general.auto_copy,
        },
        CardCallbacks {
            on_retranslate: Box::new(move |text, sl, tl, bid| {
                let Some(card) = holder_re.borrow().clone() else {
                    return;
                };
                card.set_status("正在重新翻译...");
                let s = svc_re.clone();
                let rt = s.rt.clone();
                glib::spawn_future_local(async move {
                    let res = rt
                        .spawn(async move {
                            translate_with_cache(
                                &s,
                                &text,
                                TranslateOpts {
                                    source_lang: &sl,
                                    target_lang: &tl,
                                    backend_id: &bid,
                                    mode: "retranslate",
                                    allow_auto_copy: true,
                                },
                                &[],
                            )
                            .await
                        })
                        .await;
                    match res {
                        Ok(Ok((translated, status))) => {
                            card.set_translated_text(&translated);
                            card.set_status(&status);
                        }
                        Ok(Err(err)) => card.set_status(&format!("错误: {err}")),
                        Err(err) => card.set_status(&format!("任务异常: {err}")),
                    }
                });
            }),
            on_copy: Box::new(|text| {
                if let Err(err) = copy_to_clipboard(&text) {
                    tracing::warn!(error = %err, "copy_to_clipboard failed");
                }
            }),
            on_toggle_auto_copy: Box::new(move |enabled| {
                *svc_toggle.last_self_save.lock().unwrap() = Instant::now();
                let mut cfg = svc_toggle.config.write().unwrap();
                cfg.general.auto_copy = enabled;
                if let Err(err) = save_config(&config_path(), &cfg) {
                    tracing::warn!(error = %err, "failed to persist auto_copy");
                }
            }),
            on_vlm_refine,
            on_to_overlay,
            on_to_watch,
        },
    );

    *card_holder.borrow_mut() = Some(handle.clone());
    handle
}

fn open_preferences(app: &gtk4::Application, svc: &AppServices, initial_page: Option<&str>) {
    let cfg = svc.config.read().unwrap().clone();
    let svc_save = svc.clone();
    show_preferences_window(
        app,
        cfg,
        svc.db.clone(),
        svc.rt.clone(),
        initial_page,
        move |new_cfg| {
            *svc_save.last_self_save.lock().unwrap() = Instant::now();
            let s = svc_save.clone();
            svc_save.rt.spawn(async move {
                if let Err(e) = apply_config_update(&s, new_cfg).await {
                    tracing::warn!(error = %e, "failed to apply saved config");
                }
            });
        },
    );
}

async fn apply_config_update(svc: &AppServices, new_cfg: AppConfig) -> Result<()> {
    let new_reg = TranslatorRegistry::from_config(&new_cfg)?;
    let ocr_changed = {
        let old = svc.config.read().unwrap();
        old.ocr != new_cfg.ocr
    };
    *svc.config.write().unwrap() = new_cfg;
    *svc.registry.write().unwrap() = Arc::new(new_reg);
    if ocr_changed {
        *svc.ocr.lock().await = None;
        tracing::info!("OCR config changed; engine will reload on next use");
    }
    tracing::info!("configuration applied");
    Ok(())
}

fn start_config_watcher(
    ui_tx: async_channel::Sender<UiEvent>,
    last_self_save: Arc<Mutex<Instant>>,
) -> Option<notify::RecommendedWatcher> {
    let cfg_file = config_path();
    let watch_dir = cfg_file.parent()?.to_path_buf();
    if let Err(err) = std::fs::create_dir_all(&watch_dir) {
        tracing::warn!(error = %err, "failed to create config directory for watcher");
        return None;
    }

    let target_name = cfg_file.file_name().map(|s| s.to_os_string());
    let (ev_tx, ev_rx) = std::sync::mpsc::channel();
    let mut watcher = match notify::recommended_watcher(ev_tx) {
        Ok(w) => w,
        Err(err) => {
            tracing::warn!(error = %err, "failed to initialize config watcher");
            return None;
        }
    };

    if let Err(err) = watcher.watch(&watch_dir, RecursiveMode::NonRecursive) {
        tracing::warn!(error = %err, "failed to watch config directory");
        return None;
    }

    std::thread::spawn(move || {
        let mut last_reload = Instant::now() - Duration::from_secs(10);
        for event in ev_rx.into_iter().flatten() {
            let relevant_kind = matches!(event.kind, EventKind::Modify(_) | EventKind::Create(_));
            let touches_cfg = event
                .paths
                .iter()
                .any(|p| p.file_name().map(|n| n.to_os_string()) == target_name);
            let self_saved = last_self_save.lock().unwrap().elapsed() < Duration::from_millis(800);
            if relevant_kind
                && touches_cfg
                && !self_saved
                && last_reload.elapsed() >= Duration::from_millis(300)
            {
                last_reload = Instant::now();
                let _ = ui_tx.try_send(UiEvent::ReloadConfig);
            }
        }
    });

    Some(watcher)
}
