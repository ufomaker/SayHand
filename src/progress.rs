//! Three-tier post-action progress classifier with a zero-allocation `20x10`
//! spatial popover mask (adapted from `YuyanYYt/AirCue`'s `PopoverSpatialMask`).
//!
//! Distinguishes:
//! - `DispatchedOnly`: neither global nor local change detected.
//! - `ControlOnly`: only a compact local control/popover near the click anchor changed
//!   (or only a tiny local sample change occurred without global change).
//! - `Substantive`: broad workspace progress, navigation, scrolling, or distant updates.

use crate::frame::Frame;

const COLS: usize = 20;
const ROWS: usize = 10;
const SAMPLES_X: usize = 16;
const SAMPLES_Y: usize = 20;
const CELL_SAMPLES: u16 = (SAMPLES_X * SAMPLES_Y) as u16; // 320
const LUMA_DIFF_THRESHOLD: i32 = 20;
/// >= 4% of 320 samples (12.8 -> 13).
const CELL_CHANGED_FLOOR: u16 = 13;

const POPOVER_GLOBAL_MIN: f64 = 0.0005;
const POPOVER_GLOBAL_MAX: f64 = 0.35;
const POPOVER_MAX_W_FRAC: f64 = 0.38;
const POPOVER_MAX_H_FRAC: f64 = 0.45;
const POPOVER_MIN_OUTSIDE_AREA: f64 = 0.80;
const POPOVER_MAX_OUTSIDE_RATE: f64 = 0.004;
const ANCHOR_MARGIN_NORM: f64 = 0.05;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProgressTier {
    #[default]
    DispatchedOnly,
    ControlOnly,
    Substantive,
}

impl ProgressTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DispatchedOnly => "dispatched_only",
            Self::ControlOnly => "control_only",
            Self::Substantive => "substantive",
        }
    }
}

#[inline]
fn luma_at(frame: &Frame, px: usize, py: usize) -> i32 {
    let idx = (py * frame.w as usize + px) * 4;
    let b = frame.bgra[idx] as i32;
    let g = frame.bgra[idx + 1] as i32;
    let r = frame.bgra[idx + 2] as i32;
    (r * 77 + g * 150 + b * 29) >> 8
}

/// Classifies the visual outcome of an action between `before` and `after`.
/// `anchor` is in desktop coordinates (matching `Frame::x`, `Frame::y`).
pub fn classify_frame_change(
    before: &Frame,
    after: &Frame,
    anchor: Option<(i32, i32)>,
    global_changed: bool,
    small_changed: bool,
) -> ProgressTier {
    if !global_changed && !small_changed {
        return ProgressTier::DispatchedOnly;
    }
    if small_changed && !global_changed {
        return ProgressTier::ControlOnly;
    }
    if before.w != after.w
        || before.h != after.h
        || before.display != after.display
        || before.w < COLS as u32
        || before.h < ROWS as u32
        || before.bgra.len() < (before.w as usize) * (before.h as usize) * 4
        || after.bgra.len() < (after.w as usize) * (after.h as usize) * 4
    {
        return ProgressTier::Substantive;
    }

    let w = before.w as usize;
    let h = before.h as usize;
    let mut cell_counts = [0u16; COLS * ROWS];
    let mut total_changed: u64 = 0;

    let mut min_col = COLS;
    let mut max_col = 0usize;
    let mut min_row = ROWS;
    let mut max_row = 0usize;
    let mut changed_cells = 0usize;

    for row in 0..ROWS {
        let y0 = row * h / ROWS;
        let y1 = ((row + 1) * h / ROWS).max(y0 + 1);
        for col in 0..COLS {
            let x0 = col * w / COLS;
            let x1 = ((col + 1) * w / COLS).max(x0 + 1);
            let mut changed = 0u16;
            for sy in 0..SAMPLES_Y {
                let py = y0 + (sy * (y1 - y0)) / SAMPLES_Y;
                for sx in 0..SAMPLES_X {
                    let px = x0 + (sx * (x1 - x0)) / SAMPLES_X;
                    if (luma_at(before, px, py) - luma_at(after, px, py)).abs() > LUMA_DIFF_THRESHOLD {
                        changed += 1;
                    }
                }
            }
            cell_counts[row * COLS + col] = changed;
            total_changed += changed as u64;
            if changed >= CELL_CHANGED_FLOOR {
                if changed_cells == 0 {
                    min_col = col;
                    max_col = col;
                    min_row = row;
                    max_row = row;
                } else {
                    min_col = min_col.min(col);
                    max_col = max_col.max(col);
                    min_row = min_row.min(row);
                    max_row = max_row.max(row);
                }
                changed_cells += 1;
            }
        }
    }

    if changed_cells == 0 {
        return ProgressTier::ControlOnly;
    }

    let total_samples = (COLS * ROWS) as f64 * CELL_SAMPLES as f64;
    let global_rate = total_changed as f64 / total_samples;
    if !(POPOVER_GLOBAL_MIN..POPOVER_GLOBAL_MAX).contains(&global_rate) {
        return ProgressTier::Substantive;
    }

    let bbox_w = max_col - min_col + 1;
    let bbox_h = max_row - min_row + 1;
    let width_frac = bbox_w as f64 / COLS as f64;
    let height_frac = bbox_h as f64 / ROWS as f64;
    if width_frac > POPOVER_MAX_W_FRAC || height_frac > POPOVER_MAX_H_FRAC {
        return ProgressTier::Substantive;
    }

    let total_cells = COLS * ROWS;
    let bbox_cells = bbox_w * bbox_h;
    let outside_area_frac = (total_cells - bbox_cells) as f64 / total_cells as f64;
    if outside_area_frac < POPOVER_MIN_OUTSIDE_AREA {
        return ProgressTier::Substantive;
    }

    let adjacent = match anchor {
        Some((ax, ay)) => {
            let nx = (ax - before.x) as f64 / before.w as f64;
            let ny = (ay - before.y) as f64 / before.h as f64;
            let bx0 = min_col as f64 / COLS as f64;
            let bx1 = (max_col + 1) as f64 / COLS as f64;
            let by0 = min_row as f64 / ROWS as f64;
            let by1 = (max_row + 1) as f64 / ROWS as f64;
            nx >= bx0 - ANCHOR_MARGIN_NORM
                && nx <= bx1 + ANCHOR_MARGIN_NORM
                && ny >= by0 - ANCHOR_MARGIN_NORM
                && ny <= by1 + ANCHOR_MARGIN_NORM
        }
        None => true,
    };
    if !adjacent {
        return ProgressTier::Substantive;
    }

    let mut outside_changed: u64 = 0;
    let mut outside_cells: u64 = 0;
    for row in 0..ROWS {
        for col in 0..COLS {
            if row >= min_row && row <= max_row && col >= min_col && col <= max_col {
                continue;
            }
            outside_cells += 1;
            outside_changed += cell_counts[row * COLS + col] as u64;
        }
    }
    if outside_cells == 0 {
        return ProgressTier::Substantive;
    }
    let outside_rate = outside_changed as f64 / (outside_cells * CELL_SAMPLES as u64) as f64;
    if outside_rate < POPOVER_MAX_OUTSIDE_RATE {
        ProgressTier::ControlOnly
    } else {
        ProgressTier::Substantive
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn solid_frame(w: u32, h: u32, v: u8) -> Frame {
        Frame {
            w,
            h,
            bgra: vec![v; (w * h * 4) as usize],
            x: 0,
            y: 0,
            display: 0,
            at: Instant::now(),
        }
    }

    fn paint_rect(f: &mut Frame, x0: u32, y0: u32, x1: u32, y1: u32, v: u8) {
        let w = f.w as usize;
        for y in y0.min(f.h)..y1.min(f.h) {
            for x in x0.min(f.w)..x1.min(f.w) {
                let i = (y as usize * w + x as usize) * 4;
                f.bgra[i] = v;
                f.bgra[i + 1] = v;
                f.bgra[i + 2] = v;
                f.bgra[i + 3] = 255;
            }
        }
    }

    #[test]
    fn identical_frames_are_dispatched_only() {
        let a = solid_frame(200, 100, 40);
        let b = solid_frame(200, 100, 40);
        assert_eq!(classify_frame_change(&a, &b, Some((50, 50)), false, false), ProgressTier::DispatchedOnly);
    }

    #[test]
    fn compact_popover_near_anchor_is_control_only() {
        let a = solid_frame(200, 100, 40);
        let mut b = solid_frame(200, 100, 40);
        // 20% x 30% popover at (20..60, 10..40) near click anchor (30, 20)
        paint_rect(&mut b, 20, 10, 60, 40, 220);
        assert_eq!(classify_frame_change(&a, &b, Some((30, 20)), true, false), ProgressTier::ControlOnly);
    }

    #[test]
    fn broad_change_is_substantive() {
        let a = solid_frame(200, 100, 40);
        let mut b = solid_frame(200, 100, 40);
        // 60% x 60% navigation/scroll change
        paint_rect(&mut b, 0, 0, 120, 60, 200);
        assert_eq!(classify_frame_change(&a, &b, Some((30, 20)), true, false), ProgressTier::Substantive);
    }

    #[test]
    fn compact_change_far_from_anchor_is_substantive() {
        let a = solid_frame(200, 100, 40);
        let mut b = solid_frame(200, 100, 40);
        // Compact 15% x 20% change in bottom-right, anchor in top-left
        paint_rect(&mut b, 150, 70, 180, 90, 220);
        assert_eq!(classify_frame_change(&a, &b, Some((10, 10)), true, false), ProgressTier::Substantive);
    }

    #[test]
    fn reflection_triggers_only_after_two_stalled_steps_when_enabled() {
        assert!(!should_trigger_reflection(true, false, true));
        assert!(!should_trigger_reflection(false, true, true));
        assert!(!should_trigger_reflection(true, true, false));
        assert!(should_trigger_reflection(true, true, true));
    }
}

/// Decide whether to request a single-step same-prefix reflection after two consecutive stalled steps.
pub fn should_trigger_reflection(cur_stalled: bool, prev_stalled: bool, think_enabled: bool) -> bool {
    cur_stalled && prev_stalled && think_enabled
}
