//! Safe Rust bindings over `src/macos/ui_bridge.m`.
#![allow(dead_code)]

use std::ffi::{CString, c_char, c_void};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ShDrawCmd {
    pub kind: i32,
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub width: f32,
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub alpha: f32,
    pub ellipse: bool,
    pub font: f32,
    pub pad_x: f32,
    pub pad_y: f32,
    pub center: bool,
    pub has_plate: bool,
    pub plate_r: u8,
    pub plate_g: u8,
    pub plate_b: u8,
    pub shown: f32,
    pub soft: f32,
    pub dot: f32,
    pub points: *const f32,
    pub point_count: usize,
    pub text: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ShMenuItem {
    pub item_id: i32,
    pub title: [c_char; 128],
    pub enabled: bool,
    pub separator_before: bool,
}

impl Default for ShMenuItem {
    fn default() -> Self {
        Self { item_id: 0, title: [0; 128], enabled: false, separator_before: false }
    }
}

pub type ShWindowClickCb = extern "C" fn(ctx: *mut c_void, cg_x: i32, cg_y: i32, right_btn: bool);
pub type ShReleaseCtxCb = extern "C" fn(ctx: *mut c_void);
pub type ShTypeRoomCb = extern "C" fn(ctx: *mut c_void, long_mode: bool, rows: u32, row_h: i32);
pub type ShTypeDoneCb = extern "C" fn(ctx: *mut c_void, utf8_or_null: *const c_char);
pub type ShMenuQueryCb = extern "C" fn(ctx: *mut c_void, is_ball: bool, out: *mut ShMenuItem, cap: usize) -> usize;
pub type ShMenuActionCb = extern "C" fn(ctx: *mut c_void, action_id: i32);
pub type ShWebMsgCb = extern "C" fn(ctx: *mut c_void, json_utf8: *const c_char);
pub type ShWebClosedCb = extern "C" fn(ctx: *mut c_void);

unsafe extern "C" {
    pub fn sh_register_excluded_window(window_id: u32, excluded: bool);
    pub fn sh_refresh_capture_filters();

    pub fn sh_ui_ensure_app();
    pub fn sh_ui_run_loop();
    pub fn sh_ui_stop_loop();
    pub fn sh_ui_pump_once();
    pub fn sh_display_top_inset(cg_x: i32, cg_y: i32) -> i32;
    pub fn sh_ui_alert(msg: *const c_char);
    pub fn sh_ui_open_url(url_utf8: *const c_char);
    pub fn sh_clipboard_read(buf: *mut c_char, cap: usize) -> bool;
    pub fn sh_clipboard_write(utf8: *const c_char) -> bool;

    pub fn sh_text_measure(utf8: *const c_char, font_size: f32, max_w: f32, out_w: *mut f32, out_h: *mut f32);
    pub fn sh_render_draws(
        cmds: *const ShDrawCmd,
        count: usize,
        origin_x: f32,
        origin_y: f32,
        w: u32,
        h: u32,
        out_bgra: *mut u8,
    ) -> bool;

    pub fn sh_layer_window_new(
        title: *const c_char,
        excluded: bool,
        above_status: bool,
        cb: Option<ShWindowClickCb>,
        release_cb: Option<ShReleaseCtxCb>,
        ctx: *mut c_void,
    ) -> *mut c_void;
    pub fn sh_layer_window_set_clicks(ptr: *mut c_void, take_clicks: bool);
    pub fn sh_layer_window_show(ptr: *mut c_void, bgra: *const u8, w: u32, h: u32, cg_x: i32, cg_y: i32, alpha: f32);
    pub fn sh_layer_window_shift(ptr: *mut c_void, cg_x: i32, cg_y: i32);
    pub fn sh_layer_window_hide(ptr: *mut c_void);
    pub fn sh_layer_window_id(ptr: *mut c_void) -> u32;
    pub fn sh_layer_window_is_visible(ptr: *mut c_void) -> bool;
    pub fn sh_layer_window_destroy(ptr: *mut c_void);

    pub fn sh_typebox_open(
        cg_x: i32,
        cg_y: i32,
        short_w: i32,
        long_w: i32,
        max_rows: u32,
        font_size: f32,
        hint: *const c_char,
        room_cb: ShTypeRoomCb,
        done_cb: ShTypeDoneCb,
        release_cb: Option<ShReleaseCtxCb>,
        ctx: *mut c_void,
        out_row_h: *mut i32,
    ) -> *mut c_void;
    pub fn sh_typebox_set_frame(ptr: *mut c_void, x0: i32, y0: i32, x1: i32, y1: i32);
    pub fn sh_typebox_close(ptr: *mut c_void);

    pub fn sh_tray_create(
        icon_png: *const u8,
        icon_len: usize,
        off_png: *const u8,
        off_len: usize,
        query_cb: ShMenuQueryCb,
        action_cb: ShMenuActionCb,
        release_cb: Option<ShReleaseCtxCb>,
        ctx: *mut c_void,
    ) -> *mut c_void;
    pub fn sh_tray_set_pale(ptr: *mut c_void, pale: bool);
    pub fn sh_tray_popup_ball_menu(ptr: *mut c_void);
    pub fn sh_tray_destroy(ptr: *mut c_void);

    pub fn sh_settings_open(
        html_utf8: *const c_char,
        width: f32,
        height: f32,
        msg_cb: ShWebMsgCb,
        closed_cb: ShWebClosedCb,
        ctx: *mut c_void,
    ) -> *mut c_void;
    pub fn sh_settings_post_json(ptr: *mut c_void, json_utf8: *const c_char);
    pub fn sh_settings_focus(ptr: *mut c_void);
    pub fn sh_settings_fit(ptr: *mut c_void, width: f32, height: f32);
    pub fn sh_settings_ball_origin(
        ptr: *mut c_void,
        rel_x: f32,
        rel_y: f32,
        rel_side: f32,
        out_x: *mut f32,
        out_y: *mut f32,
        out_side: *mut f32,
    ) -> bool;
    pub fn sh_settings_close(ptr: *mut c_void);
}

pub fn text_measure(text: &str, font: f32, max_w: f32) -> (f32, f32) {
    let Ok(c) = CString::new(text.replace('\0', "")) else {
        return (text.chars().count() as f32 * font, font * 1.4);
    };
    let (mut w, mut h) = (0.0f32, 0.0f32);
    unsafe { sh_text_measure(c.as_ptr(), font, max_w, &mut w, &mut h) };
    (w, h)
}

pub fn display_top_inset(x: i32, y: i32) -> i32 {
    unsafe { sh_display_top_inset(x, y) }
}

pub fn open_url(url: &str) {
    if let Ok(c) = CString::new(url) {
        unsafe { sh_ui_open_url(c.as_ptr()) };
    }
}

pub fn clipboard_read() -> Option<String> {
    let mut buf = vec![0 as c_char; 4096];
    let ok = unsafe { sh_clipboard_read(buf.as_mut_ptr(), buf.len()) };
    ok.then(|| crate::macos::bridge::cbuf_to_string(&buf)).filter(|s| !s.is_empty())
}

pub fn clipboard_write(text: &str) -> bool {
    let Ok(c) = CString::new(text.replace('\0', "")) else {
        return false;
    };
    unsafe { sh_clipboard_write(c.as_ptr()) }
}

pub fn write_menu_title(dst: &mut [c_char; 128], text: &str) {
    let bytes = text.as_bytes();
    let n = bytes.len().min(dst.len() - 1);
    for (i, &b) in bytes[..n].iter().enumerate() {
        dst[i] = b as c_char;
    }
    dst[n] = 0;
}
