//! macOS menu bar icon (`NSStatusItem`) and ball right-click context menu.

use crate::app::App;
use crate::macos::ui_bridge::{self, ShMenuItem};
use crate::ui::t;
use anyhow::Result;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, Weak};

const SETTINGS: i32 = 1;
const PAUSE: i32 = 2;
const QUIT: i32 = 3;
const HIDE: i32 = 4;

const ICON_ON: &[u8] = include_bytes!("../../assets/ball.png");
const ICON_OFF: &[u8] = include_bytes!("../../assets/ball-off.png");

struct TrayCtx {
    app: Arc<App>,
}

static TRAY_PTR: Mutex<usize> = Mutex::new(0);
static TRAY_APP: Mutex<Option<Weak<App>>> = Mutex::new(None);

fn entries(app: &App, ball: bool) -> Vec<(i32, &'static str, bool, bool)> {
    let hidden = app.hidden();
    let hide = if hidden { t("显示", "Show") } else { t("隐藏", "Hide") };
    let mut all = vec![(SETTINGS, t("设置", "Settings"), true, false)];
    if ball {
        all.push((HIDE, hide, !app.busy(), false));
        return all;
    }
    let running = app.running();
    all.push((PAUSE, if running && app.paused() { t("继续", "Resume") } else { t("暂停", "Pause") }, running, false));
    all.push((HIDE, hide, hidden || !app.busy(), false));
    all.push((QUIT, t("退出", "Quit"), true, true));
    all
}

extern "C" fn on_query(ctx: *mut c_void, is_ball: bool, out: *mut ShMenuItem, cap: usize) -> usize {
    if ctx.is_null() || out.is_null() || cap == 0 {
        return 0;
    }
    let tctx = unsafe { &*(ctx as *const TrayCtx) };
    let items = entries(&tctx.app, is_ball);
    let n = items.len().min(cap);
    for (i, (id, title, enabled, sep)) in items.into_iter().take(n).enumerate() {
        let mut mi = ShMenuItem { item_id: id, title: [0; 128], enabled, separator_before: sep };
        ui_bridge::write_menu_title(&mut mi.title, title);
        unsafe { *out.add(i) = mi };
    }
    n
}

extern "C" fn on_action(ctx: *mut c_void, action_id: i32) {
    if ctx.is_null() {
        return;
    }
    let tctx = unsafe { &*(ctx as *const TrayCtx) };
    let app = &tctx.app;
    match action_id {
        SETTINGS => app.settings(""),
        PAUSE => app.pause(!app.paused()),
        HIDE if app.hidden() => app.hide(false),
        HIDE => app.dismiss(),
        QUIT => {
            app.quit();
            unsafe { ui_bridge::sh_ui_stop_loop() };
        }
        _ => {}
    }
}

extern "C" fn release_tray_ctx(ctx: *mut c_void) {
    if !ctx.is_null() {
        unsafe { drop(Box::from_raw(ctx as *mut TrayCtx)) };
    }
}

pub fn refresh(h: isize) {
    if h == 0 {
        return;
    }
    let pale = TRAY_APP
        .lock()
        .ok()
        .and_then(|g| g.as_ref().and_then(Weak::upgrade))
        .map(|app| app.paused());
    if let Some(pale) = pale {
        set_pale(pale);
    }
}

pub fn set_pale(pale: bool) {
    let g = TRAY_PTR.lock().unwrap_or_else(|e| e.into_inner());
    if *g != 0 {
        unsafe { ui_bridge::sh_tray_set_pale(*g as *mut c_void, pale) };
    }
}

pub fn menu_of_the_ball(_h: isize) {
    let g = TRAY_PTR.lock().unwrap_or_else(|e| e.into_inner());
    if *g != 0 {
        unsafe { ui_bridge::sh_tray_popup_ball_menu(*g as *mut c_void) };
    }
}

pub fn leave(_h: isize) {
    unsafe { ui_bridge::sh_ui_stop_loop() };
}

pub fn serve(app: Arc<App>) -> Result<()> {
    unsafe { ui_bridge::sh_ui_ensure_app() };
    let ctx_ptr = Box::into_raw(Box::new(TrayCtx { app: app.clone() })) as *mut c_void;
    let ptr = unsafe {
        ui_bridge::sh_tray_create(
            ICON_ON.as_ptr(),
            ICON_ON.len(),
            ICON_OFF.as_ptr(),
            ICON_OFF.len(),
            on_query,
            on_action,
            Some(release_tray_ctx),
            ctx_ptr,
        )
    };
    if ptr.is_null() {
        unsafe { drop(Box::from_raw(ctx_ptr as *mut TrayCtx)) };
        anyhow::bail!("无法创建 macOS 菜单栏图标");
    }
    *TRAY_PTR.lock().unwrap_or_else(|e| e.into_inner()) = ptr as usize;
    *TRAY_APP.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::downgrade(&app));
    set_pale(app.paused());
    app.tray_is(1);
    unsafe { ui_bridge::sh_ui_run_loop() };
    app.tray_is(0);
    *TRAY_APP.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let old = std::mem::take(&mut *TRAY_PTR.lock().unwrap_or_else(|e| e.into_inner()));
    if old != 0 {
        // `sh_tray_destroy` invokes `release_tray_ctx` on main after clearing callbacks.
        unsafe { ui_bridge::sh_tray_destroy(old as *mut c_void) };
    }
    Ok(())
}

#[cfg(any(test, target_os = "macos"))]
pub fn menu_labels_for_test(app: &App, is_ball: bool) -> Vec<&'static str> {
    entries(app, is_ball).into_iter().map(|(_, label, _, _)| label).collect()
}
