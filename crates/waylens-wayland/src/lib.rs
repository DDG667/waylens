pub mod clipboard;
pub mod outputs;
pub mod screencopy;

pub use clipboard::{copy_to_clipboard, read_selection_or_clipboard};
pub use outputs::{focused_output, list_outputs, parse_niri_outputs_json};
pub use screencopy::{CapturedFrame, WaylandCapturer, capture_output, capture_output_region};
