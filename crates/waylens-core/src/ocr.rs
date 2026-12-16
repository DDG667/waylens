use crate::geometry::PhysicalRect;
use serde::{Deserialize, Serialize};

/// Dominant reading direction for an OCR region or paragraph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextDirection {
    Horizontal,
    Vertical,
}

/// A single recognized text line/box in image-local physical pixel coordinates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrBox {
    pub bbox: PhysicalRect,
    pub text: String,
    pub confidence: f32,
    pub direction: TextDirection,
}

/// A merged paragraph composed of one or more adjacent OCR boxes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrParagraph {
    pub bbox: PhysicalRect,
    pub text: String,
    pub direction: TextDirection,
    pub boxes: Vec<OcrBox>,
}

/// Complete OCR output for an input image.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OcrResult {
    pub direction: TextDirection,
    pub paragraphs: Vec<OcrParagraph>,
    pub raw_boxes: Vec<OcrBox>,
    pub elapsed_ms: u64,
}

impl OcrResult {
    /// Join all paragraphs into a single displayable string.
    pub fn full_text(&self) -> String {
        self.paragraphs
            .iter()
            .map(|p| p.text.as_str())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}
