use serde::{Deserialize, Serialize};

/// A rectangle in Wayland logical coordinates (relative to compositor global space or an output).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LogicalRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// A rectangle in physical framebuffer pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhysicalRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Geometry and fractional scale metadata for a single Wayland output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputGeometry {
    pub name: String,
    pub logical_x: i32,
    pub logical_y: i32,
    pub logical_width: u32,
    pub logical_height: u32,
    pub physical_width: u32,
    pub physical_height: u32,
    pub scale: f64,
    pub focused: bool,
}

impl OutputGeometry {
    /// Convert an output-local logical rectangle into clamped physical pixel coordinates.
    pub fn local_logical_to_physical(&self, rect: LogicalRect) -> PhysicalRect {
        let scale = if self.scale > 0.0 { self.scale } else { 1.0 };
        let x1 = (rect.x * scale).round().max(0.0) as u32;
        let y1 = (rect.y * scale).round().max(0.0) as u32;
        let x2 = ((rect.x + rect.width) * scale).round().max(0.0) as u32;
        let y2 = ((rect.y + rect.height) * scale).round().max(0.0) as u32;

        let cx1 = x1.min(self.physical_width);
        let cy1 = y1.min(self.physical_height);
        let cx2 = x2.min(self.physical_width).max(cx1);
        let cy2 = y2.min(self.physical_height).max(cy1);

        PhysicalRect {
            x: cx1,
            y: cy1,
            width: cx2 - cx1,
            height: cy2 - cy1,
        }
    }

    /// Convert a physical pixel rectangle (relative to this output) back to output-local logical coordinates.
    pub fn physical_to_local_logical(&self, rect: PhysicalRect) -> LogicalRect {
        let scale = if self.scale > 0.0 { self.scale } else { 1.0 };
        LogicalRect {
            x: rect.x as f64 / scale,
            y: rect.y as f64 / scale,
            width: rect.width as f64 / scale,
            height: rect.height as f64 / scale,
        }
    }

    /// Convert a global compositor logical rectangle to an output-local logical rectangle.
    pub fn global_to_local(&self, global: LogicalRect) -> LogicalRect {
        LogicalRect {
            x: global.x - self.logical_x as f64,
            y: global.y - self.logical_y as f64,
            width: global.width,
            height: global.height,
        }
    }

    /// Convert an output-local logical rectangle to global compositor logical coordinates.
    pub fn local_to_global(&self, local: LogicalRect) -> LogicalRect {
        LogicalRect {
            x: local.x + self.logical_x as f64,
            y: local.y + self.logical_y as f64,
            width: local.width,
            height: local.height,
        }
    }

    /// Convert an output-local logical rectangle directly to physical pixels.
    pub fn logical_to_physical(&self, rect: LogicalRect) -> PhysicalRect {
        self.local_logical_to_physical(rect)
    }

    /// Convert a physical pixel rectangle directly to output-local logical coordinates.
    pub fn physical_to_logical(&self, rect: PhysicalRect) -> LogicalRect {
        self.physical_to_local_logical(rect)
    }
}

impl LogicalRect {
    /// Normalize a rectangle so width and height are non-negative.
    pub fn normalized(x1: f64, y1: f64, x2: f64, y2: f64) -> Self {
        let min_x = x1.min(x2);
        let min_y = y1.min(y2);
        Self {
            x: min_x,
            y: min_y,
            width: (x1 - x2).abs(),
            height: (y1 - y2).abs(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn niri_edp2() -> OutputGeometry {
        OutputGeometry {
            name: "eDP-2".into(),
            logical_x: 0,
            logical_y: 0,
            logical_width: 1600,
            logical_height: 1000,
            physical_width: 2560,
            physical_height: 1600,
            scale: 1.6,
            focused: true,
        }
    }

    #[test]
    fn full_screen_1_6x_roundtrip() {
        let out = niri_edp2();
        let logical = LogicalRect {
            x: 0.0,
            y: 0.0,
            width: 1600.0,
            height: 1000.0,
        };
        let phys = out.logical_to_physical(logical);
        assert_eq!(
            phys,
            PhysicalRect {
                x: 0,
                y: 0,
                width: 2560,
                height: 1600,
            }
        );
        let back = out.physical_to_logical(phys);
        assert!((back.width - 1600.0).abs() < 1e-6);
        assert!((back.height - 1000.0).abs() < 1e-6);
    }

    #[test]
    fn subrect_1_6x_and_clamping() {
        let out = niri_edp2();
        let logical = LogicalRect {
            x: 100.0,
            y: 250.0,
            width: 500.0,
            height: 100.0,
        };
        let phys = out.logical_to_physical(logical);
        assert_eq!(
            phys,
            PhysicalRect {
                x: 160,
                y: 400,
                width: 800,
                height: 160,
            }
        );

        let overflow = LogicalRect {
            x: 1500.0,
            y: 950.0,
            width: 300.0,
            height: 200.0,
        };
        let clamped = out.logical_to_physical(overflow);
        assert_eq!(
            clamped,
            PhysicalRect {
                x: 2400,
                y: 1520,
                width: 160,
                height: 80,
            }
        );
    }

    #[test]
    fn multi_monitor_offset_mapping() {
        let secondary = OutputGeometry {
            name: "DP-1".into(),
            logical_x: 1600,
            logical_y: 0,
            logical_width: 1920,
            logical_height: 1080,
            physical_width: 1920,
            physical_height: 1080,
            scale: 1.0,
            focused: false,
        };
        let global = LogicalRect {
            x: 1700.0,
            y: 120.0,
            width: 320.0,
            height: 80.0,
        };
        let local = secondary.global_to_local(global);
        assert_eq!(local.x, 100.0);
        assert_eq!(local.y, 120.0);
        let phys = secondary.logical_to_physical(local);
        assert_eq!(
            phys,
            PhysicalRect {
                x: 100,
                y: 120,
                width: 320,
                height: 80,
            }
        );
        let restored = secondary.local_to_global(secondary.physical_to_logical(phys));
        assert_eq!(restored, global);
    }
}
