use serde::{Deserialize, Serialize};

/// Supported translation/VLM backend protocols.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    FreeGoogle,
    FreeBing,
    OpenAiCompatible,
    DeepL,
}

/// Configuration for a named translation or VLM backend profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendConfig {
    pub id: String,
    pub name: String,
    pub kind: BackendKind,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub supports_vlm: bool,
    #[serde(default)]
    pub system_prompt: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

/// A glossary term pair injected into prompts or applied during translation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlossaryEntry {
    pub source_term: String,
    pub target_term: String,
    #[serde(default)]
    pub note: Option<String>,
}

/// A prior source/translation pair kept for conversational continuity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextTurn {
    pub source: String,
    pub translated: String,
}

/// Request sent to a text translation backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslateRequest {
    pub text: String,
    pub source_lang: String,
    pub target_lang: String,
    #[serde(default)]
    pub glossary: Vec<GlossaryEntry>,
    #[serde(default)]
    pub context: Vec<ContextTurn>,
}

/// Result returned from a text translation backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslateResponse {
    pub translated_text: String,
    pub detected_source_lang: Option<String>,
    pub backend_id: String,
    pub from_cache: bool,
    pub elapsed_ms: u64,
}

/// Request sent to a Vision-Language Model (VLM) backend for direct image translation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VlmRequest {
    pub image_bytes: Vec<u8>,
    pub mime_type: String,
    pub source_lang: String,
    pub target_lang: String,
    pub set_of_mark_ids: Vec<usize>,
    #[serde(default)]
    pub glossary: Vec<GlossaryEntry>,
    #[serde(default)]
    pub context: Vec<ContextTurn>,
}

/// Result returned from a VLM backend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VlmResponse {
    pub translated_text: String,
    pub mark_translations: Vec<(usize, String)>,
    pub backend_id: String,
    pub elapsed_ms: u64,
}
