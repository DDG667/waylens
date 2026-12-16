use crate::ui::overlay::OverlayPatch;
use anyhow::{Context, Result};
use futures_util::stream::{self, StreamExt};
use image::RgbaImage;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use waylens_core::{
    AppConfig, ContextTurn, LogicalRect, OcrDevice, OcrResult, OutputGeometry, PhysicalRect,
    TranslateRequest, VlmRequest, models_dir,
};
use waylens_ocr::{
    ModelManager, OcrEngine, encode_png_capped, render_set_of_mark, sample_block_colors,
};
use waylens_storage::{CachePut, NewHistory, StorageDb};
use waylens_translate::TranslatorRegistry;
use waylens_wayland::copy_to_clipboard;

#[derive(Clone)]
pub struct AppServices {
    pub config: Arc<RwLock<AppConfig>>,
    pub registry: Arc<RwLock<Arc<TranslatorRegistry>>>,
    pub db: Arc<StorageDb>,
    pub ocr: Arc<tokio::sync::Mutex<Option<Arc<OcrEngine>>>>,
    pub last_ocr_used: Arc<Mutex<Option<Instant>>>,
    pub last_self_save: Arc<Mutex<Instant>>,
    pub rt: Arc<tokio::runtime::Runtime>,
}

#[derive(Debug, Clone, Copy)]
pub struct TranslateOpts<'a> {
    pub source_lang: &'a str,
    pub target_lang: &'a str,
    pub backend_id: &'a str,
    pub mode: &'a str,
    pub allow_auto_copy: bool,
}

pub async fn ensure_ocr_engine(svc: &AppServices) -> Result<Arc<OcrEngine>> {
    let mut guard = svc.ocr.lock().await;
    if let Some(engine) = &*guard {
        *svc.last_ocr_used.lock().unwrap() = Some(Instant::now());
        return Ok(engine.clone());
    }

    let (ocr_cfg, net_cfg) = {
        let cfg = svc.config.read().unwrap();
        (cfg.ocr.clone(), cfg.network.clone())
    };
    let mgr = ModelManager::new(models_dir(), &ocr_cfg.model_pack);
    let mut status = mgr.status();
    if !status.ready {
        tracing::info!(missing = ?status.missing, "downloading missing PP-OCRv4 models");
        status = mgr.download_missing(&net_cfg, None, |_| {}).await?;
    }

    let engine = tokio::task::spawn_blocking(move || OcrEngine::load(&status, &ocr_cfg))
        .await
        .context("OCR loader panicked")??;
    let arc = Arc::new(engine);
    *guard = Some(arc.clone());
    *svc.last_ocr_used.lock().unwrap() = Some(Instant::now());
    Ok(arc)
}

pub async fn maybe_unload_idle_ocr(svc: &AppServices) {
    let (device, idle_secs) = {
        let cfg = svc.config.read().unwrap();
        (cfg.ocr.device, cfg.ocr.cuda_idle_unload_secs)
    };
    if device != OcrDevice::Cuda || idle_secs == 0 {
        return;
    }
    let expired = svc
        .last_ocr_used
        .lock()
        .unwrap()
        .map(|t| t.elapsed() >= Duration::from_secs(idle_secs))
        .unwrap_or(false);
    if expired {
        let mut guard = svc.ocr.lock().await;
        if guard.take().is_some() {
            *svc.last_ocr_used.lock().unwrap() = None;
            tracing::info!("unloaded idle CUDA OCR session to free VRAM");
        }
    }
}

pub async fn recognize_image(svc: &AppServices, img: RgbaImage) -> Result<OcrResult> {
    let engine = ensure_ocr_engine(svc).await?;
    let res = tokio::task::spawn_blocking(move || engine.recognize(&img))
        .await
        .context("OCR recognition panicked")??;
    *svc.last_ocr_used.lock().unwrap() = Some(Instant::now());
    Ok(res)
}

pub async fn translate_with_cache(
    svc: &AppServices,
    text: &str,
    opts: TranslateOpts<'_>,
    context: &[ContextTurn],
) -> Result<(String, String)> {
    let glossary = svc.db.active_glossary_terms().unwrap_or_default();
    let glossary_sig = svc.db.active_glossary_signature().unwrap_or_default();

    // Skip cache when conversational context is attached so pronoun resolution stays fresh.
    if context.is_empty()
        && let Ok(Some((cached, _))) = svc.db.cache_get(
            opts.backend_id,
            opts.source_lang,
            opts.target_lang,
            &glossary_sig,
            text,
        )
    {
        if opts.allow_auto_copy && svc.config.read().unwrap().general.auto_copy {
            let _ = copy_to_clipboard(&cached);
        }
        return Ok((cached, format!("{} (缓存命中)", opts.backend_id)));
    }

    let translator = svc.registry.read().unwrap().get_text(Some(opts.backend_id))?;
    let req = TranslateRequest {
        text: text.to_string(),
        source_lang: opts.source_lang.to_string(),
        target_lang: opts.target_lang.to_string(),
        glossary,
        context: context.to_vec(),
    };
    let resp = translator.translate(&req).await?;

    if context.is_empty() {
        let _ = svc.db.cache_put(CachePut {
            backend_id: opts.backend_id,
            source_lang: opts.source_lang,
            target_lang: opts.target_lang,
            glossary_sig: &glossary_sig,
            text,
            translated_text: &resp.translated_text,
            detected_source_lang: resp.detected_source_lang.as_deref(),
        });
    }
    let _ = svc.db.history_insert(NewHistory {
        source_text: text,
        translated_text: &resp.translated_text,
        source_lang: resp.detected_source_lang.as_deref().unwrap_or(opts.source_lang),
        target_lang: opts.target_lang,
        backend_id: opts.backend_id,
        mode: opts.mode,
        is_vlm: false,
    });

    if opts.allow_auto_copy && svc.config.read().unwrap().general.auto_copy {
        let _ = copy_to_clipboard(&resp.translated_text);
    }

    let status = format!("{} ({}ms)", resp.backend_id, resp.elapsed_ms);
    Ok((resp.translated_text, status))
}

pub async fn ocr_to_overlay_patches(
    svc: &AppServices,
    img: &RgbaImage,
    ocr_res: &OcrResult,
    output: &OutputGeometry,
    region_origin: LogicalRect,
    context: &[ContextTurn],
) -> Result<(Vec<OverlayPatch>, String)> {
    if ocr_res.paragraphs.is_empty() {
        return Ok((
            Vec::new(),
            format!("未检测到文字 (OCR {}ms)", ocr_res.elapsed_ms),
        ));
    }

    let (sl, tl, bid) = {
        let cfg = svc.config.read().unwrap();
        (
            cfg.general.default_source_lang.clone(),
            cfg.general.default_target_lang.clone(),
            cfg.general.default_text_backend.clone(),
        )
    };

    // Translate up to 4 paragraphs concurrently while preserving order.
    let texts: Vec<String> = ocr_res.paragraphs.iter().map(|p| p.text.clone()).collect();
    let translated_results: Vec<Result<(String, String)>> = stream::iter(texts)
        .map(|text| {
            let svc = svc.clone();
            let sl = sl.clone();
            let tl = tl.clone();
            let bid = bid.clone();
            let ctx = context.to_vec();
            async move {
                translate_with_cache(
                    &svc,
                    &text,
                    TranslateOpts {
                        source_lang: &sl,
                        target_lang: &tl,
                        backend_id: &bid,
                        mode: "overlay",
                        allow_auto_copy: false,
                    },
                    &ctx,
                )
                .await
            }
        })
        .buffered(4)
        .collect()
        .await;

    let mut patches = Vec::with_capacity(ocr_res.paragraphs.len());
    let mut last_status = String::new();

    for (para, res) in ocr_res.paragraphs.iter().zip(translated_results) {
        let (translated, st) = res?;
        last_status = st;
        let colors = sample_block_colors(img, para.bbox);
        let rel_logical = output.physical_to_logical(para.bbox);
        patches.push(OverlayPatch {
            rect: LogicalRect {
                x: region_origin.x + rel_logical.x,
                y: region_origin.y + rel_logical.y,
                width: rel_logical.width,
                height: rel_logical.height,
            },
            source_text: para.text.clone(),
            translated_text: translated,
            colors,
        });
    }

    let summary = format!(
        "OCR {}ms | {} 块 | {last_status}",
        ocr_res.elapsed_ms,
        patches.len()
    );
    Ok((patches, summary))
}

pub async fn vlm_refine_text(
    svc: &AppServices,
    img: &RgbaImage,
    context: &[ContextTurn],
) -> Result<(String, String)> {
    let (sl, tl, vlm_id) = {
        let cfg = svc.config.read().unwrap();
        (
            cfg.general.default_source_lang.clone(),
            cfg.general.default_target_lang.clone(),
            cfg.general.default_vlm_backend.clone(),
        )
    };
    let vlm = svc.registry.read().unwrap().get_vlm(Some(&vlm_id))?;
    let glossary = svc.db.active_glossary_terms().unwrap_or_default();
    let png = encode_png_capped(img, 1536)?;

    let resp = vlm
        .translate_image(&VlmRequest {
            image_bytes: png,
            mime_type: "image/png".into(),
            source_lang: sl.clone(),
            target_lang: tl.clone(),
            set_of_mark_ids: Vec::new(),
            glossary,
            context: context.to_vec(),
        })
        .await?;

    let _ = svc.db.history_insert(NewHistory {
        source_text: "[VLM 识图]",
        translated_text: &resp.translated_text,
        source_lang: &sl,
        target_lang: &tl,
        backend_id: &resp.backend_id,
        mode: "vlm",
        is_vlm: true,
    });
    if svc.config.read().unwrap().general.auto_copy {
        let _ = copy_to_clipboard(&resp.translated_text);
    }
    let status = format!("VLM {} ({}ms)", resp.backend_id, resp.elapsed_ms);
    Ok((resp.translated_text, status))
}

pub async fn vlm_refine_overlay(
    svc: &AppServices,
    img: &RgbaImage,
    output: &OutputGeometry,
    region_origin: LogicalRect,
    context: &[ContextTurn],
) -> Result<(Vec<OverlayPatch>, String)> {
    let ocr_res = recognize_image(svc, img.clone()).await?;
    let (sl, tl, vlm_id) = {
        let cfg = svc.config.read().unwrap();
        (
            cfg.general.default_source_lang.clone(),
            cfg.general.default_target_lang.clone(),
            cfg.general.default_vlm_backend.clone(),
        )
    };
    let vlm = svc.registry.read().unwrap().get_vlm(Some(&vlm_id))?;
    let glossary = svc.db.active_glossary_terms().unwrap_or_default();

    let boxes: Vec<PhysicalRect> = ocr_res.paragraphs.iter().map(|p| p.bbox).collect();
    if boxes.is_empty() {
        let png = encode_png_capped(img, 1536)?;
        let resp = vlm
            .translate_image(&VlmRequest {
                image_bytes: png,
                mime_type: "image/png".into(),
                source_lang: sl,
                target_lang: tl,
                set_of_mark_ids: Vec::new(),
                glossary,
                context: context.to_vec(),
            })
            .await?;
        let full_bbox = PhysicalRect {
            x: 0,
            y: 0,
            width: img.width(),
            height: img.height(),
        };
        let colors = sample_block_colors(img, full_bbox);
        return Ok((
            vec![OverlayPatch {
                rect: region_origin,
                source_text: String::new(),
                translated_text: resp.translated_text,
                colors,
            }],
            format!("VLM 全域精翻 ({}ms)", resp.elapsed_ms),
        ));
    }

    let mark_ids: Vec<usize> = (1..=boxes.len()).collect();
    let som_png = render_set_of_mark(img, &boxes, 1536)?;
    let resp = vlm
        .translate_image(&VlmRequest {
            image_bytes: som_png,
            mime_type: "image/png".into(),
            source_lang: sl,
            target_lang: tl,
            set_of_mark_ids: mark_ids,
            glossary,
            context: context.to_vec(),
        })
        .await?;

    let mut patches = Vec::new();
    for (idx, para) in ocr_res.paragraphs.iter().enumerate() {
        let id = idx + 1;
        let text = resp
            .mark_translations
            .iter()
            .find(|(mid, _)| *mid == id)
            .map(|(_, t)| t.clone())
            .unwrap_or_else(|| para.text.clone());
        let colors = sample_block_colors(img, para.bbox);
        let rel = output.physical_to_logical(para.bbox);
        patches.push(OverlayPatch {
            rect: LogicalRect {
                x: region_origin.x + rel.x,
                y: region_origin.y + rel.y,
                width: rel.width,
                height: rel.height,
            },
            source_text: para.text.clone(),
            translated_text: text,
            colors,
        });
    }

    let st = format!("VLM SoM ({}ms | {} 块)", resp.elapsed_ms, patches.len());
    Ok((patches, st))
}
