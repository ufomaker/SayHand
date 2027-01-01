//! Safe Rust wrappers over `src/macos/bridge.m`.
#![allow(dead_code)]

use std::ffi::{CStr, CString, c_char, c_void};

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct ShDisplayInfo {
    pub display_id: u32,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub pixel_w: u32,
    pub pixel_h: u32,
    pub scale_pct: u32,
    pub primary: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct ShFrontWindow {
    pub window_id: u64,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub has_bounds: bool,
    pub is_spotlight: bool,
    pub pid: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct ShEventData {
    pub kind: i32,
    pub keycode: u16,
    pub flags: u64,
    pub x: i32,
    pub y: i32,
    pub dx: i32,
    pub dy: i32,
    pub button: i32,
    pub tag: i64,
}

pub type ShFrameCallback = extern "C" fn(ctx: *mut c_void, base: *const u8, w: u32, h: u32, bytes_per_row: u32);
pub type ShTapCallback = extern "C" fn(ctx: *mut c_void, ev: *const ShEventData) -> bool;
pub type ShTapReadyCallback = extern "C" fn(ctx: *mut c_void, ok: bool, run_loop_ptr: usize, err: *const c_char);

unsafe extern "C" {
    pub fn sh_preflight_screen_capture() -> bool;
    pub fn sh_request_screen_capture() -> bool;
    pub fn sh_is_accessibility_trusted(prompt: bool) -> bool;
    pub fn sh_preflight_listen_event() -> bool;
    pub fn sh_request_listen_event() -> bool;
    pub fn sh_microphone_auth_status() -> i32;
    pub fn sh_request_microphone_access() -> bool;
    pub fn sh_open_privacy_pane(pane: *const c_char);

    pub fn sh_list_displays(out: *mut ShDisplayInfo, cap: usize) -> usize;
    pub fn sh_front_window(out: *mut ShFrontWindow, title_buf: *mut c_char, title_cap: usize) -> bool;
    pub fn sh_is_app_frontmost(app_path_or_name: *const c_char) -> bool;
    pub fn sh_app_localized_names(
        app_path: *const c_char,
        zh_buf: *mut c_char,
        zh_cap: usize,
        en_buf: *mut c_char,
        en_cap: usize,
    ) -> bool;

    pub fn sh_capture_start(
        display_id: u32,
        width: u32,
        height: u32,
        fps: u32,
        cb: ShFrameCallback,
        ctx: *mut c_void,
        err_buf: *mut c_char,
        err_cap: usize,
    ) -> *mut c_void;
    pub fn sh_capture_is_stopped(ptr: *mut c_void, err_buf: *mut c_char, err_cap: usize) -> bool;
    pub fn sh_capture_stop(ptr: *mut c_void);

    pub fn sh_cursor_pos(x: *mut i32, y: *mut i32);
    pub fn sh_current_flags() -> u64;
    pub fn sh_current_buttons() -> u32;
    pub fn sh_seconds_since_last_input() -> f64;
    pub fn sh_post_mouse_move(x: i32, y: i32, dragged_btn: i32, flags: u64, tag: i64) -> bool;
    pub fn sh_post_mouse_button(x: i32, y: i32, btn: i32, down: bool, click_state: i64, flags: u64, tag: i64) -> bool;
    pub fn sh_post_key(keycode: u16, down: bool, is_modifier: bool, flags: u64, tag: i64) -> bool;
    pub fn sh_post_unicode(units: *const u16, len: usize, tag: i64) -> bool;
    pub fn sh_post_wheel(lines: i32, tag: i64) -> bool;

    pub fn sh_tap_run_on_current_thread(
        cb: ShTapCallback,
        ctx: *mut c_void,
        ready_cb: ShTapReadyCallback,
        ready_ctx: *mut c_void,
    );
    pub fn sh_tap_stop(run_loop_ptr: usize);
    pub fn sh_vision_ocr_bgra(bgra: *const u8, w: u32, h: u32) -> *mut c_char;
    pub fn sh_free_cstr(ptr: *mut c_char);
}

pub fn cbuf_to_string(buf: &[c_char]) -> String {
    unsafe { CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned() }
}

pub fn open_privacy_pane(pane: &str) {
    if let Ok(c) = CString::new(pane) {
        unsafe { sh_open_privacy_pane(c.as_ptr()) };
    }
}

pub fn list_displays() -> Vec<ShDisplayInfo> {
    let mut buf = vec![ShDisplayInfo::default(); 32];
    let n = unsafe { sh_list_displays(buf.as_mut_ptr(), buf.len()) };
    buf.truncate(n);
    buf
}

pub fn front_window() -> Option<(ShFrontWindow, String)> {
    let mut out = ShFrontWindow::default();
    let mut title = vec![0 as c_char; 512];
    let ok = unsafe { sh_front_window(&mut out, title.as_mut_ptr(), title.len()) };
    if ok {
        Some((out, cbuf_to_string(&title)))
    } else {
        None
    }
}

pub fn app_localized_names(path: &str) -> (String, String) {
    let Ok(cpath) = CString::new(path) else {
        return (String::new(), String::new());
    };
    let mut zh = vec![0 as c_char; 256];
    let mut en = vec![0 as c_char; 256];
    unsafe {
        sh_app_localized_names(cpath.as_ptr(), zh.as_mut_ptr(), zh.len(), en.as_mut_ptr(), en.len());
    }
    (cbuf_to_string(&zh), cbuf_to_string(&en))
}

pub fn cursor_pos() -> (i32, i32) {
    let (mut x, mut y) = (0, 0);
    unsafe { sh_cursor_pos(&mut x, &mut y) };
    (x, y)
}

/// Run local Apple Vision OCR over a tightly-packed BGRA image buffer.
pub fn vision_ocr_bgra(bgra: &[u8], w: u32, h: u32) -> Option<String> {
    if bgra.len() < (w as usize) * (h as usize) * 4 {
        return None;
    }
    let ptr = unsafe { sh_vision_ocr_bgra(bgra.as_ptr(), w, h) };
    if ptr.is_null() {
        return None;
    }
    let s = unsafe { CStr::from_ptr(ptr).to_string_lossy().into_owned() };
    unsafe { sh_free_cstr(ptr) };
    Some(s)
}
