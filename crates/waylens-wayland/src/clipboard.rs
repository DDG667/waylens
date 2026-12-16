use anyhow::{Context, Result, bail};
use std::io::Write;
use std::process::{Command, Stdio};

fn run_wl_paste(primary: bool) -> Option<String> {
    let mut cmd = Command::new("wl-paste");
    if primary {
        cmd.arg("--primary");
    }
    cmd.arg("--no-newline");
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

/// Read selected text from Wayland primary selection, falling back to clipboard.
pub fn read_selection_or_clipboard() -> Result<String> {
    if let Some(primary) = run_wl_paste(true) {
        return Ok(primary);
    }
    if let Some(clip) = run_wl_paste(false) {
        return Ok(clip);
    }
    bail!("primary selection and clipboard are both empty (or wl-paste failed)")
}

/// Copy text to the Wayland clipboard using `wl-copy`.
pub fn copy_to_clipboard(text: &str) -> Result<()> {
    let mut child = Command::new("wl-copy")
        .stdin(Stdio::piped())
        .spawn()
        .context("failed to launch wl-copy")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(text.as_bytes())?;
    }
    let status = child.wait()?;
    if !status.success() {
        bail!("wl-copy exited with status {status}");
    }
    Ok(())
}
