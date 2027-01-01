//! CoreGraphics display enumeration and frontmost window tracking.
//! Coordinates are strictly global CoreGraphics logical points (`scale: 100`) so mixed-DPI
//! monitors never overlap and `Display`, `Frame`, `CGEvent`, and `CGWindowList` stay 1:1.

use crate::displays::{Display, holding};
use crate::macos::bridge;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayMeta {
    pub display_id: u32,
    pub display: Display,
    pub pixel_w: u32,
    pub pixel_h: u32,
    pub backing_scale_pct: u32,
}

pub fn list_meta() -> Vec<DisplayMeta> {
    let mut all: Vec<DisplayMeta> = bridge::list_displays()
        .into_iter()
        .map(|d| DisplayMeta {
            display_id: d.display_id,
            display: Display {
                x: d.x,
                y: d.y,
                w: d.w,
                h: d.h,
                scale: 100,
                primary: d.primary,
            },
            pixel_w: d.pixel_w,
            pixel_h: d.pixel_h,
            backing_scale_pct: d.scale_pct,
        })
        .collect();
    all.sort_by_key(|m| (!m.display.primary, m.display.x, m.display.y));
    all
}

pub fn list() -> Vec<Display> {
    list_meta().into_iter().map(|m| m.display).collect()
}

pub fn display_id_for(target: &Display) -> Option<u32> {
    let metas = list_meta();
    metas
        .iter()
        .find(|m| (m.display.x, m.display.y, m.display.w, m.display.h) == (target.x, target.y, target.w, target.h))
        .or_else(|| metas.iter().find(|m| m.display.primary))
        .or_else(|| metas.first())
        .map(|m| m.display_id)
}

pub fn front(displays: &[Display]) -> crate::displays::Front {
    let pos = bridge::cursor_pos();
    let mouse = holding(displays, (pos.0, pos.1, pos.0 + 1, pos.1 + 1));
    let Some((win, _)) = bridge::front_window() else {
        return crate::displays::Front { window: 0, on: None, ours: false, mouse };
    };
    let on = if !win.has_bounds || win.is_spotlight {
        None
    } else {
        holding(displays, (win.x, win.y, win.x + win.w, win.y + win.h))
    };
    let ours = win.pid == std::process::id() as i32;
    crate::displays::Front { window: win.window_id, on, ours, mouse }
}

pub fn taskbar(_at: (i32, i32)) -> Option<[i32; 4]> {
    None
}

pub fn window_closed(_window: u64) -> bool {
    false
}

pub fn display_bounds(at: (i32, i32)) -> [i32; 4] {
    let all = list();
    let idx = holding(&all, (at.0, at.1, at.0 + 1, at.1 + 1)).unwrap_or(0);
    all.get(idx).map_or([0, 0, 1440, 900], |d| [d.x, d.y, d.x + d.w as i32, d.y + d.h as i32])
}

pub fn free_part(at: (i32, i32)) -> [i32; 4] {
    let [x0, y0, x1, y1] = display_bounds(at);
    let top = crate::macos::ui_bridge::display_top_inset(at.0, at.1).max(0);
    let y = (y0 + top).min(y1);
    [x0, y, (x1 - x0).max(1), (y1 - y).max(1)]
}

pub fn scaling(_at: (i32, i32)) -> f32 {
    1.0
}

pub fn front_id() -> u64 {
    bridge::front_window().map_or(0, |(w, _)| w.window_id)
}

pub fn front_title() -> String {
    bridge::front_window().map_or_else(String::new, |(_, title)| title)
}

pub fn spotlight_open() -> bool {
    bridge::front_window().is_some_and(|(w, _)| w.is_spotlight)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meta_matches_display_list() {
        let meta = list_meta();
        let list = list();
        assert_eq!(meta.len(), list.len());
        if let Some(first) = meta.first() {
            assert!(first.display.primary);
            assert_eq!(first.display.scale, 100);
            assert!(first.pixel_w >= first.display.w);
            assert!(first.pixel_h >= first.display.h);
            assert_eq!(display_id_for(&first.display), Some(first.display_id));
        }
    }
}
