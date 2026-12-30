//! Android display metrics store (A1).
//! Updated from Kotlin via `SayHandCore.nativeSetDisplayInfo`.

use crate::displays::Display;
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Copy, Debug)]
pub struct DisplayInfo {
    pub w: u32,
    pub h: u32,
    pub dpi: u32,
}

static PRIMARY_DISPLAY: OnceLock<Mutex<DisplayInfo>> = OnceLock::new();

fn slot() -> &'static Mutex<DisplayInfo> {
    PRIMARY_DISPLAY.get_or_init(|| Mutex::new(DisplayInfo { w: 0, h: 0, dpi: 0 }))
}

pub fn set_primary(w: u32, h: u32, dpi: u32) {
    if let Ok(mut g) = slot().lock() {
        *g = DisplayInfo { w, h, dpi };
    }
}

pub fn get_primary() -> DisplayInfo {
    slot().lock().map(|g| *g).unwrap_or(DisplayInfo { w: 0, h: 0, dpi: 0 })
}

pub fn list() -> Vec<Display> {
    let info = get_primary();
    if info.w == 0 || info.h == 0 {
        return vec![];
    }
    let scale = if info.dpi == 0 {
        100
    } else {
        (info.dpi * 100 / 160).max(50)
    };
    vec![Display {
        x: 0,
        y: 0,
        w: info.w,
        h: info.h,
        scale,
        primary: true,
    }]
}

pub fn front(displays: &[Display]) -> crate::displays::Front {
    let on = (!displays.is_empty()).then_some(0);
    let fg = crate::android::input::foreground_id();
    let ours = crate::android::input::is_own_app_foreground();
    crate::displays::Front { window: fg, on, ours, mouse: on }
}
