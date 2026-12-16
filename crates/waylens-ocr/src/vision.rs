use anyhow::Result;
use image::codecs::png::PngEncoder;
use image::imageops::{FilterType, resize};
use image::{ImageEncoder, Rgba, RgbaImage};
use imageproc::drawing::{draw_filled_rect_mut, draw_hollow_rect_mut};
use imageproc::rect::Rect;
use std::io::Cursor;
use waylens_core::PhysicalRect;

const FP_W: usize = 64;
const FP_H: usize = 32;

/// Compact 2 KB luma fingerprint used to detect screen changes without retaining full frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameFingerprint([u8; FP_W * FP_H]);

impl FrameFingerprint {
    /// Sample a 64x32 nearest-neighbor luma grid directly from an RGBA image with zero allocation.
    pub fn from_rgba(img: &RgbaImage) -> Self {
        let mut buf = [0u8; FP_W * FP_H];
        let w = img.width();
        let h = img.height();
        if w == 0 || h == 0 {
            return Self(buf);
        }
        let raw = img.as_raw();
        let row_bytes = (w as usize) * 4;
        for gy in 0..FP_H {
            let sy = (gy * h as usize) / FP_H;
            let row = &raw[sy * row_bytes..];
            for gx in 0..FP_W {
                let sx = (gx * w as usize) / FP_W;
                let off = sx * 4;
                let r = row[off] as u32;
                let g = row[off + 1] as u32;
                let b = row[off + 2] as u32;
                // BT.709 integer luma approximation
                buf[gy * FP_W + gx] = ((r * 54 + g * 183 + b * 19) >> 8) as u8;
            }
        }
        Self(buf)
    }

    /// Normalized mean absolute difference in [0.0, 1.0].
    pub fn diff(&self, other: &Self) -> f32 {
        let mut diff_sum: u64 = 0;
        for (a, b) in self.0.iter().zip(other.0.iter()) {
            diff_sum += a.abs_diff(*b) as u64;
        }
        (diff_sum as f32 / ((FP_W * FP_H) as f32 * 255.0)).clamp(0.0, 1.0)
    }
}

/// Sampled background and contrasting foreground RGB colors for an overlay patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockColors {
    pub bg_rgb: [u8; 3],
    pub fg_rgb: [u8; 3],
}

/// Sample a 2–4px outer perimeter ring around `bbox` to estimate the background color
/// via channel-wise median and pick a high-contrast foreground color.
pub fn sample_block_colors(img: &RgbaImage, bbox: PhysicalRect) -> BlockColors {
    let w = img.width();
    let h = img.height();
    if w == 0 || h == 0 {
        return BlockColors {
            bg_rgb: [15, 23, 42],
            fg_rgb: [248, 250, 252],
        };
    }

    let mut rs = Vec::new();
    let mut gs = Vec::new();
    let mut bs = Vec::new();

    let x0 = bbox.x.saturating_sub(4);
    let y0 = bbox.y.saturating_sub(4);
    let x1 = (bbox.x + bbox.width + 4).min(w);
    let y1 = (bbox.y + bbox.height + 4).min(h);
    let inner_x0 = bbox.x.saturating_sub(1);
    let inner_y0 = bbox.y.saturating_sub(1);
    let inner_x1 = (bbox.x + bbox.width + 1).min(w);
    let inner_y1 = (bbox.y + bbox.height + 1).min(h);

    for y in y0..y1 {
        for x in x0..x1 {
            let inside_inner = x >= inner_x0 && x < inner_x1 && y >= inner_y0 && y < inner_y1;
            if !inside_inner {
                let p = img.get_pixel(x, y).0;
                rs.push(p[0]);
                gs.push(p[1]);
                bs.push(p[2]);
            }
        }
    }

    if rs.is_empty() {
        for y in bbox.y.min(h - 1)..(bbox.y + bbox.height).min(h) {
            for x in bbox.x.min(w - 1)..(bbox.x + bbox.width).min(w) {
                let p = img.get_pixel(x, y).0;
                rs.push(p[0]);
                gs.push(p[1]);
                bs.push(p[2]);
            }
        }
    }

    let bg = if rs.is_empty() {
        [15, 23, 42]
    } else {
        rs.sort_unstable();
        gs.sort_unstable();
        bs.sort_unstable();
        let mid = rs.len() / 2;
        [rs[mid], gs[mid], bs[mid]]
    };

    let lum = 0.2126 * bg[0] as f32 + 0.7152 * bg[1] as f32 + 0.0722 * bg[2] as f32;
    let fg = if lum > 140.0 {
        [15, 23, 42]
    } else {
        [248, 250, 252]
    };

    BlockColors {
        bg_rgb: bg,
        fg_rgb: fg,
    }
}

/// Downsample both images to 64x32 grayscale and return normalized mean absolute difference in [0.0, 1.0].
pub fn compute_frame_diff(a: &RgbaImage, b: &RgbaImage) -> f32 {
    if a.width() != b.width() || a.height() != b.height() {
        return 1.0;
    }
    if a.width() == 0 || a.height() == 0 {
        return 0.0;
    }
    FrameFingerprint::from_rgba(a).diff(&FrameFingerprint::from_rgba(b))
}

/// Normalized Levenshtein similarity in [0.0, 1.0] after collapsing whitespace and casefolding.
pub fn text_similarity(a: &str, b: &str) -> f32 {
    let na = normalize_text(a);
    let nb = normalize_text(b);
    if na.is_empty() && nb.is_empty() {
        return 1.0;
    }
    if na.is_empty() || nb.is_empty() {
        return 0.0;
    }

    let va: Vec<char> = na.chars().collect();
    let vb: Vec<char> = nb.chars().collect();
    let max_len = va.len().max(vb.len());
    let dist = levenshtein(&va, &vb);
    (1.0 - (dist as f32 / max_len as f32)).clamp(0.0, 1.0)
}

fn normalize_text(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn levenshtein(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0usize; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

/// Resize an RGBA image if either dimension exceeds `max_side`, and encode as PNG bytes.
pub fn encode_png_capped(img: &RgbaImage, max_side: u32) -> Result<Vec<u8>> {
    let w = img.width().max(1);
    let h = img.height().max(1);
    let mut out = Cursor::new(Vec::new());
    let encoder = PngEncoder::new(&mut out);

    if w.max(h) > max_side {
        let ratio = max_side as f32 / w.max(h) as f32;
        let nw = (w as f32 * ratio).round().max(1.0) as u32;
        let nh = (h as f32 * ratio).round().max(1.0) as u32;
        let scaled = resize(img, nw, nh, FilterType::Triangle);
        encoder.write_image(
            scaled.as_raw(),
            scaled.width(),
            scaled.height(),
            image::ExtendedColorType::Rgba8,
        )?;
    } else {
        encoder.write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgba8,
        )?;
    }
    Ok(out.into_inner())
}

/// Draw numbered Set-of-Mark bounding boxes (`1`, `2`, ...) onto a cloned image and encode as PNG.
pub fn render_set_of_mark(
    img: &RgbaImage,
    boxes: &[PhysicalRect],
    max_side: u32,
) -> Result<Vec<u8>> {
    let mut canvas = img.clone();
    let w = canvas.width();
    let h = canvas.height();
    let outline_color = Rgba([239, 68, 68, 255]);
    let badge_bg = Rgba([220, 38, 38, 255]);
    let badge_fg = Rgba([255, 255, 255, 255]);

    for (idx, b) in boxes.iter().enumerate() {
        let bw = b.width.max(2).min(w.saturating_sub(b.x).max(1));
        let bh = b.height.max(2).min(h.saturating_sub(b.y).max(1));
        if b.x >= w || b.y >= h {
            continue;
        }
        let rect = Rect::at(b.x as i32, b.y as i32).of_size(bw, bh);
        draw_hollow_rect_mut(&mut canvas, rect, outline_color);
        if bw > 4 && bh > 4 {
            let inner = Rect::at(b.x as i32 + 1, b.y as i32 + 1).of_size(bw - 2, bh - 2);
            draw_hollow_rect_mut(&mut canvas, inner, outline_color);
        }

        let label = (idx + 1).to_string();
        let scale = 2i32;
        let char_w = 5 * scale + 2;
        let tag_w = (label.len() as i32 * char_w + 6).max(14) as u32;
        let tag_h = (7 * scale + 6) as u32;
        let tag_x = b.x.min(w.saturating_sub(tag_w));
        let tag_y = b.y.saturating_sub(tag_h).min(h.saturating_sub(tag_h));
        let badge_rect = Rect::at(tag_x as i32, tag_y as i32).of_size(tag_w, tag_h);
        draw_filled_rect_mut(&mut canvas, badge_rect, badge_bg);

        for (ci, ch) in label.chars().enumerate() {
            draw_bitmap_digit(
                &mut canvas,
                tag_x as i32 + 4 + (ci as i32) * char_w,
                tag_y as i32 + 3,
                ch,
                scale,
                badge_fg,
            );
        }
    }

    encode_png_capped(&canvas, max_side)
}

fn draw_bitmap_digit(
    img: &mut RgbaImage,
    x0: i32,
    y0: i32,
    ch: char,
    scale: i32,
    color: Rgba<u8>,
) {
    let rows: [u8; 7] = match ch {
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        _ => [0; 7],
    };

    let iw = img.width() as i32;
    let ih = img.height() as i32;
    for (ry, bits) in rows.iter().enumerate() {
        for cx in 0..5 {
            if (bits >> (4 - cx)) & 1 == 1 {
                for sy in 0..scale {
                    for sx in 0..scale {
                        let px = x0 + cx * scale + sx;
                        let py = y0 + (ry as i32) * scale + sy;
                        if px >= 0 && px < iw && py >= 0 && py < ih {
                            img.put_pixel(px as u32, py as u32, color);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_dark_and_light_backgrounds() {
        let dark = RgbaImage::from_pixel(100, 100, Rgba([18, 24, 36, 255]));
        let c1 = sample_block_colors(
            &dark,
            PhysicalRect {
                x: 20,
                y: 20,
                width: 40,
                height: 20,
            },
        );
        assert_eq!(c1.bg_rgb, [18, 24, 36]);
        assert_eq!(c1.fg_rgb, [248, 250, 252]);

        let light = RgbaImage::from_pixel(100, 100, Rgba([245, 245, 245, 255]));
        let c2 = sample_block_colors(
            &light,
            PhysicalRect {
                x: 20,
                y: 20,
                width: 40,
                height: 20,
            },
        );
        assert_eq!(c2.bg_rgb, [245, 245, 245]);
        assert_eq!(c2.fg_rgb, [15, 23, 42]);
    }

    #[test]
    fn computes_frame_diff_and_text_similarity() {
        let img1 = RgbaImage::from_pixel(128, 64, Rgba([10, 10, 10, 255]));
        let mut img2 = img1.clone();
        assert_eq!(compute_frame_diff(&img1, &img2), 0.0);

        for y in 0..64 {
            for x in 0..64 {
                img2.put_pixel(x, y, Rgba([250, 250, 250, 255]));
            }
        }
        let fp1 = FrameFingerprint::from_rgba(&img1);
        let fp2 = FrameFingerprint::from_rgba(&img2);
        assert!(fp1.diff(&fp2) > 0.4);
        assert!(compute_frame_diff(&img1, &img2) > 0.4);

        assert_eq!(text_similarity("Hello  world", "hello world"), 1.0);
        assert!(text_similarity("Hello world!", "Hello world") > 0.90);
        assert!(text_similarity("Hello", "Goodbye") < 0.5);
    }

    #[test]
    fn renders_valid_set_of_mark_png() {
        let img = RgbaImage::from_pixel(200, 120, Rgba([255, 255, 255, 255]));
        let png = render_set_of_mark(
            &img,
            &[
                PhysicalRect {
                    x: 20,
                    y: 30,
                    width: 80,
                    height: 28,
                },
                PhysicalRect {
                    x: 110,
                    y: 40,
                    width: 60,
                    height: 30,
                },
            ],
            1536,
        )
        .unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    }
}
