//! Borderless IME-compatible floating text input box backed by AppKit `NSTextView`.

use crate::macos::ui_bridge;
use anyhow::Result;
use std::cell::Cell;
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

static OPEN: AtomicU32 = AtomicU32::new(0);

pub fn is_open() -> bool {
    OPEN.load(Ordering::Relaxed) > 0
}

const FULL: f32 = 0.67;
const EMPTY: f32 = 0.45;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    pub long: bool,
    pub rows: u32,
    pub row: i32,
}

#[derive(Clone, Copy)]
pub struct Sizes {
    pub short: i32,
    pub long: i32,
    pub rows: u32,
}

impl Sizes {
    #[allow(dead_code)]
    fn wide(&self, long: bool) -> i32 {
        if long { self.long } else { self.short }
    }

    #[allow(dead_code)]
    fn long(&self, widest: i32, several: bool, was: bool) -> bool {
        several || widest as f32 > self.short as f32 * if was { EMPTY } else { FULL }
    }
}

pub enum Said {
    Room(Room),
    Line(Option<String>),
}

struct CallbackCtx {
    on: std::sync::Mutex<Box<dyn Fn(Said) + Send>>,
    finished: AtomicBool,
}

extern "C" fn on_room(ctx: *mut c_void, long_mode: bool, rows: u32, row_h: i32) {
    if ctx.is_null() {
        return;
    }
    let c = unsafe { &*(ctx as *const CallbackCtx) };
    if let Ok(f) = c.on.lock() {
        f(Said::Room(Room { long: long_mode, rows, row: row_h }));
    }
}

extern "C" fn on_done(ctx: *mut c_void, utf8_or_null: *const c_char) {
    if ctx.is_null() {
        return;
    }
    let c = unsafe { &*(ctx as *const CallbackCtx) };
    if c.finished.swap(true, Ordering::SeqCst) {
        return;
    }
    let line = if utf8_or_null.is_null() {
        None
    } else {
        let s = unsafe { CStr::from_ptr(utf8_or_null).to_string_lossy().into_owned() };
        (!s.is_empty()).then_some(s)
    };
    OPEN.fetch_sub(1, Ordering::Relaxed);
    if let Ok(f) = c.on.lock() {
        f(Said::Line(line));
    }
}

pub struct TypeBox {
    ptr: *mut c_void,
    ctx: Arc<CallbackCtx>,
    at: Cell<[i32; 4]>,
}

unsafe impl Send for TypeBox {}

impl TypeBox {
    pub fn show(&self, area: [i32; 4]) {
        if self.at.replace(area) != area {
            let [x0, y0, x1, y1] = area;
            unsafe { ui_bridge::sh_typebox_set_frame(self.ptr, x0, y0, x1, y1) };
        }
    }

    pub fn focus(&self) {
        let [x0, y0, x1, y1] = self.at.get();
        if x1 > x0 && y1 > y0 {
            unsafe { ui_bridge::sh_typebox_set_frame(self.ptr, x0, y0, x1, y1) };
        }
    }
}

impl Drop for TypeBox {
    fn drop(&mut self) {
        if !self.ctx.finished.swap(true, Ordering::SeqCst) {
            OPEN.fetch_sub(1, Ordering::Relaxed);
        }
        unsafe { ui_bridge::sh_typebox_close(self.ptr) };
        // Keep `ctx` alive long enough for any queued main-thread callback to finish safely.
        let keep = self.ctx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            drop(keep);
        });
    }
}

pub fn open(at: (i32, i32), sizes: Sizes, font: f32, hint: &str, on: impl Fn(Said) + Send + 'static) -> Result<(TypeBox, Room)> {
    let hint_c = CString::new(hint.replace('\0', "")).unwrap_or_default();
    let ctx = Arc::new(CallbackCtx {
        on: std::sync::Mutex::new(Box::new(on)),
        finished: AtomicBool::new(false),
    });
    let mut row_h = 0i32;
    OPEN.fetch_add(1, Ordering::Relaxed);
    let ptr = unsafe {
        ui_bridge::sh_typebox_open(
            at.0,
            at.1,
            sizes.short,
            sizes.long,
            sizes.rows,
            font,
            hint_c.as_ptr(),
            on_room,
            on_done,
            Arc::as_ptr(&ctx) as *mut c_void,
            &mut row_h,
        )
    };
    if ptr.is_null() {
        OPEN.fetch_sub(1, Ordering::Relaxed);
        anyhow::bail!("无法打开 macOS 输入框");
    }
    let room = Room { long: false, rows: 1, row: row_h.max(1) };
    Ok((TypeBox { ptr, ctx, at: Cell::default() }, room))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_gets_long_in_time_and_does_not_flutter() {
        let s = Sizes { short: 112, long: 290, rows: 5 };
        assert!(!s.long(74, false, false) && s.long(76, false, false), "two thirds");
        assert!(s.long(60, false, true) && !s.long(49, false, true), "taking one letter back changes nothing");
        assert!(s.long(10, true, false), "two lines are never narrow");
        assert_eq!((s.wide(false), s.wide(true)), (112, 290));
    }
}
