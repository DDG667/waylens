use crate::layout::merge_boxes;
use crate::models::ModelStatus;
use anyhow::Result;
use image::imageops::{FilterType, crop_imm, resize, rotate180, rotate270};
use image::{GrayImage, Luma, RgbaImage};
use imageproc::contours::find_contours;
use ort::environment::Environment;
use ort::session::Session;
use ort::value::Tensor;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;
use waylens_core::{OcrBox, OcrConfig, OcrDevice, OcrResult, PhysicalRect, TextDirection};

static ORT_ENV: OnceLock<Environment> = OnceLock::new();

fn ort_env() -> Result<&'static Environment> {
    if let Some(env) = ORT_ENV.get() {
        return Ok(env);
    }
    let env = ort::init()
        .with_name("waylens")
        .build()
        .map_err(|e| anyhow::anyhow!("failed to initialize ONNX Runtime: {e}"))?;
    let _ = ORT_ENV.set(env);
    Ok(ORT_ENV.get().expect("ORT_ENV initialized"))
}

pub struct OcrEngine {
    det: Mutex<Session>,
    rec: Mutex<Session>,
    cls: Option<Mutex<Session>>,
    charset: Vec<String>,
    vertical_ratio_thresh: f32,
}

impl OcrEngine {
    /// Load PP-OCR ONNX sessions from `ModelStatus` using CPU (or CUDA when compiled & enabled).
    pub fn load(status: &ModelStatus, cfg: &OcrConfig) -> Result<Self> {
        if !status.ready {
            anyhow::bail!("OCR models missing: {:?}", status.missing);
        }

        let env = ort_env()?;
        let det = build_session(env, &status.det_path, cfg)?;
        let rec = build_session(env, &status.rec_path, cfg)?;
        let cls = if status.cls_path.exists() {
            Some(Mutex::new(build_session(env, &status.cls_path, cfg)?))
        } else {
            None
        };

        let charset = load_charset(&rec, &status.rec_path)?;
        tracing::info!(
            charset_len = charset.len(),
            has_cls = cls.is_some(),
            device = ?cfg.device,
            "loaded PP-OCR ONNX engine"
        );

        Ok(Self {
            det: Mutex::new(det),
            rec: Mutex::new(rec),
            cls,
            charset,
            vertical_ratio_thresh: cfg.vertical_ratio_thresh,
        })
    }

    /// Run text detection + recognition + layout merging on an RGBA image.
    pub fn recognize(&self, img: &RgbaImage) -> Result<OcrResult> {
        let start = Instant::now();
        let boxes_coords = self.detect(img)?;
        if boxes_coords.is_empty() {
            return Ok(OcrResult {
                direction: TextDirection::Horizontal,
                paragraphs: Vec::new(),
                raw_boxes: Vec::new(),
                elapsed_ms: start.elapsed().as_millis() as u64,
            });
        }

        let mut ocr_boxes = Vec::with_capacity(boxes_coords.len());
        for bbox in boxes_coords {
            let cropped = crop_imm(img, bbox.x, bbox.y, bbox.width, bbox.height).to_image();
            let is_vert =
                bbox.height as f32 > bbox.width as f32 * self.vertical_ratio_thresh;
            let oriented = if is_vert {
                rotate270(&cropped)
            } else if self.should_flip_180(&cropped)? {
                rotate180(&cropped)
            } else {
                cropped
            };

            let (text, confidence) = self.recognize_line(&oriented)?;
            if !text.trim().is_empty() && confidence > 0.25 {
                ocr_boxes.push(OcrBox {
                    bbox,
                    text,
                    confidence,
                    direction: if is_vert {
                        TextDirection::Vertical
                    } else {
                        TextDirection::Horizontal
                    },
                });
            }
        }

        let mut merged = merge_boxes(ocr_boxes, self.vertical_ratio_thresh);
        merged.elapsed_ms = start.elapsed().as_millis() as u64;
        Ok(merged)
    }

    fn detect(&self, img: &RgbaImage) -> Result<Vec<PhysicalRect>> {
        let orig_w = img.width().max(1);
        let orig_h = img.height().max(1);

        let max_side = 960.0f32;
        let ratio = if (orig_w.max(orig_h) as f32) > max_side {
            max_side / (orig_w.max(orig_h) as f32)
        } else {
            1.0
        };
        let resize_w = (((orig_w as f32 * ratio) / 32.0).round() as u32 * 32).max(32);
        let resize_h = (((orig_h as f32 * ratio) / 32.0).round() as u32 * 32).max(32);

        let resized = resize(img, resize_w, resize_h, FilterType::Triangle);
        let rw = resize_w as usize;
        let rh = resize_h as usize;

        // NCHW BGR normalized with ImageNet mean/std
        let input = rgba_to_nchw_bgr(&resized, [0.485, 0.456, 0.406], [0.229, 0.224, 0.225]);

        let tensor = Tensor::from_array(([1usize, 3, rh, rw], input))?;
        let mut session = self.det.lock().unwrap();
        let outputs = session.run(ort::inputs![tensor])?;
        let (shape, probs) = outputs[0].try_extract_tensor::<f32>()?;
        if shape.len() < 4 {
            return Ok(Vec::new());
        }
        let map_h = shape[2] as usize;
        let map_w = shape[3] as usize;

        let det_thresh = 0.3f32;
        let box_thresh = 0.55f32;
        let mut mask = GrayImage::new(map_w as u32, map_h as u32);
        for y in 0..map_h {
            for x in 0..map_w {
                let p = probs[y * map_w + x];
                mask.put_pixel(x as u32, y as u32, Luma([if p > det_thresh { 255 } else { 0 }]));
            }
        }

        let contours = find_contours::<i32>(&mask);
        let scale_x = orig_w as f32 / map_w as f32;
        let scale_y = orig_h as f32 / map_h as f32;

        let mut rects = Vec::new();
        for c in contours {
            if c.points.len() < 4 {
                continue;
            }
            let mut min_x = i32::MAX;
            let mut min_y = i32::MAX;
            let mut max_x = i32::MIN;
            let mut max_y = i32::MIN;
            for pt in &c.points {
                min_x = min_x.min(pt.x);
                min_y = min_y.min(pt.y);
                max_x = max_x.max(pt.x);
                max_y = max_y.max(pt.y);
            }
            let bw = (max_x - min_x + 1).max(0) as usize;
            let bh = (max_y - min_y + 1).max(0) as usize;
            if bw < 3 || bh < 3 {
                continue;
            }

            let mut sum = 0.0f32;
            let mut cnt = 0usize;
            for yy in (min_y.max(0) as usize)..=((max_y as usize).min(map_h - 1)) {
                for xx in (min_x.max(0) as usize)..=((max_x as usize).min(map_w - 1)) {
                    sum += probs[yy * map_w + xx];
                    cnt += 1;
                }
            }
            if cnt == 0 || (sum / cnt as f32) < box_thresh {
                continue;
            }

            // DBNet unclip expansion: distance = area * unclip_ratio / perimeter
            let area = (bw * bh) as f32;
            let perim = 2.0 * (bw + bh) as f32;
            let unclip = (area * 1.5 / perim).max(2.0);
            let x1 = ((min_x as f32 - unclip).max(0.0) * scale_x).floor() as u32;
            let y1 = ((min_y as f32 - unclip).max(0.0) * scale_y).floor() as u32;
            let x2 = (((max_x as f32 + 1.0 + unclip) * scale_x).ceil() as u32).min(orig_w);
            let y2 = (((max_y as f32 + 1.0 + unclip) * scale_y).ceil() as u32).min(orig_h);

            if x2 > x1 + 2 && y2 > y1 + 2 {
                rects.push(PhysicalRect {
                    x: x1,
                    y: y1,
                    width: x2 - x1,
                    height: y2 - y1,
                });
            }
        }

        Ok(rects)
    }

    fn should_flip_180(&self, crop: &RgbaImage) -> Result<bool> {
        let Some(cls_lock) = &self.cls else {
            return Ok(false);
        };
        let target_h = 48u32;
        let target_w = 192u32;
        let resized = resize(crop, target_w, target_h, FilterType::Triangle);
        let input = rgba_to_nchw_bgr(&resized, [0.5, 0.5, 0.5], [0.5, 0.5, 0.5]);
        let tensor = Tensor::from_array(([1usize, 3, target_h as usize, target_w as usize], input))?;
        let mut session = cls_lock.lock().unwrap();
        let outputs = session.run(ort::inputs![tensor])?;
        let (_, probs) = outputs[0].try_extract_tensor::<f32>()?;
        Ok(probs.len() >= 2 && probs[1] > probs[0] && probs[1] > 0.9)
    }

    fn recognize_line(&self, crop: &RgbaImage) -> Result<(String, f32)> {
        let h = 48u32;
        let aspect = crop.width().max(1) as f32 / crop.height().max(1) as f32;
        let w = ((h as f32 * aspect).ceil() as u32).clamp(8, 960);

        let resized = resize(crop, w, h, FilterType::Triangle);
        let rw = w as usize;
        let rh = h as usize;
        let input = rgba_to_nchw_bgr(&resized, [0.5, 0.5, 0.5], [0.5, 0.5, 0.5]);

        let tensor = Tensor::from_array(([1usize, 3, rh, rw], input))?;
        let mut session = self.rec.lock().unwrap();
        let outputs = session.run(ort::inputs![tensor])?;
        let (shape, logits) = outputs[0].try_extract_tensor::<f32>()?;
        if shape.len() < 3 {
            return Ok((String::new(), 0.0));
        }
        let steps = shape[1] as usize;
        let classes = shape[2] as usize;

        let mut text = String::new();
        let mut last_idx = 0usize;
        let mut conf_sum = 0.0f32;
        let mut conf_cnt = 0usize;

        for t in 0..steps {
            let row = &logits[t * classes..(t + 1) * classes];
            let (best_idx, best_val) = row
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .unwrap_or((0, &0.0));
            if best_idx > 0 && best_idx != last_idx {
                if let Some(ch) = self.charset.get(best_idx) {
                    text.push_str(ch);
                }
                conf_sum += *best_val;
                conf_cnt += 1;
            }
            last_idx = best_idx;
        }

        let conf = if conf_cnt > 0 {
            conf_sum / conf_cnt as f32
        } else {
            0.0
        };
        Ok((text, conf))
    }
}

fn rgba_to_nchw_bgr(img: &RgbaImage, mean: [f32; 3], std: [f32; 3]) -> Vec<f32> {
    let plane = (img.width() as usize) * (img.height() as usize);
    let mut input = vec![0.0f32; 3 * plane];
    for (idx, p) in img.as_raw().as_chunks::<4>().0.iter().enumerate() {
        input[idx] = (p[2] as f32 / 255.0 - mean[0]) / std[0];
        input[plane + idx] = (p[1] as f32 / 255.0 - mean[1]) / std[1];
        input[2 * plane + idx] = (p[0] as f32 / 255.0 - mean[2]) / std[2];
    }
    input
}

fn build_session(env: &Environment, path: &std::path::Path, cfg: &OcrConfig) -> Result<Session> {
    let mut builder = Session::builder(env)
        .map_err(|e| anyhow::anyhow!("Session::builder failed: {e}"))?
        .with_intra_threads(cfg.threads.max(1))
        .map_err(|e| anyhow::anyhow!("with_intra_threads failed: {e}"))?;
    if cfg.device == OcrDevice::Cuda {
        #[cfg(feature = "cuda")]
        {
            use ort::ep::CUDA;
            builder = builder
                .with_execution_providers([CUDA::default().build()])
                .map_err(|e| anyhow::anyhow!("CUDA EP failed: {e}"))?;
        }
        #[cfg(not(feature = "cuda"))]
        {
            tracing::warn!("CUDA requested in config, but binary was built without `cuda` feature; using CPU");
        }
    }
    builder
        .commit_from_file(path)
        .map_err(|e| anyhow::anyhow!("failed to load ONNX model {}: {e}", path.display()))
}

fn load_charset(rec_session: &Session, rec_path: &std::path::Path) -> Result<Vec<String>> {
    // Index 0 is CTC blank token.
    let mut chars = vec![String::new()];

    if let Ok(meta) = rec_session.metadata()
        && let Some(raw) = meta.custom("character")
    {
        for line in raw.lines() {
            chars.push(line.to_string());
        }
        chars.push(" ".to_string());
        return Ok(chars);
    }

    let fallback = rec_path
        .parent()
        .map(|p| p.join("ppocr_keys_v1.txt"))
        .filter(|p| p.exists());
    if let Some(dict_path) = fallback {
        let raw = std::fs::read_to_string(&dict_path)?;
        for line in raw.lines() {
            chars.push(line.to_string());
        }
        chars.push(" ".to_string());
        return Ok(chars);
    }

    anyhow::bail!(
        "character dictionary not found in ONNX metadata ('character') or ppocr_keys_v1.txt"
    )
}
