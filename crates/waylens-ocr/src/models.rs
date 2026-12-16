use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use reqwest::Proxy;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tokio::io::AsyncWriteExt;
use waylens_core::{NetworkConfig, ProxyMode};

#[derive(Debug, Clone)]
pub struct ModelFileSpec {
    pub filename: &'static str,
    pub repo_path: &'static str,
    pub required: bool,
    pub expected_sha256: Option<&'static str>,
}

#[derive(Debug, Clone)]
pub struct ModelStatus {
    pub pack: String,
    pub det_path: PathBuf,
    pub rec_path: PathBuf,
    pub cls_path: PathBuf,
    pub ready: bool,
    pub missing: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct DownloadProgress {
    pub filename: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
}

pub const PPOCR_V4_MOBILE: &[ModelFileSpec] = &[
    ModelFileSpec {
        filename: "ch_PP-OCRv4_det_infer.onnx",
        repo_path: "SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_det_infer.onnx",
        required: true,
        expected_sha256: None,
    },
    ModelFileSpec {
        filename: "ch_PP-OCRv4_rec_infer.onnx",
        repo_path: "SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_rec_infer.onnx",
        required: true,
        expected_sha256: None,
    },
    ModelFileSpec {
        filename: "ch_ppocr_mobile_v2.0_cls_infer.onnx",
        repo_path: "SWHL/RapidOCR/resolve/main/PP-OCRv3/ch_ppocr_mobile_v2.0_cls_infer.onnx",
        required: false,
        expected_sha256: None,
    },
];

pub struct ModelManager {
    models_dir: PathBuf,
    pack: String,
}

impl ModelManager {
    pub fn new(models_dir: PathBuf, pack: impl Into<String>) -> Self {
        Self {
            models_dir,
            pack: pack.into(),
        }
    }

    pub fn pack_dir(&self) -> PathBuf {
        self.models_dir.join(&self.pack)
    }

    pub fn status(&self) -> ModelStatus {
        let dir = self.pack_dir();
        let det_path = dir.join("ch_PP-OCRv4_det_infer.onnx");
        let rec_path = dir.join("ch_PP-OCRv4_rec_infer.onnx");
        let cls_path = dir.join("ch_ppocr_mobile_v2.0_cls_infer.onnx");

        let mut missing = Vec::new();
        for spec in PPOCR_V4_MOBILE {
            let p = dir.join(spec.filename);
            if spec.required && !is_nonempty_file(&p) {
                missing.push(spec.filename.to_string());
            }
        }

        ModelStatus {
            pack: self.pack.clone(),
            det_path,
            rec_path,
            cls_path,
            ready: missing.is_empty(),
            missing,
        }
    }

    pub async fn download_missing<F>(
        &self,
        network: &NetworkConfig,
        mirror_override: Option<&str>,
        mut on_progress: F,
    ) -> Result<ModelStatus>
    where
        F: FnMut(DownloadProgress),
    {
        let dir = self.pack_dir();
        tokio::fs::create_dir_all(&dir).await?;

        let client = build_download_client(network)?;
        let mirror = mirror_override
            .unwrap_or(&network.model_mirror)
            .trim_end_matches('/');

        for spec in PPOCR_V4_MOBILE {
            let dst = dir.join(spec.filename);
            if is_nonempty_file(&dst) {
                continue;
            }
            let url = format!("{mirror}/{}", spec.repo_path);
            tracing::info!(file = spec.filename, %url, "downloading OCR model");
            if let Err(err) =
                download_file(&client, &url, &dst, spec, &mut on_progress).await
            {
                if spec.required {
                    return Err(err);
                }
                tracing::warn!(file = spec.filename, error = %err, "optional model download failed");
            }
        }

        Ok(self.status())
    }
}

fn is_nonempty_file(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.len() > 0)
        .unwrap_or(false)
}

fn build_download_client(network: &NetworkConfig) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(20))
        .user_agent("waylens/0.1");

    match network.proxy_mode {
        ProxyMode::System => {}
        ProxyMode::Direct => {
            builder = builder.no_proxy();
        }
        ProxyMode::Custom => {
            if let Some(url) = &network.proxy_url
                && !url.trim().is_empty()
            {
                builder = builder.proxy(Proxy::all(url.trim())?);
            }
        }
    }

    Ok(builder.build()?)
}

async fn download_file<F>(
    client: &reqwest::Client,
    url: &str,
    dst: &Path,
    spec: &ModelFileSpec,
    on_progress: &mut F,
) -> Result<()>
where
    F: FnMut(DownloadProgress),
{
    let resp = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("failed to request {url}"))?;
    if !resp.status().is_success() {
        bail!("HTTP {} downloading {}", resp.status(), url);
    }

    let total_bytes = resp.content_length();
    let part = dst.with_extension("onnx.part");
    let mut file = tokio::fs::File::create(&part).await?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;

    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk?;
        file.write_all(&bytes).await?;
        hasher.update(&bytes);
        downloaded += bytes.len() as u64;
        on_progress(DownloadProgress {
            filename: spec.filename.to_string(),
            downloaded_bytes: downloaded,
            total_bytes,
        });
    }
    file.flush().await?;
    drop(file);

    if let Some(expected) = spec.expected_sha256 {
        let actual = hex::encode(hasher.finalize());
        if actual != expected {
            let _ = tokio::fs::remove_file(&part).await;
            bail!("SHA-256 mismatch for {}: expected {expected}, got {actual}", spec.filename);
        }
    }

    tokio::fs::rename(&part, dst).await?;
    Ok(())
}
