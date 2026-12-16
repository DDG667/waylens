use crate::TextTranslator;
use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use reqwest::Client;
use serde_json::Value;
use std::time::Instant;
use waylens_core::{TranslateRequest, TranslateResponse};

pub struct FreeGoogleTranslator {
    id: String,
    name: String,
    client: Client,
}

impl FreeGoogleTranslator {
    pub fn new(id: String, name: String, client: Client) -> Self {
        Self { id, name, client }
    }
}

#[async_trait]
impl TextTranslator for FreeGoogleTranslator {
    fn id(&self) -> &str {
        &self.id
    }

    fn name(&self) -> &str {
        &self.name
    }

    async fn translate(&self, req: &TranslateRequest) -> Result<TranslateResponse> {
        let start = Instant::now();
        let sl = normalize_google_lang(&req.source_lang);
        let tl = normalize_google_lang(&req.target_lang);
        let q = urlencoding::encode(&req.text);
        let url = format!(
            "https://translate.googleapis.com/translate_a/single?client=gtx&sl={sl}&tl={tl}&dt=t&q={q}"
        );

        let resp = self
            .client
            .get(&url)
            .send()
            .await
            .context("Google Translate request failed")?;
        if !resp.status().is_success() {
            bail!("Google Translate returned HTTP {}", resp.status());
        }
        let body = resp.text().await?;
        let (translated, detected) = parse_google_response(&body)?;

        Ok(TranslateResponse {
            translated_text: translated,
            detected_source_lang: detected,
            backend_id: self.id.clone(),
            from_cache: false,
            elapsed_ms: start.elapsed().as_millis() as u64,
        })
    }
}

fn normalize_google_lang(lang: &str) -> &str {
    match lang {
        "" | "auto" => "auto",
        other => other,
    }
}

pub fn parse_google_response(body: &str) -> Result<(String, Option<String>)> {
    let val: Value = serde_json::from_str(body).context("invalid Google Translate JSON")?;
    let segments = val
        .get(0)
        .and_then(|v| v.as_array())
        .context("missing translation segments in Google response")?;

    let mut out = String::new();
    for seg in segments {
        if let Some(piece) = seg.get(0).and_then(|v| v.as_str()) {
            out.push_str(piece);
        }
    }
    let detected = val.get(2).and_then(|v| v.as_str()).map(ToString::to_string);
    Ok((out.trim().to_string(), detected))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_google_gtx_response() {
        let sample = r#"[[["你好，","Hello, ",null,null,1],["世界","world",null,null,1]],null,"en"]"#;
        let (text, lang) = parse_google_response(sample).unwrap();
        assert_eq!(text, "你好，世界");
        assert_eq!(lang.as_deref(), Some("en"));
    }
}
