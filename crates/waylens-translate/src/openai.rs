use crate::{TextTranslator, VlmTranslator};
use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use base64::Engine;
use reqwest::Client;
use serde_json::{Value, json};
use std::time::Instant;
use waylens_core::{
    BackendConfig, ContextTurn, GlossaryEntry, TranslateRequest, TranslateResponse, VlmRequest,
    VlmResponse,
};

pub struct OpenAiTranslator {
    cfg: BackendConfig,
    client: Client,
}

impl OpenAiTranslator {
    pub fn new(cfg: BackendConfig, client: Client) -> Self {
        Self { cfg, client }
    }

    fn endpoint(&self) -> String {
        let base = self
            .cfg
            .base_url
            .as_deref()
            .unwrap_or("https://api.openai.com/v1")
            .trim_end_matches('/');
        if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        }
    }

    fn model(&self) -> &str {
        self.cfg.model.as_deref().unwrap_or("gpt-4o-mini")
    }

    async fn post_chat(&self, payload: Value) -> Result<String> {
        let mut req = self.client.post(self.endpoint()).json(&payload);
        if let Some(key) = &self.cfg.api_key
            && !key.trim().is_empty()
        {
            req = req.bearer_auth(key.trim());
        }
        let resp = req.send().await.context("OpenAI-compatible request failed")?;
        let status = resp.status();
        let body = resp.text().await?;
        if !status.is_success() {
            bail!("OpenAI-compatible endpoint returned HTTP {status}: {body}");
        }
        extract_chat_content(&body)
    }
}

#[async_trait]
impl TextTranslator for OpenAiTranslator {
    fn id(&self) -> &str {
        &self.cfg.id
    }

    fn name(&self) -> &str {
        &self.cfg.name
    }

    async fn translate(&self, req: &TranslateRequest) -> Result<TranslateResponse> {
        let start = Instant::now();
        let system = build_text_system_prompt(
            self.cfg.system_prompt.as_deref(),
            &req.source_lang,
            &req.target_lang,
            &req.glossary,
            &req.context,
        );

        let payload = json!({
            "model": self.model(),
            "temperature": 0.2,
            "messages": [
                { "role": "system", "content": system },
                { "role": "user", "content": req.text }
            ]
        });

        let translated = self.post_chat(payload).await?;
        Ok(TranslateResponse {
            translated_text: translated,
            detected_source_lang: None,
            backend_id: self.cfg.id.clone(),
            from_cache: false,
            elapsed_ms: start.elapsed().as_millis() as u64,
        })
    }
}

#[async_trait]
impl VlmTranslator for OpenAiTranslator {
    fn id(&self) -> &str {
        &self.cfg.id
    }

    fn name(&self) -> &str {
        &self.cfg.name
    }

    async fn translate_image(&self, req: &VlmRequest) -> Result<VlmResponse> {
        if !self.cfg.supports_vlm {
            bail!("backend '{}' does not have VLM enabled", self.cfg.id);
        }
        let start = Instant::now();
        let b64 = base64::engine::general_purpose::STANDARD.encode(&req.image_bytes);
        let data_uri = format!("data:{};base64,{b64}", req.mime_type);

        let system = build_vlm_system_prompt(
            self.cfg.system_prompt.as_deref(),
            &req.source_lang,
            &req.target_lang,
            &req.set_of_mark_ids,
            &req.glossary,
            &req.context,
        );

        let payload = json!({
            "model": self.model(),
            "temperature": 0.2,
            "messages": [
                { "role": "system", "content": system },
                {
                    "role": "user",
                    "content": [
                        { "type": "text", "text": "Translate the text in this screenshot." },
                        { "type": "image_url", "image_url": { "url": data_uri } }
                    ]
                }
            ]
        });

        let raw = self.post_chat(payload).await?;
        let mark_translations = if req.set_of_mark_ids.is_empty() {
            Vec::new()
        } else {
            parse_set_of_mark_json(&raw)
        };

        Ok(VlmResponse {
            translated_text: raw,
            mark_translations,
            backend_id: self.cfg.id.clone(),
            elapsed_ms: start.elapsed().as_millis() as u64,
        })
    }
}

pub fn build_text_system_prompt(
    custom_prompt: Option<&str>,
    source_lang: &str,
    target_lang: &str,
    glossary: &[GlossaryEntry],
    context: &[ContextTurn],
) -> String {
    let mut prompt = custom_prompt
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            format!(
                "You are a precise translator. Translate the user's text from {source_lang} into {target_lang}. Output ONLY the translation without explanations, notes, or markdown wrappers. Preserve tone, formatting, and line breaks."
            )
        });

    append_glossary_and_context(&mut prompt, glossary, context);
    prompt
}

fn build_vlm_system_prompt(
    custom_prompt: Option<&str>,
    source_lang: &str,
    target_lang: &str,
    mark_ids: &[usize],
    glossary: &[GlossaryEntry],
    context: &[ContextTurn],
) -> String {
    let mut prompt = custom_prompt
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            if mark_ids.is_empty() {
                format!(
                    "You are an expert visual translator for software UI, games, and manga. Read all visible text in the image (from {source_lang}) and translate it naturally into {target_lang}. Output ONLY the translation."
                )
            } else {
                format!(
                    "The image contains numbered text region tags ({mark_ids:?}). Read the text inside each numbered region (from {source_lang}) and translate into {target_lang}. Return ONLY a valid JSON object mapping each region number string to its translation, e.g. {{\"1\": \"...\", \"2\": \"...\"}}."
                )
            }
        });

    append_glossary_and_context(&mut prompt, glossary, context);
    prompt
}

fn append_glossary_and_context(
    prompt: &mut String,
    glossary: &[GlossaryEntry],
    context: &[ContextTurn],
) {
    if !glossary.is_empty() {
        prompt.push_str("\n\nGlossary (must follow consistently):\n");
        for g in glossary {
            if let Some(note) = &g.note {
                prompt.push_str(&format!("- {} -> {} ({})\n", g.source_term, g.target_term, note));
            } else {
                prompt.push_str(&format!("- {} -> {}\n", g.source_term, g.target_term));
            }
        }
    }
    if !context.is_empty() {
        prompt.push_str("\nRecent dialogue context for pronoun/character consistency:\n");
        for c in context {
            prompt.push_str(&format!("Source: {}\nTranslation: {}\n", c.source, c.translated));
        }
    }
}

pub fn extract_chat_content(body: &str) -> Result<String> {
    let val: Value = serde_json::from_str(body).context("invalid OpenAI chat JSON")?;
    let content = val
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(|v| v.as_str())
        .context("missing choices[0].message.content in OpenAI response")?;
    Ok(content.trim().to_string())
}

fn parse_set_of_mark_json(raw: &str) -> Vec<(usize, String)> {
    let cleaned = raw
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(cleaned) else {
        return Vec::new();
    };
    let mut pairs = Vec::new();
    for (k, v) in map {
        if let (Ok(id), Some(text)) = (k.parse::<usize>(), v.as_str()) {
            pairs.push((id, text.to_string()));
        }
    }
    pairs.sort_by_key(|(id, _)| *id);
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_glossary_and_context_in_prompt() {
        let glossary = vec![GlossaryEntry {
            source_term: "桜".into(),
            target_term: "小樱".into(),
            note: Some("女主".into()),
        }];
        let ctx = vec![ContextTurn {
            source: "行くぞ".into(),
            translated: "出发吧".into(),
        }];
        let p = build_text_system_prompt(None, "ja", "zh-CN", &glossary, &ctx);
        assert!(p.contains("桜 -> 小樱 (女主)"));
        assert!(p.contains("Source: 行くぞ"));
    }

    #[test]
    fn extracts_chat_and_som_json() {
        let resp = r#"{"choices":[{"message":{"content":"  你好世界  "}}]}"#;
        assert_eq!(extract_chat_content(resp).unwrap(), "你好世界");

        let som = "```json\n{\"2\": \"第二句\", \"1\": \"第一句\"}\n```";
        assert_eq!(
            parse_set_of_mark_json(som),
            vec![(1, "第一句".into()), (2, "第二句".into())]
        );
    }
}
