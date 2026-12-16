use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::HashMap;
use std::process::Command;
use waylens_core::OutputGeometry;

#[derive(Debug, Deserialize)]
struct NiriOutput {
    name: String,
    #[serde(default)]
    modes: Vec<NiriMode>,
    #[serde(default)]
    current_mode: Option<usize>,
    #[serde(default)]
    logical: Option<NiriLogical>,
}

#[derive(Debug, Deserialize)]
struct NiriMode {
    width: u32,
    height: u32,
}

#[derive(Debug, Deserialize)]
struct NiriLogical {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    scale: f64,
}

/// Parse `niri msg -j outputs` JSON into `Vec<OutputGeometry>`.
pub fn parse_niri_outputs_json(json: &str, focused_name: Option<&str>) -> Result<Vec<OutputGeometry>> {
    let map: HashMap<String, NiriOutput> =
        serde_json::from_str(json).context("failed to parse niri outputs JSON")?;

    let mut outputs = Vec::with_capacity(map.len());
    for (key, item) in map {
        let name = if item.name.is_empty() { key } else { item.name };
        let logical = match item.logical {
            Some(l) => l,
            None => continue, // disabled output
        };
        let (phys_w, phys_h) = item
            .current_mode
            .and_then(|idx| item.modes.get(idx))
            .map(|m| (m.width, m.height))
            .unwrap_or_else(|| {
                (
                    (logical.width as f64 * logical.scale).round() as u32,
                    (logical.height as f64 * logical.scale).round() as u32,
                )
            });

        outputs.push(OutputGeometry {
            focused: focused_name == Some(name.as_str()),
            name,
            logical_x: logical.x,
            logical_y: logical.y,
            logical_width: logical.width,
            logical_height: logical.height,
            physical_width: phys_w,
            physical_height: phys_h,
            scale: logical.scale,
        });
    }

    outputs.sort_by(|a, b| a.logical_x.cmp(&b.logical_x).then(a.name.cmp(&b.name)));
    if !outputs.is_empty() && !outputs.iter().any(|o| o.focused) {
        outputs[0].focused = true;
    }
    Ok(outputs)
}

fn query_niri_focused_output_name() -> Option<String> {
    let out = Command::new("niri")
        .args(["msg", "-j", "focused-output"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    val.get("name")?.as_str().map(ToString::to_string)
}

/// List Wayland outputs, preferring `niri msg -j outputs` when running under niri,
/// and falling back to Wayland `wl_output` / `xdg_output` globals.
pub fn list_outputs() -> Result<Vec<OutputGeometry>> {
    if let Ok(out) = Command::new("niri").args(["msg", "-j", "outputs"]).output()
        && out.status.success()
    {
        let stdout = String::from_utf8_lossy(&out.stdout);
        let focused = query_niri_focused_output_name();
        if let Ok(parsed) = parse_niri_outputs_json(&stdout, focused.as_deref())
            && !parsed.is_empty()
        {
            return Ok(parsed);
        }
    }

    crate::screencopy::query_wayland_outputs()
}

/// Return the currently focused output (or the first available output).
pub fn focused_output() -> Result<OutputGeometry> {
    let outputs = list_outputs()?;
    outputs
        .into_iter()
        .find(|o| o.focused)
        .context("no active Wayland output found")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_niri_outputs_with_fractional_scale() {
        let sample = r#"{
            "eDP-2": {
                "name": "eDP-2",
                "make": "BOE",
                "model": "NS160QDM-NY2",
                "modes": [
                    {"width": 2560, "height": 1600, "refresh_rate": 60002, "is_preferred": true},
                    {"width": 2560, "height": 1600, "refresh_rate": 180000, "is_preferred": false}
                ],
                "current_mode": 1,
                "logical": {
                    "x": 0,
                    "y": 0,
                    "width": 1600,
                    "height": 1000,
                    "scale": 1.6,
                    "transform": "Normal"
                }
            }
        }"#;

        let parsed = parse_niri_outputs_json(sample, Some("eDP-2")).unwrap();
        assert_eq!(parsed.len(), 1);
        let edp = &parsed[0];
        assert_eq!(edp.name, "eDP-2");
        assert_eq!(edp.logical_width, 1600);
        assert_eq!(edp.logical_height, 1000);
        assert_eq!(edp.physical_width, 2560);
        assert_eq!(edp.physical_height, 1600);
        assert!((edp.scale - 1.6).abs() < 1e-9);
        assert!(edp.focused);
    }
}
