use crate::TextTranslator;
use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use reqwest::Client;
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use waylens_core::{TranslateRequest, TranslateResponse};

struct CachedToken {
    token: String,
    fetched_at: Instant,
}

pub struct FreeBingTranslator {
    id: String,
    name: String,
    client: Client,
    token_cache: Mutex<Option<CachedToken>>,
}

impl FreeBingTranslator {
    pub fn new(id: String, name: String, client: Client) -> Self {
        Self {
            id,
            name,
            client,
            token_cache: Mutex::new(None),
        }
    }

    async fn auth_token(&self) -> Result<String> {
        let mut guard = self.token_cache.lock().await;
        if let Some(cached) = &*guard
            && cached.fetched_at.elapsed() < Duration::from_secs(480)
        {
            return Ok(cached.token.clone());
        }

        let resp = self
            .client
            .get("https://edge.microsoft.com/translate/auth")
            .send()
            .await
            .context("Bing auth token request failed")?;
        if !resp.status().is_success() {
            bail!("Bing auth endpoint returned HTTP {}", resp.status());
        }
        let token = resp.text().await?.trim().to_string();
        if token.is_empty() {
            bail!("Bing auth endpoint returned empty token");
        }
        *guard = Some(CachedToken {
            token: token.clone(),
            fetched_at: Instant::now(),
        });
        Ok(token)
    }
}

#[async_trait]
impl TextTranslator for FreeBingTranslator {
    fn id(&self) -> &str {
        &self.id
    }

    fn name(&self) -> &str {
        &self.name
    }

    async fn translate(&self, req: &TranslateRequest) -> Result<TranslateResponse> {
        let start = Instant::now();
        let token = self.auth_token().await?;
        let to = map_bing_lang(&req.target_lang);
        let mut url = format!(
            "https://api-edge.cognitive.microsofttranslator.com/translate?api-version=3.0&to={to}"
        );
        if req.source_lang != "auto" && !req.source_lang.is_empty() {
            let from = map_bing_lang(&req.source_lang);
            url.push_str(&format!("&from={from}"));
        }

        let resp = self
            .client
            .post(&url)
            .bearer_auth(&token)
            .json(&json!([{ "Text": req.text }]))
            .send()
            .await
            .context("Bing Translate request failed")?;
        if !resp.status().is_success() {
            bail!("Bing Translate returned HTTP {}", resp.status());
        }
        let body = resp.text().await?;
        let (translated, detected) = parse_bing_response(&body)?;

        Ok(TranslateResponse {
            translated_text: translated,
            detected_source_lang: detected,
            backend_id: self.id.clone(),
            from_cache: false,
            elapsed_ms: start.elapsed().as_millis() as u64,
        })
    }
}

fn map_bing_lang(lang: &str) -> &str {
    match lang {
        "zh-CN" | "zh" => "zh-Hans",
        "zh-TW" => "zh-Hant",
        other => other,
    }
}

pub fn parse_bing_response(body: &str) -> Result<(String, Option<String>)> {
    let val: Value = serde_json::from_str(body).context("invalid Bing Translate JSON")?;
    let first = val
        .get(0)
        .context("empty Bing Translate response array")?;
    let detected = first
        .get("detectedLanguage")
        .and_then(|d| d.get("language"))
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    let translated = first
        .get("translations")
        .and_then(|t| t.get(0))
        .and_then(|t| t.get("text"))
        .and_then(|v| v.as_str())
        .context("missing translation text in Bing response")?
        .trim()
        .to_string();
    Ok((translated, detected))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bing_response() {
        let sample = r#"[{"detectedLanguage":{"language":"en","score":1.0},"translations":[{"text":"你好世界","to":"zh-Hans"}]}]"#;
        let (text, lang) = parse_bing_response(sample).unwrap();
        assert_eq!(text, "你好世界");
        assert_eq!(lang.as_deref(), Some("en"));
    }
}
