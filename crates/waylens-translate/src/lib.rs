pub mod deepl;
pub mod free_bing;
pub mod free_google;
pub mod http;
pub mod openai;
pub mod router;

use anyhow::Result;
use async_trait::async_trait;
use waylens_core::{TranslateRequest, TranslateResponse, VlmRequest, VlmResponse};

pub use router::TranslatorRegistry;

#[async_trait]
pub trait TextTranslator: Send + Sync {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    async fn translate(&self, req: &TranslateRequest) -> Result<TranslateResponse>;
}

#[async_trait]
pub trait VlmTranslator: Send + Sync {
    fn id(&self) -> &str;
    fn name(&self) -> &str;
    async fn translate_image(&self, req: &VlmRequest) -> Result<VlmResponse>;
}
