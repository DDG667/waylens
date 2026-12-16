use crate::TextTranslator;
use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use reqwest::Client;
use serde_json::{Value, json};
use std::time::Instant;
use waylens_core::{BackendConfig, TranslateRequest, TranslateResponse};

pub struct DeepLTranslator {
    cfg: BackendConfig,
    client: Client,
}

impl DeepLTranslator {
    pub fn new(cfg: BackendConfig, client: Client) -> Self {
        Self { cfg, client }
    }

    fn endpoint(&self) -> &str {
        self.cfg
            .base_url
            .as_deref()
            .unwrap_or("https://api-free.deepl.com/v2/translate")
    }
}

#[async_trait]
impl TextTranslator for DeepLTranslator {
    fn id(&self) -> &str {
        &self.cfg.id
    }

    fn name(&self) -> &str {
        &self.cfg.name
    }

    async fn translate(&self, req: &TranslateRequest) -> Result<TranslateResponse> {
        let start = Instant::now();
        let target = map_deepl_lang(&req.target_lang);
        let endpoint = self.endpoint();
        let official_key = self
            .cfg
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty());

        let body = if let Some(key) = official_key
            && !endpoint.contains("deeplx")
        {
            let mut payload = json!({
                "text": [&req.text],
                "target_lang": target,
            });
            if req.source_lang != "auto" && !req.source_lang.is_empty() {
                payload["source_lang"] = json!(map_deepl_lang(&req.source_lang));
            }
            let resp = self
                .client
                .post(endpoint)
                .header("Authorization", format!("DeepL-Auth-Key {key}"))
                .json(&payload)
                .send()
                .await
                .context("DeepL API request failed")?;
            let status = resp.status();
            let txt = resp.text().await?;
            if !status.is_success() {
                bail!("DeepL API returned HTTP {status}: {txt}");
            }
            txt
        } else {
            // DeepLX-compatible schema
            let source = if req.source_lang.is_empty() {
                "auto"
            } else {
                map_deepl_lang(&req.source_lang)
            };
            let payload = json!({
                "text": req.text,
                "source_lang": source,
                "target_lang": target,
            });
            let mut req_builder = self.client.post(endpoint).json(&payload);
            if let Some(key) = &self.cfg.api_key
                && !key.trim().is_empty()
            {
                req_builder = req_builder.bearer_auth(key.trim());
            }
            let resp = req_builder.send().await.context("DeepLX request failed")?;
            let status = resp.status();
            let txt = resp.text().await?;
            if !status.is_success() {
                bail!("DeepLX returned HTTP {status}: {txt}");
            }
            txt
        };

        let (translated, detected) = parse_deepl_or_deeplx_response(&body)?;
        Ok(TranslateResponse {
            translated_text: translated,
            detected_source_lang: detected,
            backend_id: self.cfg.id.clone(),
            from_cache: false,
            elapsed_ms: start.elapsed().as_millis() as u64,
        })
    }
}

fn map_deepl_lang(lang: &str) -> &str {
    match lang {
        "zh-CN" | "zh-Hans" | "zh" => "ZH",
        "zh-TW" | "zh-Hant" => "ZH-HANT",
        "en" | "en-US" => "EN",
        "ja" => "JA",
        "ko" => "KO",
        "auto" => "auto",
        other => other,
    }
}

pub fn parse_deepl_or_deeplx_response(body: &str) -> Result<(String, Option<String>)> {
    let val: Value = serde_json::from_str(body).context("invalid DeepL/DeepLX JSON")?;
    if let Some(translations) = val.get("translations").and_then(|v| v.as_array()) {
        let first = translations
            .first()
            .context("empty DeepL translations array")?;
        let text = first
            .get("text")
            .and_then(|v| v.as_str())
            .context("missing text in DeepL response")?
            .trim()
            .to_string();
        let detected = first
            .get("detected_source_language")
            .and_then(|v| v.as_str())
            .map(ToString::to_string);
        return Ok((text, detected));
    }

    if let Some(data) = val.get("data").and_then(|v| v.as_str()) {
        let detected = val
            .get("source_lang")
            .and_then(|v| v.as_str())
            .map(ToString::to_string);
        return Ok((data.trim().to_string(), detected));
    }

    bail!("unrecognized DeepL/DeepLX response format")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_official_and_deeplx_responses() {
        let official = r#"{"translations":[{"detected_source_language":"EN","text":"你好，世界"}]}"#;
        let (t1, l1) = parse_deepl_or_deeplx_response(official).unwrap();
        assert_eq!(t1, "你好，世界");
        assert_eq!(l1.as_deref(), Some("EN"));

        let deeplx = r#"{"code":200,"data":"你好，世界","source_lang":"EN","target_lang":"ZH"}"#;
        let (t2, l2) = parse_deepl_or_deeplx_response(deeplx).unwrap();
        assert_eq!(t2, "你好，世界");
        assert_eq!(l2.as_deref(), Some("EN"));
    }
}
