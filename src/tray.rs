//! The icon beside the clock with its menu. The window behind it is never seen. It also finds out that the program was started once more.
use crate::app::App;
use crate::newest;
use crate::ui::t;
use anyhow::{Context, Result};
use std::cell::RefCell;
use std::sync::Arc;
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

const CLASS: PCWSTR = w!("sayhand tray");
/// Messages to our window: from the icon, from a second start, and that the icon has to look different.
const ICON: u32 = WM_APP + 1;
const AGAIN: u32 = WM_APP + 2;
const LOOK: u32 = WM_APP + 3;
const LEAVE: u32 = WM_APP + 4;
/// The ball was pressed with the right button.
const BALL: u32 = WM_APP + 5;

/// The icon was picked with the keyboard.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

const SETTINGS: usize = 1;
const PAUSE: usize = 2;
const QUIT: usize = 3;
const HIDE: usize = 4;
/// There is a newer version.
const UPDATE: usize = 5;

/// Numbers of the icons in the program file, see build.rs.
pub const COLORED: u16 = 1;
pub const PALE: u16 = 2;

struct Tray {
    app: Arc<App>,
    /// Windows sends it when the taskbar is there again, without our icon.
    reborn: u32,
}

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

/// The icon of the program, so many pixels wide.
pub fn icon(which: u16, side: i32) -> Option<HICON> {
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        let h = LoadImageW(Some(module.into()), PCWSTR(which as usize as *const u16), IMAGE_ICON, side, side, LR_DEFAULTCOLOR).ok()?;
        Some(HICON(h.0))
    }
}

/// The window of the program that is running already.
pub fn other() -> Option<HWND> {
    unsafe { FindWindowW(CLASS, None) }.ok().filter(|h| !h.is_invalid())
}

/// The user has started the program although it is running: they are looking for it.
pub fn wake(h: HWND) {
    unsafe {
        let mut id = 0;
        GetWindowThreadProcessId(h, Some(&mut id));
        // it may bring its window to the front, which only we could at this moment
        let _ = AllowSetForegroundWindow(id);
        let _ = PostMessageW(Some(h), AGAIN, WPARAM(0), LPARAM(0));
    }
}

/// The icon should look like what goes on now.
pub fn refresh(h: isize) {
    let _ = unsafe { PostMessageW(Some(HWND(h as *mut _)), LOOK, WPARAM(0), LPARAM(0)) };
}

/// Where the mouse is now.
pub fn menu_of_the_ball(h: isize) {
    let _ = unsafe { PostMessageW(Some(HWND(h as *mut _)), BALL, WPARAM(0), LPARAM(0)) };
}

pub fn leave(h: isize) {
    let _ = unsafe { PostMessageW(Some(HWND(h as *mut _)), LEAVE, WPARAM(0), LPARAM(0)) };
}

fn data(h: HWND, pale: bool) -> NOTIFYICONDATAW {
    let mut d = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: h, uID: 1, uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP, uCallbackMessage: ICON, ..Default::default() };
    d.hIcon = icon(if pale { PALE } else { COLORED }, unsafe { GetSystemMetrics(SM_CXSMICON) }).unwrap_or_default();
    for (to, from) in d.szTip.iter_mut().zip("SayHand".encode_utf16()) {
        *to = from;
    }
    d
}

fn put(h: HWND, how: NOTIFY_ICON_MESSAGE, pale: bool) {
    unsafe {
        let mut d = data(h, pale);
        let _ = Shell_NotifyIconW(how, &d);
        if how == NIM_ADD {
            d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &d);
        }
        let _ = DestroyIcon(d.hIcon);
    }
}

/// What can be picked, in this order; the empty line stands before the last one. False: not now.
fn entries(app: &App, ball: bool) -> Vec<(usize, String, bool)> {
    let hidden = app.hidden();
    let hide = if hidden { t("显示", "Show") } else { t("隐藏", "Hide") }.to_string();
    let mut all = vec![(SETTINGS, t("设置", "Settings").to_string(), true)];
    if ball {
        // whoever something is done for has to see it
        all.push((HIDE, hide, !app.busy()));
        return all;
    }
    if let Some(v) = newest::newer() {
        all.insert(0, (UPDATE, t(format!("更新到 {v}"), format!("Update to {v}")), true));
    }
    let running = app.running();
    all.push((PAUSE, if running && app.paused() { t("继续", "Resume") } else { t("暂停", "Pause") }.to_string(), running));
    all.push((HIDE, hide, hidden || !app.busy()));
    all.push((QUIT, t("退出", "Quit").to_string(), true));
    all
}

fn menu(h: HWND, app: &App, at: (i32, i32), ball: bool) -> usize {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return 0 };
        for (id, name, possible) in entries(app, ball) {
            if id == QUIT {
                let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
            }
            let _ = AppendMenuW(m, if possible { MF_STRING } else { MF_STRING | MF_GRAYED }, id, &HSTRING::from(name.as_str()));
        }
        if ball {
            crate::type_box::menu_opens();
        }
        // otherwise it would stay open when the user clicks somewhere else
        let _ = SetForegroundWindow(h);
        let above = if ball { TPM_TOPALIGN } else { TPM_BOTTOMALIGN };
        let picked = TrackPopupMenuEx(m, (TPM_RETURNCMD | TPM_RIGHTBUTTON | above).0, at.0, at.1, h, None);
        if ball {
            crate::type_box::menu_closed(h, picked.0 != 0);
        }
        let _ = PostMessageW(Some(h), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        picked.0 as usize
    }
}

fn picked(app: &Arc<App>, what: usize) {
    match what {
        SETTINGS => app.settings(""),
        UPDATE => crate::settings_window::show("release"),
        PAUSE => app.pause(!app.paused()),
        HIDE if app.hidden() => app.hide(false),
        // it may have begun to work while the menu was open
        HIDE => app.dismiss(),
        QUIT => unsafe { PostQuitMessage(0) },
        _ => {}
    }
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let Some((app, reborn)) = TRAY.with_borrow(|t| t.as_ref().map(|t| (t.app.clone(), t.reborn))) else {
        return unsafe { DefWindowProcW(h, m, w, l) };
    };
    match m {
        ICON if matches!(l.0 as u32 & 0xFFFF, WM_CONTEXTMENU | NIN_SELECT | NIN_KEYSELECT) => {
            let at = ((w.0 & 0xFFFF) as i16 as i32, (w.0 >> 16 & 0xFFFF) as i16 as i32);
            picked(&app, menu(h, &app, at, false));
        }
        BALL => {
            let mut p = POINT::default();
            let _ = unsafe { GetCursorPos(&mut p) };
            // clear of the ball and what is beside it: a press there is one on the ball, whatever lies on it
            let y = app.buttons.bottom().map_or(p.y, |b| b.max(p.y)) + 6;
            picked(&app, menu(h, &app, (p.x, y), true));
        }
        AGAIN => {
            app.hide(false);
            app.settings("");
        }
        LOOK => put(h, NIM_MODIFY, app.paused()),
        LEAVE => unsafe { PostQuitMessage(0) },
        // Windows shuts down and waits a few seconds for us
        WM_ENDSESSION if w.0 != 0 => app.quit(),
        _ if m == reborn => put(h, NIM_ADD, app.paused()),
        _ => return unsafe { DefWindowProcW(h, m, w, l) },
    }
    LRESULT(0)
}

/// Until the user wants to leave.
pub fn serve(app: Arc<App>) -> Result<()> {
    unsafe {
        let module = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: module.into(), lpszClassName: CLASS, ..Default::default() });
        // no window only for messages: those do not hear that the taskbar is there again
        let h = CreateWindowExW(WS_EX_TOOLWINDOW, CLASS, w!("SayHand"), WS_POPUP, 0, 0, 0, 0, None, None, Some(module.into()), None).context("无法创建托盘图标")?;
        TRAY.set(Some(Tray { app: app.clone(), reborn: RegisterWindowMessageW(w!("TaskbarCreated")) }));
        put(h, NIM_ADD, app.paused());
        app.tray_is(h.0 as isize);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            DispatchMessageW(&m);
        }
        app.tray_is(0);
        put(h, NIM_DELETE, false);
        let _ = DestroyWindow(h);
        TRAY.set(None);
    }
    Ok(())
}
