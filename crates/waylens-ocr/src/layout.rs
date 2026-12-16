use std::time::Instant;
use waylens_core::{OcrBox, OcrParagraph, OcrResult, PhysicalRect, TextDirection};

/// Classify boxes into dominant direction and merge lines/columns into readable paragraphs.
pub fn merge_boxes(mut boxes: Vec<OcrBox>, vertical_ratio_thresh: f32) -> OcrResult {
    let start = Instant::now();
    boxes.retain(|b| !b.text.trim().is_empty());

    if boxes.is_empty() {
        return OcrResult {
            direction: TextDirection::Horizontal,
            paragraphs: Vec::new(),
            raw_boxes: Vec::new(),
            elapsed_ms: 0,
        };
    }

    let mut vert_score = 0.0f64;
    let mut horiz_score = 0.0f64;
    for b in &mut boxes {
        let w = b.bbox.width.max(1) as f32;
        let h = b.bbox.height.max(1) as f32;
        let area = (w * h) as f64;
        if h > w * vertical_ratio_thresh {
            b.direction = TextDirection::Vertical;
            vert_score += area;
        } else {
            b.direction = TextDirection::Horizontal;
            horiz_score += area;
        }
    }

    let dominant = if vert_score > horiz_score {
        TextDirection::Vertical
    } else {
        TextDirection::Horizontal
    };

    let paragraphs = match dominant {
        TextDirection::Horizontal => merge_horizontal(&boxes),
        TextDirection::Vertical => merge_vertical(&boxes),
    };

    OcrResult {
        direction: dominant,
        paragraphs,
        raw_boxes: boxes,
        elapsed_ms: start.elapsed().as_millis() as u64,
    }
}

fn merge_horizontal(boxes: &[OcrBox]) -> Vec<OcrParagraph> {
    let mut sorted = boxes.to_vec();
    sorted.sort_by(|a, b| a.bbox.y.cmp(&b.bbox.y).then(a.bbox.x.cmp(&b.bbox.x)));

    // 1. Cluster into horizontal lines by Y overlap.
    let mut lines: Vec<Vec<OcrBox>> = Vec::new();
    for b in sorted {
        let mut placed = false;
        for line in &mut lines {
            let ref_box = line.last().unwrap();
            if y_overlap_ratio(ref_box.bbox, b.bbox) >= 0.45 {
                line.push(b.clone());
                placed = true;
                break;
            }
        }
        if !placed {
            lines.push(vec![b]);
        }
    }

    // 2. Sort each line left-to-right and compute line bbox + text.
    let mut line_items: Vec<(PhysicalRect, String, Vec<OcrBox>)> = lines
        .into_iter()
        .map(|mut line| {
            line.sort_by_key(|b| b.bbox.x);
            let bbox = union_rects(line.iter().map(|b| b.bbox));
            let text = join_inline(&line);
            (bbox, text, line)
        })
        .collect();

    line_items.sort_by_key(|(r, _, _)| r.y);

    // 3. Merge adjacent lines into paragraphs.
    let mut paragraphs: Vec<OcrParagraph> = Vec::new();
    for (bbox, text, line_boxes) in line_items {
        let mut merged = false;
        if let Some(prev) = paragraphs.last_mut() {
            let v_gap = bbox.y as i64 - (prev.bbox.y + prev.bbox.height) as i64;
            let avg_h = ((prev.bbox.height.min(bbox.height)).max(1)) as i64;
            let x_close = x_overlap_ratio(prev.bbox, bbox) > 0.1
                || (bbox.x as i64 - prev.bbox.x as i64).abs() <= avg_h * 2;
            if v_gap >= -avg_h / 2 && v_gap <= (avg_h as f64 * 0.9) as i64 && x_close {
                let sep = if needs_space(prev.text.chars().last(), text.chars().next()) {
                    " "
                } else {
                    ""
                };
                prev.text.push_str(sep);
                prev.text.push_str(&text);
                prev.bbox = union_rects([prev.bbox, bbox].into_iter());
                prev.boxes.extend(line_boxes.clone());
                merged = true;
            }
        }
        if !merged {
            paragraphs.push(OcrParagraph {
                bbox,
                text,
                direction: TextDirection::Horizontal,
                boxes: line_boxes,
            });
        }
    }

    paragraphs
}

fn merge_vertical(boxes: &[OcrBox]) -> Vec<OcrParagraph> {
    let mut sorted = boxes.to_vec();
    // Right-to-left primary order for vertical text columns.
    sorted.sort_by(|a, b| {
        (b.bbox.x + b.bbox.width)
            .cmp(&(a.bbox.x + a.bbox.width))
            .then(a.bbox.y.cmp(&b.bbox.y))
    });

    // 1. Cluster into vertical columns by X overlap.
    let mut cols: Vec<Vec<OcrBox>> = Vec::new();
    for b in sorted {
        let mut placed = false;
        for col in &mut cols {
            let ref_box = col.last().unwrap();
            if x_overlap_ratio(ref_box.bbox, b.bbox) >= 0.40 {
                col.push(b.clone());
                placed = true;
                break;
            }
        }
        if !placed {
            cols.push(vec![b]);
        }
    }

    // 2. Sort each column top-to-bottom, and sort columns right-to-left.
    let mut col_items: Vec<(PhysicalRect, String, Vec<OcrBox>)> = cols
        .into_iter()
        .map(|mut col| {
            col.sort_by_key(|b| b.bbox.y);
            let bbox = union_rects(col.iter().map(|b| b.bbox));
            let text: String = col.iter().map(|b| b.text.trim()).collect();
            (bbox, text, col)
        })
        .collect();

    col_items.sort_by_key(|(a, _, _)| std::cmp::Reverse(a.x + a.width / 2));

    // 3. Merge adjacent right-to-left columns belonging to the same speech bubble/block.
    let mut paragraphs: Vec<OcrParagraph> = Vec::new();
    for (bbox, text, col_boxes) in col_items {
        let mut merged = false;
        if let Some(prev) = paragraphs.last_mut() {
            // prev is to the right of current column
            let h_gap = prev.bbox.x as i64 - (bbox.x + bbox.width) as i64;
            let avg_w = ((prev.bbox.width.min(bbox.width)).max(1)) as i64;
            let y_aligned = y_overlap_ratio(prev.bbox, bbox) >= 0.25;
            if h_gap >= -avg_w / 2 && h_gap <= (avg_w as f64 * 1.15) as i64 && y_aligned {
                prev.text.push_str(&text);
                prev.bbox = union_rects([prev.bbox, bbox].into_iter());
                prev.boxes.extend(col_boxes.clone());
                merged = true;
            }
        }
        if !merged {
            paragraphs.push(OcrParagraph {
                bbox,
                text,
                direction: TextDirection::Vertical,
                boxes: col_boxes,
            });
        }
    }

    paragraphs
}

fn join_inline(line: &[OcrBox]) -> String {
    let mut out = String::new();
    for b in line {
        let t = b.text.trim();
        if t.is_empty() {
            continue;
        }
        if !out.is_empty() && needs_space(out.chars().last(), t.chars().next()) {
            out.push(' ');
        }
        out.push_str(t);
    }
    out
}

fn needs_space(prev: Option<char>, next: Option<char>) -> bool {
    match (prev, next) {
        (Some(a), Some(b)) => a.is_ascii_alphanumeric() && b.is_ascii_alphanumeric()
            || (a.is_ascii_punctuation() && a != '-' && b.is_ascii_alphanumeric()),
        _ => false,
    }
}

fn y_overlap_ratio(a: PhysicalRect, b: PhysicalRect) -> f32 {
    let top = a.y.max(b.y);
    let bottom = (a.y + a.height).min(b.y + b.height);
    if bottom <= top {
        return 0.0;
    }
    let min_h = a.height.min(b.height).max(1) as f32;
    (bottom - top) as f32 / min_h
}

fn x_overlap_ratio(a: PhysicalRect, b: PhysicalRect) -> f32 {
    let left = a.x.max(b.x);
    let right = (a.x + a.width).min(b.x + b.width);
    if right <= left {
        return 0.0;
    }
    let min_w = a.width.min(b.width).max(1) as f32;
    (right - left) as f32 / min_w
}

fn union_rects(iter: impl Iterator<Item = PhysicalRect>) -> PhysicalRect {
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    for r in iter {
        min_x = min_x.min(r.x);
        min_y = min_y.min(r.y);
        max_x = max_x.max(r.x + r.width);
        max_y = max_y.max(r.y + r.height);
    }
    if min_x == u32::MAX {
        return PhysicalRect {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        };
    }
    PhysicalRect {
        x: min_x,
        y: min_y,
        width: max_x.saturating_sub(min_x),
        height: max_y.saturating_sub(min_y),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(x: u32, y: u32, w: u32, h: u32, text: &str) -> OcrBox {
        OcrBox {
            bbox: PhysicalRect {
                x,
                y,
                width: w,
                height: h,
            },
            text: text.into(),
            confidence: 0.99,
            direction: TextDirection::Horizontal,
        }
    }

    #[test]
    fn merges_horizontal_lines_into_paragraphs() {
        let boxes = vec![
            mk(20, 20, 120, 24, "Hello"),
            mk(150, 22, 100, 24, "world!"),
            mk(20, 50, 220, 24, "Next line here."),
            mk(20, 180, 200, 24, "Separate paragraph."),
        ];
        let res = merge_boxes(boxes, 1.35);
        assert_eq!(res.direction, TextDirection::Horizontal);
        assert_eq!(res.paragraphs.len(), 2);
        assert_eq!(res.paragraphs[0].text, "Hello world! Next line here.");
        assert_eq!(res.paragraphs[1].text, "Separate paragraph.");
    }

    #[test]
    fn merges_vertical_columns_right_to_left() {
        // Rightmost column (x=220): "これは", Left column (x=185): "テスト"
        // Separate bubble far to the left (x=40): "別枠"
        let boxes = vec![
            mk(185, 30, 26, 120, "テスト"),
            mk(220, 25, 26, 120, "これは"),
            mk(40, 30, 26, 90, "別枠"),
        ];
        let res = merge_boxes(boxes, 1.35);
        assert_eq!(res.direction, TextDirection::Vertical);
        assert_eq!(res.paragraphs.len(), 2);
        assert_eq!(res.paragraphs[0].text, "これはテスト");
        assert_eq!(res.paragraphs[1].text, "別枠");
    }
}
