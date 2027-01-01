//! macOS AppKit `Glass` surface used by `src/ball.rs`.
//! Always sets `excluded = true` (`NSWindowSharingNone` + `SCContentFilter excludingWindows`)
//! so neither the ball nor its flying pointer appear in screenshots.

use crate::macos::ui_bridge;
use anyhow::Result;
use std::ffi::{CString, c_void};
use std::sync::Mutex;

extern "C" fn on_click(ctx: *mut c_void, x: i32, y: i32, right: bool) {
    if ctx.is_null() {
        return;
    }
    let slot = unsafe { &*(ctx as *const Mutex<Option<(i32, i32, bool)>>) };
    if let Ok(mut g) = slot.lock() {
        *g = Some((x, y, right));
    }
}

pub struct Glass {
    ptr: *mut c_void,
    pressed: Box<Mutex<Option<(i32, i32, bool)>>>,
    pub shown: bool,
    pub takes: bool,
}

unsafe impl Send for Glass {}

impl Glass {
    pub fn new(title: &str) -> Result<Self> {
        let pressed = Box::new(Mutex::new(None));
        let ctitle = CString::new(title).unwrap_or_default();
        let ptr = unsafe {
            ui_bridge::sh_layer_window_new(
                ctitle.as_ptr(),
                true,
                true,
                Some(on_click),
                (&*pressed as *const Mutex<Option<(i32, i32, bool)>>) as *mut c_void,
            )
        };
        if ptr.is_null() {
            anyhow::bail!("无法创建 macOS 悬浮窗：{title}");
        }
        Ok(Self { ptr, pressed, shown: false, takes: false })
    }

    pub fn take_clicks(&mut self, yes: bool) {
        if std::mem::replace(&mut self.takes, yes) != yes {
            unsafe { ui_bridge::sh_layer_window_set_clicks(self.ptr, yes) };
        }
    }

    pub fn take_pressed(&self) -> Option<(i32, i32, bool)> {
        self.pressed.lock().ok().and_then(|mut g| g.take())
    }

    pub fn show(&mut self, bgra: &[u8], w: usize, h: usize, at: (i32, i32), alpha: f32) -> Result<()> {
        unsafe {
            ui_bridge::sh_layer_window_show(
                self.ptr,
                bgra.as_ptr(),
                w as u32,
                h as u32,
                at.0,
                at.1,
                alpha,
            );
        }
        self.shown = true;
        Ok(())
    }

    pub fn shift(&self, at: (i32, i32)) {
        unsafe { ui_bridge::sh_layer_window_shift(self.ptr, at.0, at.1) };
    }

    pub fn hide(&mut self) {
        if std::mem::take(&mut self.shown) {
            unsafe { ui_bridge::sh_layer_window_hide(self.ptr) };
        }
    }
}

impl Drop for Glass {
    fn drop(&mut self) {
        unsafe { ui_bridge::sh_layer_window_destroy(self.ptr) };
    }
}
