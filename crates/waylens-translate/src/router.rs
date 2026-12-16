use crate::deepl::DeepLTranslator;
use crate::free_bing::FreeBingTranslator;
use crate::free_google::FreeGoogleTranslator;
use crate::http::build_http_client;
use crate::openai::OpenAiTranslator;
use crate::{TextTranslator, VlmTranslator};
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::sync::Arc;
use waylens_core::{AppConfig, BackendKind};

pub struct TranslatorRegistry {
    text_backends: HashMap<String, Arc<dyn TextTranslator>>,
    vlm_backends: HashMap<String, Arc<dyn VlmTranslator>>,
    ordered_ids: Vec<String>,
    default_text_id: String,
    default_vlm_id: String,
}

impl TranslatorRegistry {
    pub fn from_config(cfg: &AppConfig) -> Result<Self> {
        let client = build_http_client(&cfg.network)?;
        let mut text_backends: HashMap<String, Arc<dyn TextTranslator>> = HashMap::new();
        let mut vlm_backends: HashMap<String, Arc<dyn VlmTranslator>> = HashMap::new();
        let mut ordered_ids = Vec::new();

        for b in &cfg.backends {
            if !b.enabled {
                continue;
            }
            ordered_ids.push(b.id.clone());
            match b.kind {
                BackendKind::FreeGoogle => {
                    text_backends.insert(
                        b.id.clone(),
                        Arc::new(FreeGoogleTranslator::new(
                            b.id.clone(),
                            b.name.clone(),
                            client.clone(),
                        )),
                    );
                }
                BackendKind::FreeBing => {
                    text_backends.insert(
                        b.id.clone(),
                        Arc::new(FreeBingTranslator::new(
                            b.id.clone(),
                            b.name.clone(),
                            client.clone(),
                        )),
                    );
                }
                BackendKind::OpenAiCompatible => {
                    let tr = Arc::new(OpenAiTranslator::new(b.clone(), client.clone()));
                    text_backends.insert(b.id.clone(), tr.clone());
                    if b.supports_vlm {
                        vlm_backends.insert(b.id.clone(), tr);
                    }
                }
                BackendKind::DeepL => {
                    text_backends.insert(
                        b.id.clone(),
                        Arc::new(DeepLTranslator::new(b.clone(), client.clone())),
                    );
                }
            }
        }

        Ok(Self {
            text_backends,
            vlm_backends,
            ordered_ids,
            default_text_id: cfg.general.default_text_backend.clone(),
            default_vlm_id: cfg.general.default_vlm_backend.clone(),
        })
    }

    pub fn get_text(&self, id: Option<&str>) -> Result<Arc<dyn TextTranslator>> {
        let target = id.unwrap_or(&self.default_text_id);
        self.text_backends
            .get(target)
            .cloned()
            .or_else(|| self.ordered_ids.first().and_then(|k| self.text_backends.get(k).cloned()))
            .with_context(|| format!("no enabled translation backend found for '{target}'"))
    }

    pub fn get_vlm(&self, id: Option<&str>) -> Result<Arc<dyn VlmTranslator>> {
        let target = id.unwrap_or(&self.default_vlm_id);
        self.vlm_backends
            .get(target)
            .cloned()
            .with_context(|| format!("no enabled VLM backend configured for '{target}'"))
    }

    pub fn list_text_backends(&self) -> Vec<(String, String)> {
        self.ordered_ids
            .iter()
            .filter_map(|id| {
                self.text_backends
                    .get(id)
                    .map(|b| (id.clone(), b.name().to_string()))
            })
            .collect()
    }
}
