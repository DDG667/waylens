use crate::translate::{BackendConfig, BackendKind};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Network proxy selection mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    #[default]
    System,
    Direct,
    Custom,
}

/// Local OCR execution provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OcrDevice {
    #[default]
    Cpu,
    Cuda,
}

/// Default output surface when live watch mode is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum WatchOutputMode {
    #[default]
    Subtitle,
    Overlay,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneralConfig {
    pub default_source_lang: String,
    pub default_target_lang: String,
    pub default_text_backend: String,
    pub default_vlm_backend: String,
    pub auto_copy: bool,
    pub history_retention_days: u32,
    pub enable_tray: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            default_source_lang: "auto".into(),
            default_target_lang: "zh-CN".into(),
            default_text_backend: "free-google".into(),
            default_vlm_backend: "openai-vlm".into(),
            auto_copy: false,
            history_retention_days: 90,
            enable_tray: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkConfig {
    pub proxy_mode: ProxyMode,
    #[serde(default)]
    pub proxy_url: Option<String>,
    pub model_mirror: String,
    pub request_timeout_secs: u64,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            proxy_mode: ProxyMode::System,
            proxy_url: None,
            model_mirror: "https://huggingface.co".into(),
            request_timeout_secs: 30,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrConfig {
    pub model_pack: String,
    pub device: OcrDevice,
    pub cuda_idle_unload_secs: u64,
    pub vertical_ratio_thresh: f32,
    pub threads: usize,
}

impl Default for OcrConfig {
    fn default() -> Self {
        Self {
            model_pack: "ppocr_v4_mobile".into(),
            device: OcrDevice::Cpu,
            cuda_idle_unload_secs: 60,
            vertical_ratio_thresh: 1.35,
            threads: 4,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WatchConfig {
    pub interval_ms: u64,
    pub diff_threshold: f32,
    pub debounce_ms: u64,
    pub text_similarity_threshold: f32,
    pub output_mode: WatchOutputMode,
    pub context_turns: usize,
}

impl Default for WatchConfig {
    fn default() -> Self {
        Self {
            interval_ms: 500,
            diff_threshold: 0.02,
            debounce_ms: 250,
            text_similarity_threshold: 0.92,
            output_mode: WatchOutputMode::Subtitle,
            context_turns: 6,
        }
    }
}

/// Top-level WayLens configuration stored in `~/.config/waylens/config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub general: GeneralConfig,
    #[serde(default)]
    pub network: NetworkConfig,
    #[serde(default)]
    pub ocr: OcrConfig,
    #[serde(default)]
    pub watch: WatchConfig,
    #[serde(default = "default_backends")]
    pub backends: Vec<BackendConfig>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            general: GeneralConfig::default(),
            network: NetworkConfig::default(),
            ocr: OcrConfig::default(),
            watch: WatchConfig::default(),
            backends: default_backends(),
        }
    }
}

fn default_backends() -> Vec<BackendConfig> {
    vec![
        BackendConfig {
            id: "free-google".into(),
            name: "Google Translate (Free)".into(),
            kind: BackendKind::FreeGoogle,
            base_url: None,
            api_key: None,
            model: None,
            supports_vlm: false,
            system_prompt: None,
            enabled: true,
        },
        BackendConfig {
            id: "free-bing".into(),
            name: "Bing Translator (Free)".into(),
            kind: BackendKind::FreeBing,
            base_url: None,
            api_key: None,
            model: None,
            supports_vlm: false,
            system_prompt: None,
            enabled: true,
        },
        BackendConfig {
            id: "openai-vlm".into(),
            name: "OpenAI Compatible (LLM/VLM)".into(),
            kind: BackendKind::OpenAiCompatible,
            base_url: Some("https://api.openai.com/v1".into()),
            api_key: None,
            model: Some("gpt-4o-mini".into()),
            supports_vlm: true,
            system_prompt: None,
            enabled: false,
        },
        BackendConfig {
            id: "deepl".into(),
            name: "DeepL / DeepLX".into(),
            kind: BackendKind::DeepL,
            base_url: Some("https://api-free.deepl.com/v2/translate".into()),
            api_key: None,
            model: None,
            supports_vlm: false,
            system_prompt: None,
            enabled: false,
        },
    ]
}

/// Path to `~/.config/waylens/config.toml`.
pub fn config_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("waylens")
        .join("config.toml")
}

/// Path to `~/.local/share/waylens`.
pub fn data_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("waylens")
}

/// Path to `~/.local/share/waylens/models`.
pub fn models_dir() -> PathBuf {
    data_dir().join("models")
}

/// Path to `~/.local/share/waylens/waylens.db`.
pub fn db_path() -> PathBuf {
    data_dir().join("waylens.db")
}

/// Path to `$XDG_RUNTIME_DIR/waylens.sock`.
pub fn socket_path() -> PathBuf {
    dirs::runtime_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("waylens.sock")
}
