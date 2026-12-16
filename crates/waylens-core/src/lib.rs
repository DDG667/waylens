pub mod config;
pub mod context;
pub mod geometry;
pub mod ocr;
pub mod translate;

pub use config::{
    AppConfig, GeneralConfig, NetworkConfig, OcrConfig, OcrDevice, ProxyMode, WatchConfig,
    WatchOutputMode, config_path, data_dir, db_path, models_dir, socket_path,
};
pub use context::ContextBuffer;
pub use geometry::{LogicalRect, OutputGeometry, PhysicalRect};
pub use ocr::{OcrBox, OcrParagraph, OcrResult, TextDirection};
pub use translate::{
    BackendConfig, BackendKind, ContextTurn, GlossaryEntry, TranslateRequest, TranslateResponse,
    VlmRequest, VlmResponse,
};
