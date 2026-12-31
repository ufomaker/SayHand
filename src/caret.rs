//! Zero-AX visual caret detector, recipient header fingerprint guard, and one-shot text input license.
//! Adapted from AirCue's VisualCaretDetector to protect custom-drawn editors (e.g. WeChat) where
//! Accessibility trees cannot confirm input focus before typing or sending.
use crate::frame::Frame;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const LUMA_DIFF_THRESHOLD: i16 = 32;
const MAX_BULK_CHANGE_PCT: usize = 18;
const MIN_CHANGED_PIXELS: usize = 6;
const DEFAULT_LICENSE_TTL: Duration = Duration::from_secs(4);
const HEADER_COLS: usize = 16;
const HEADER_ROWS: usize = 4;
pub const HEADER_MAX_MEAN_DIFF: f32 = 28.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaretCheck {
    Detected { x: u32, y: u32, width: u32, height: u32 },
    NotDetected(&'static str),
}

#[inline]
fn bgra_luma(frame: &Frame, x: usize, y: usize) -> i16 {
    let idx = (y * frame.w as usize + x) * 4;
    let b = frame.bgra[idx] as i32;
    let g = frame.bgra[idx + 1] as i32;
    let r = frame.bgra[idx + 2] as i32;
    ((r * 77 + g * 150 + b * 29) >> 8) as i16
}

/// Detect whether a narrow vertical text caret appeared or blinked near `click_px` between `before` and `after`.
pub fn detect_visual_caret(before: &Frame, after: &Frame, click_px: (i32, i32), scale: f32) -> CaretCheck {
    if before.w == 0 || before.h == 0 || (before.w, before.h) != (after.w, after.h) {
        return CaretCheck::NotDetected("dimension_mismatch");
    }
    let expected = (before.w as usize).saturating_mul(before.h as usize).saturating_mul(4);
    if before.bgra.len() < expected || after.bgra.len() < expected {
        return CaretCheck::NotDetected("invalid_buffer");
    }

    let scale = scale.max(0.5);
    let rx = (72.0 * scale).round() as i32;
    let ry = (28.0 * scale).round() as i32;
    let x0 = (click_px.0 - rx).clamp(0, before.w as i32 - 1) as usize;
    let x1 = (click_px.0 + rx).clamp(0, before.w as i32) as usize;
    let y0 = (click_px.1 - ry).clamp(0, before.h as i32 - 1) as usize;
    let y1 = (click_px.1 + ry).clamp(0, before.h as i32) as usize;
    if x1 <= x0 || y1 <= y0 {
        return CaretCheck::NotDetected("empty_roi");
    }

    let rw = x1 - x0;
    let rh = y1 - y0;
    let area = rw * rh;
    let mut mask = vec![false; area];
    let mut changed = 0usize;
    for dy in 0..rh {
        let y = y0 + dy;
        for dx in 0..rw {
            let x = x0 + dx;
            if (bgra_luma(after, x, y) - bgra_luma(before, x, y)).abs() >= LUMA_DIFF_THRESHOLD {
                mask[dy * rw + dx] = true;
                changed += 1;
            }
        }
    }

    if changed < MIN_CHANGED_PIXELS {
        return CaretCheck::NotDetected("no_local_change");
    }
    if changed * 100 > area * MAX_BULK_CHANGE_PCT {
        return CaretCheck::NotDetected("bulk_change_not_caret");
    }

    let max_w = (4.0 * scale).ceil().max(4.0) as u32;
    let min_h = (9.0 * scale).floor().max(8.0) as u32;
    let max_h = (34.0 * scale).ceil().max(36.0) as u32;
    let mut visited = vec![false; area];
    let mut queue = VecDeque::new();

    for sy in 0..rh {
        for sx in 0..rw {
            let start = sy * rw + sx;
            if !mask[start] || visited[start] {
                continue;
            }
            visited[start] = true;
            queue.push_back((sx, sy));
            let (mut min_x, mut max_x) = (sx, sx);
            let (mut min_y, mut max_y) = (sy, sy);
            let mut pixels = 0usize;
            while let Some((cx, cy)) = queue.pop_front() {
                pixels += 1;
                min_x = min_x.min(cx);
                max_x = max_x.max(cx);
                min_y = min_y.min(cy);
                max_y = max_y.max(cy);
                let nx0 = cx.saturating_sub(1);
                let nx1 = (cx + 1).min(rw - 1);
                let ny0 = cy.saturating_sub(1);
                let ny1 = (cy + 1).min(rh - 1);
                for ny in ny0..=ny1 {
                    for nx in nx0..=nx1 {
                        let ni = ny * rw + nx;
                        if mask[ni] && !visited[ni] {
                            visited[ni] = true;
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }
            let w = (max_x - min_x + 1) as u32;
            let h = (max_y - min_y + 1) as u32;
            let flush_edge = rw > 32 && (min_x <= 2 || max_x + 2 >= rw - 1);
            let dense = pixels * 100 >= (w * h) as usize * 60;
            if !flush_edge && w >= 1 && w <= max_w && h >= min_h && h <= max_h && h >= w * 3 && dense {
                return CaretCheck::Detected {
                    x: (x0 + min_x) as u32,
                    y: (y0 + min_y) as u32,
                    width: w,
                    height: h,
                };
            }
        }
    }

    CaretCheck::NotDetected("non_caret_shape")
}

/// Compact 16×4 luma grid over the top 8% of the screen to detect accidental chat/recipient swaps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeaderFingerprint {
    pub grid: [u8; HEADER_COLS * HEADER_ROWS],
}

impl HeaderFingerprint {
    pub fn from_frame(frame: &Frame) -> Option<Self> {
        let w = frame.w as usize;
        let h = frame.h as usize;
        if w < HEADER_COLS || h < HEADER_ROWS {
            return None;
        }
        let expected = w.checked_mul(h)?.checked_mul(4)?;
        if frame.bgra.len() < expected {
            return None;
        }
        let strip_h = (h * 8 / 100).max(HEADER_ROWS);
        let mut grid = [0u8; HEADER_COLS * HEADER_ROWS];
        for r in 0..HEADER_ROWS {
            let y0 = r * strip_h / HEADER_ROWS;
            let y1 = ((r + 1) * strip_h / HEADER_ROWS).max(y0 + 1).min(h);
            for c in 0..HEADER_COLS {
                let x0 = c * w / HEADER_COLS;
                let x1 = ((c + 1) * w / HEADER_COLS).max(x0 + 1).min(w);
                let mut sum = 0u64;
                let mut cnt = 0u64;
                for y in y0..y1 {
                    for x in x0..x1 {
                        sum += bgra_luma(frame, x, y) as u64;
                        cnt += 1;
                    }
                }
                grid[r * HEADER_COLS + c] = if cnt > 0 { (sum / cnt) as u8 } else { 0 };
            }
        }
        Some(Self { grid })
    }

    pub fn mean_diff(&self, other: &Self) -> f32 {
        let sum: u32 = self
            .grid
            .iter()
            .zip(other.grid.iter())
            .map(|(&a, &b)| (a as i32 - b as i32).unsigned_abs())
            .sum();
        sum as f32 / self.grid.len() as f32
    }

    pub fn matches(&self, other: &Self, max_mean_diff: f32) -> bool {
        self.mean_diff(other) <= max_mean_diff
    }
}

/// One-shot license issued after a visual caret is confirmed near the click point.
#[derive(Clone, Debug)]
pub struct TextInputLicense {
    pub granted_at: Instant,
    pub ttl: Duration,
    pub click_px: (i32, i32),
    pub header: Option<HeaderFingerprint>,
    pub used: bool,
}

impl TextInputLicense {
    pub fn issue(frame: &Frame, click_px: (i32, i32), now: Instant) -> Self {
        Self {
            granted_at: now,
            ttl: DEFAULT_LICENSE_TTL,
            click_px,
            header: HeaderFingerprint::from_frame(frame),
            used: false,
        }
    }

    pub fn consume(&mut self, current: &Frame, now: Instant) -> Result<(), &'static str> {
        if self.used {
            return Err("already_consumed");
        }
        if now.saturating_duration_since(self.granted_at) > self.ttl {
            self.used = true;
            return Err("license_expired");
        }
        self.used = true;
        if let (Some(orig), Some(cur)) = (&self.header, HeaderFingerprint::from_frame(current))
            && !orig.matches(&cur, HEADER_MAX_MEAN_DIFF)
        {
            return Err("recipient_header_changed");
        }
        Ok(())
    }
}

/// Split trailing submit newline from draft text so draft typing and sending remain explicit.
pub fn split_draft_and_send(text: &str) -> (&str, bool) {
    let trimmed = text.trim_end_matches(['\r', '\n']);
    (trimmed, trimmed.len() != text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_frame(w: u32, h: u32, v: u8) -> Frame {
        Frame {
            x: 0,
            y: 0,
            w,
            h,
            display: 0,
            bgra: vec![v; (w * h * 4) as usize].into(),
            at: Instant::now(),
        }
    }

    fn paint_rect(f: &mut Frame, x0: u32, y0: u32, rw: u32, rh: u32, v: u8) {
        let buf = &mut f.bgra;
        for y in y0..(y0 + rh).min(f.h) {
            for x in x0..(x0 + rw).min(f.w) {
                let i = ((y * f.w + x) * 4) as usize;
                buf[i] = v;
                buf[i + 1] = v;
                buf[i + 2] = v;
                buf[i + 3] = 255;
            }
        }
    }

    #[test]
    fn detects_vertical_blinking_caret_near_click() {
        let before = solid_frame(320, 160, 240);
        let mut after = solid_frame(320, 160, 240);
        paint_rect(&mut after, 160, 72, 2, 18, 20);
        assert_eq!(
            detect_visual_caret(&before, &after, (158, 80), 1.0),
            CaretCheck::Detected { x: 160, y: 72, width: 2, height: 18 }
        );
    }

    #[test]
    fn rejects_bulk_flash_square_icon_and_edge_scrollbar() {
        let before = solid_frame(320, 160, 240);

        let mut bulk = solid_frame(320, 160, 240);
        paint_rect(&mut bulk, 100, 50, 120, 60, 40);
        assert_eq!(detect_visual_caret(&before, &bulk, (160, 80), 1.0), CaretCheck::NotDetected("bulk_change_not_caret"));

        let mut icon = solid_frame(320, 160, 240);
        paint_rect(&mut icon, 152, 72, 16, 16, 20);
        assert_eq!(detect_visual_caret(&before, &icon, (160, 80), 1.0), CaretCheck::NotDetected("non_caret_shape"));

        // Edge scrollbar flush against right edge of ROI (160 + 72 = 232)
        let mut edge = solid_frame(320, 160, 240);
        paint_rect(&mut edge, 230, 72, 2, 20, 20);
        assert_eq!(detect_visual_caret(&before, &edge, (160, 80), 1.0), CaretCheck::NotDetected("non_caret_shape"));
    }

    #[test]
    fn text_input_license_is_one_shot_and_guards_header_swap() {
        let f1 = solid_frame(320, 200, 230);
        let t0 = Instant::now();
        let mut lic = TextInputLicense::issue(&f1, (160, 150), t0);
        assert_eq!(lic.consume(&f1, t0 + Duration::from_millis(200)), Ok(()));
        assert_eq!(lic.consume(&f1, t0 + Duration::from_millis(250)), Err("already_consumed"));

        let mut exp = TextInputLicense::issue(&f1, (160, 150), t0);
        assert_eq!(exp.consume(&f1, t0 + Duration::from_secs(5)), Err("license_expired"));

        let mut swapped = solid_frame(320, 200, 230);
        paint_rect(&mut swapped, 0, 0, 320, 20, 40);
        let mut hdr = TextInputLicense::issue(&f1, (160, 150), t0);
        assert_eq!(hdr.consume(&swapped, t0 + Duration::from_millis(100)), Err("recipient_header_changed"));
    }

    #[test]
    fn splits_draft_and_trailing_send_newline() {
        assert_eq!(split_draft_and_send("你好"), ("你好", false));
        assert_eq!(split_draft_and_send("你好\n"), ("你好", true));
        assert_eq!(split_draft_and_send("你好\r\n"), ("你好", true));
    }

    #[test]
    fn benchmark_phase1_to_3_metrics() {
        use crate::progress::{ProgressTier, classify_frame_change};
        use crate::conversation::{IMAGE_COMPACT_KEEP, IMAGE_COMPACT_TRIGGER, compact_inline_images};
        use std::sync::Arc;

        let w = 560u32;
        let h = 1274u32;
        let before = solid_frame(w, h, 230);
        let mut after = solid_frame(w, h, 230);
        paint_rect(&mut after, 260, 620, 2, 20, 20);

        let t_prog = Instant::now();
        let mut last_tier = ProgressTier::DispatchedOnly;
        for _ in 0..200 {
            last_tier = classify_frame_change(&before, &after, Some((260, 630)), false, true);
        }
        let prog_us = t_prog.elapsed().as_micros() as f64 / 200.0;
        assert_eq!(last_tier, ProgressTier::ControlOnly);

        let t_caret = Instant::now();
        let mut detected = false;
        for _ in 0..200 {
            detected = matches!(detect_visual_caret(&before, &after, (260, 630), 1.0), CaretCheck::Detected { .. });
        }
        let caret_us = t_caret.elapsed().as_micros() as f64 / 200.0;
        assert!(detected);

        // Simulated 20-turn DeepSeek session with 180 KB base64 image payloads per turn.
        let img = format!("data:image/jpeg;base64,{}", "A".repeat(180 * 1024));
        let mut said: Vec<Arc<str>> = vec![];
        let mut total_bytes_saved = 0usize;
        let mut compactions = 0usize;
        for i in 0..20 {
            said.push(
                serde_json::json!({
                    "role": "user",
                    "content": [
                        {"type": "input_text", "text": format!("step {i}")},
                        {"type": "input_image", "image_url": img, "detail": "original"}
                    ]
                })
                .to_string()
                .into(),
            );
            let st = compact_inline_images(&mut said, IMAGE_COMPACT_TRIGGER, IMAGE_COMPACT_KEEP);
            if st.compacted_images > 0 {
                compactions += 1;
                total_bytes_saved += st.bytes_saved;
            }
        }
        println!(
            "BENCH_METRICS progress_us={prog_us:.2} caret_us={caret_us:.2} kv_compactions={compactions} kv_bytes_saved={total_bytes_saved}"
        );
        assert_eq!(compactions, 4);
        assert!(total_bytes_saved > 2_500_000);
    }
}
