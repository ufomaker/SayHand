//! The lowest layer: single mouse and keyboard events. `RealInput` is the only place in the program that calls SendInput.
use crate::action::Action;
#[cfg(windows)]
use crate::keys::{ALT, CTRL, SHIFT, WIN, extended};
use crate::sim::Sim;
use std::sync::Arc;
use std::time::Duration;
#[cfg(windows)]
use std::time::Instant;
#[cfg(windows)]
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, POINT};
#[cfg(windows)]
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
#[cfg(windows)]
use windows::Win32::System::SystemInformation::GetTickCount;
#[cfg(windows)]
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::*;
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowThreadProcessId, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WindowFromPoint,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

/// The pointer here is the user's own one. Every call returns false when Windows refused the event (for example the target window runs as administrator).
pub trait InputSink: Send {
    fn cursor(&self) -> (i32, i32);
    fn move_to(&mut self, x: i32, y: i32) -> bool;
    fn button(&mut self, b: Button, down: bool) -> bool;
    fn key(&mut self, vk: u16, down: bool) -> bool;
    fn unicode(&mut self, unit: u16) -> bool;
    fn wheel(&mut self, delta: i32) -> bool;
    /// Identity of the window that would receive keys now.
    fn foreground(&self) -> u64;
    /// Let go of everything still held down, except these.
    fn release_but(&mut self, keys: &[u16], button: Option<Button>);
    /// The window in front runs as administrator and we do not: Windows would drop our input without any error.
    fn out_of_reach(&self) -> bool {
        false
    }
    /// The same for the window under a point: a click goes there, whichever window is in front.
    fn out_of_reach_at(&self, _x: i32, _y: i32) -> bool {
        self.out_of_reach()
    }
    /// The user physically holds ctrl, alt, shift or win. What we hold down ourselves does not count.
    fn modifiers_held(&self) -> bool {
        false
    }
    /// The user is pressing a mouse button, for example dragging something.
    fn buttons_held(&self) -> bool {
        false
    }
    /// Called after a whole action went through.
    fn finished(&mut self, _a: &Action) {}
    /// The start menu or its search is open and has the keyboard.
    fn start_menu_open(&self) -> bool {
        false
    }
    /// No window of any program has the keyboard, only the desktop or the taskbar, or nothing at all.
    fn nothing_in_front(&self) -> bool {
        false
    }
    /// macOS optional fast path: launch/activate an app directly.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn open_app(&mut self, _name: &str) -> Option<bool> {
        None
    }
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn is_front_app(&self, _name: &str) -> bool {
        false
    }
}

/// Lower-case path of the program that owns a window, or "".
#[cfg(windows)]
fn program_of(w: HWND) -> String {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(w, Some(&mut pid));
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let (mut buf, mut n) = ([0u16; 260], 260u32);
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(p);
        if ok { String::from_utf16_lossy(&buf[..n as usize]).to_lowercase() } else { String::new() }
    }
}

/// Start and its search belong to these programs in Windows 10 and 11.
#[cfg(windows)]
pub fn real_start_menu_open() -> bool {
    let path = program_of(unsafe { GetForegroundWindow() });
    ["\\searchhost.exe", "\\startmenuexperiencehost.exe", "\\searchapp.exe"].iter().any(|e| path.ends_with(e))
}

#[cfg(target_os = "macos")]
pub fn real_start_menu_open() -> bool {
    crate::macos::input::real_start_menu_open()
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn real_start_menu_open() -> bool {
    false
}

/// Between two windows Windows gives the keyboard to one of these for a moment.
#[cfg(windows)]
fn real_nothing_in_front() -> bool {
    let mut name = [0u16; 64];
    let w = unsafe { GetForegroundWindow() };
    let n = unsafe { windows::Win32::UI::WindowsAndMessaging::GetClassNameW(w, &mut name) }.max(0) as usize;
    let class = String::from_utf16_lossy(&name[..n]);
    w == HWND::default() || class == "ForegroundStaging" || crate::displays::spans_all(&class)
}

#[cfg(target_os = "macos")]
fn real_nothing_in_front() -> bool {
    crate::macos::input::real_foreground() == 0
}

#[cfg(not(any(windows, target_os = "macos")))]
fn real_nothing_in_front() -> bool {
    false
}

/// The window in front runs as administrator and we do not.
#[cfg(windows)]
pub fn real_admin_in_front() -> bool {
    !we_are_elevated() && window_elevated(unsafe { GetForegroundWindow() })
}

#[cfg(target_os = "macos")]
pub fn real_admin_in_front() -> bool {
    false
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn real_admin_in_front() -> bool {
    false
}

/// File name of the program in front, for messages to the user.
#[cfg(windows)]
pub fn real_front_title() -> String {
    let mut t = [0u16; 256];
    let n = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowTextW(GetForegroundWindow(), &mut t) };
    String::from_utf16_lossy(&t[..n.max(0) as usize])
}

#[cfg(target_os = "macos")]
pub fn real_front_title() -> String {
    crate::macos::input::real_front_title()
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn real_front_title() -> String {
    String::new()
}

#[cfg(windows)]
fn window_elevated(w: HWND) -> bool {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(w, Some(&mut pid)) };
    pid != 0 && process_elevated(pid)
}

/// Where the user's mouse pointer is, and which mouse buttons and modifier keys are down.
#[cfg(windows)]
pub fn real_pointer() -> ((i32, i32), Vec<&'static str>) {
    let mut p = POINT::default();
    let _ = unsafe { GetCursorPos(&mut p) };
    let keys = [
        (VK_LBUTTON.0, "the left mouse button"),
        (VK_RBUTTON.0, "the right mouse button"),
        (VK_MBUTTON.0, "the middle mouse button"),
        (CTRL, "ctrl"),
        (ALT, "alt"),
        (SHIFT, "shift"),
        (WIN, "win"),
    ];
    ((p.x, p.y), keys.iter().filter(|k| unsafe { GetAsyncKeyState(k.0 as i32) } < 0).map(|k| k.1).collect())
}

#[cfg(target_os = "macos")]
pub fn real_pointer() -> ((i32, i32), Vec<&'static str>) {
    crate::macos::input::real_pointer()
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn real_pointer() -> ((i32, i32), Vec<&'static str>) {
    ((0, 0), vec![])
}

/// Whether a button of the mouse is down, other than these.
#[cfg(windows)]
pub fn real_buttons_held(but: &[Button]) -> bool {
    let all = [(Button::Left, VK_LBUTTON), (Button::Right, VK_RBUTTON), (Button::Middle, VK_MBUTTON)];
    all.iter().any(|(b, k)| !but.contains(b) && unsafe { GetAsyncKeyState(k.0 as i32) } < 0)
}

#[cfg(target_os = "macos")]
pub fn real_buttons_held(but: &[Button]) -> bool {
    crate::macos::input::real_buttons_held(but)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn real_buttons_held(_but: &[Button]) -> bool {
    false
}

/// How long neither mouse nor keyboard has been touched. A movement of the mouse counts, too.
#[cfg(windows)]
pub fn real_untouched() -> Duration {
    let mut i = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    match unsafe { GetLastInputInfo(&mut i) }.as_bool() {
        true => Duration::from_millis(unsafe { GetTickCount() }.wrapping_sub(i.dwTime).into()),
        // not known, so nobody is taken to be away
        false => Duration::ZERO,
    }
}

#[cfg(target_os = "macos")]
pub fn real_untouched() -> Duration {
    crate::macos::input::real_untouched()
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn real_untouched() -> Duration {
    Duration::ZERO
}

#[cfg(windows)]
pub fn real_foreground() -> u64 {
    unsafe { GetForegroundWindow().0 as u64 }
}

#[cfg(target_os = "macos")]
pub fn real_foreground() -> u64 {
    crate::macos::input::real_foreground()
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn real_foreground() -> u64 {
    0
}

#[cfg(windows)]
fn token_elevated(process: HANDLE) -> windows::core::Result<bool> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token)?;
        let (mut e, mut n) = (TOKEN_ELEVATION::default(), 0);
        let r = GetTokenInformation(token, TokenElevation, Some((&raw mut e).cast()), size_of::<TOKEN_ELEVATION>() as u32, &mut n);
        let _ = CloseHandle(token);
        r.map(|_| e.TokenIsElevated != 0)
    }
}

#[cfg(windows)]
pub fn we_are_elevated() -> bool {
    token_elevated(unsafe { GetCurrentProcess() }).unwrap_or(false)
}

#[cfg(not(windows))]
pub fn we_are_elevated() -> bool {
    false
}

/// Being refused the answer is an answer too: only a more privileged process can refuse.
#[cfg(windows)]
fn process_elevated(pid: u32) -> bool {
    unsafe {
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return true };
        let r = token_elevated(p).unwrap_or(true);
        let _ = CloseHandle(p);
        r
    }
}

#[derive(Default)]
pub struct RealInput {
    #[cfg(windows)]
    held: Vec<u16>,
    #[cfg(windows)]
    buttons: Vec<Button>,
    #[cfg(target_os = "macos")]
    mac: crate::macos::input::MacInput,
}

#[cfg(windows)]
fn send(inputs: &[INPUT]) -> bool {
    unsafe { SendInput(inputs, size_of::<INPUT>() as i32) == inputs.len() as u32 }
}

#[cfg(windows)]
fn mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: i32) -> bool {
    let mi = MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 };
    send(&[INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } }])
}

#[cfg(windows)]
fn keyboard(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS, mark: usize) -> INPUT {
    let ki = KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: mark };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } }
}

#[cfg(windows)]
fn pressed(vk: u16, down: bool, mark: usize) -> INPUT {
    let mut f = if down { KEYBD_EVENT_FLAGS(0) } else { KEYEVENTF_KEYUP };
    if extended(vk) {
        f |= KEYEVENTF_EXTENDEDKEY;
    }
    keyboard(vk, unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16, f, mark)
}

/// By this our own hook knows a key that was sent in the user's name and not by the executor.
pub const USERS: usize = 0x5341_5948;

/// Tell the program in front of keys that the user really pressed or let go, see `chord`.
#[cfg(windows)]
pub fn tell(keys: &[(u16, bool)]) -> bool {
    send(&keys.iter().map(|&(vk, down)| pressed(vk, down, USERS)).collect::<Vec<_>>())
}

#[cfg(target_os = "macos")]
pub fn tell(keys: &[(u16, bool)]) -> bool {
    crate::macos::input::tell(keys)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn tell(_keys: &[(u16, bool)]) -> bool {
    false
}

/// Absolute coordinates run from 0 to 65535 over the whole virtual desktop.
#[cfg_attr(not(windows), allow(dead_code))]
fn normalized(v: i32, origin: i32, size: i32) -> i32 {
    (((v - origin) as f64 + 0.5) * 65536.0 / size.max(1) as f64) as i32
}

#[cfg(windows)]
impl InputSink for RealInput {
    fn cursor(&self) -> (i32, i32) {
        let mut p = POINT::default();
        let _ = unsafe { GetCursorPos(&mut p) };
        (p.x, p.y)
    }

    fn move_to(&mut self, x: i32, y: i32) -> bool {
        let m = |i| unsafe { GetSystemMetrics(i) };
        let nx = normalized(x, m(SM_XVIRTUALSCREEN), m(SM_CXVIRTUALSCREEN));
        let ny = normalized(y, m(SM_YVIRTUALSCREEN), m(SM_CYVIRTUALSCREEN));
        if !mouse(MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK, nx, ny, 0) {
            return false;
        }
        // the event travels through the input queue; never press a button before the pointer has really arrived
        let t = Instant::now();
        while self.cursor() != (x, y) {
            if t.elapsed() > Duration::from_millis(20) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    }

    fn button(&mut self, b: Button, down: bool) -> bool {
        self.buttons.retain(|&h| h != b);
        if down {
            self.buttons.push(b);
        }
        let f = match (b, down) {
            (Button::Left, true) => MOUSEEVENTF_LEFTDOWN,
            (Button::Left, false) => MOUSEEVENTF_LEFTUP,
            (Button::Right, true) => MOUSEEVENTF_RIGHTDOWN,
            (Button::Right, false) => MOUSEEVENTF_RIGHTUP,
            (Button::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
            (Button::Middle, false) => MOUSEEVENTF_MIDDLEUP,
        };
        mouse(f, 0, 0, 0)
    }

    fn key(&mut self, vk: u16, down: bool) -> bool {
        self.held.retain(|&h| h != vk);
        if down {
            self.held.push(vk);
        }
        send(&[pressed(vk, down, 0)])
    }

    fn unicode(&mut self, unit: u16) -> bool {
        send(&[keyboard(0, unit, KEYEVENTF_UNICODE, 0), keyboard(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP, 0)])
    }

    fn wheel(&mut self, delta: i32) -> bool {
        mouse(MOUSEEVENTF_WHEEL, 0, 0, delta)
    }

    fn foreground(&self) -> u64 {
        real_foreground()
    }

    fn out_of_reach(&self) -> bool {
        real_admin_in_front()
    }

    fn out_of_reach_at(&self, x: i32, y: i32) -> bool {
        let w = unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) };
        !we_are_elevated() && window_elevated(w)
    }

    fn modifiers_held(&self) -> bool {
        [CTRL, ALT, SHIFT, WIN].iter().any(|k| !self.held.contains(k) && unsafe { GetAsyncKeyState(*k as i32) } < 0)
    }

    fn start_menu_open(&self) -> bool {
        real_start_menu_open()
    }

    fn nothing_in_front(&self) -> bool {
        real_nothing_in_front()
    }

    fn buttons_held(&self) -> bool {
        real_buttons_held(&self.buttons)
    }

    fn release_but(&mut self, keys: &[u16], button: Option<Button>) {
        for k in self.held.clone().into_iter().rev().filter(|k| !keys.contains(k)) {
            self.key(k, false);
        }
        for b in self.buttons.clone().into_iter().filter(|b| button != Some(*b)) {
            self.button(b, false);
        }
    }
}

#[cfg(target_os = "macos")]
impl InputSink for RealInput {
    fn cursor(&self) -> (i32, i32) {
        self.mac.cursor()
    }
    fn move_to(&mut self, x: i32, y: i32) -> bool {
        self.mac.move_to(x, y)
    }
    fn button(&mut self, b: Button, down: bool) -> bool {
        self.mac.button(b, down)
    }
    fn key(&mut self, vk: u16, down: bool) -> bool {
        self.mac.key(vk, down)
    }
    fn unicode(&mut self, unit: u16) -> bool {
        self.mac.unicode(unit)
    }
    fn wheel(&mut self, delta: i32) -> bool {
        self.mac.wheel(delta)
    }
    fn foreground(&self) -> u64 {
        self.mac.foreground()
    }
    fn out_of_reach(&self) -> bool {
        self.mac.out_of_reach()
    }
    fn modifiers_held(&self) -> bool {
        self.mac.modifiers_held()
    }
    fn buttons_held(&self) -> bool {
        self.mac.buttons_held()
    }
    fn start_menu_open(&self) -> bool {
        self.mac.start_menu_open()
    }
    fn nothing_in_front(&self) -> bool {
        real_nothing_in_front()
    }
    fn release_but(&mut self, keys: &[u16], button: Option<Button>) {
        self.mac.release_but(keys, button);
    }
    fn open_app(&mut self, name: &str) -> Option<bool> {
        self.mac.open_app(name)
    }
    fn is_front_app(&self, name: &str) -> bool {
        self.mac.is_front_app(name)
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
impl InputSink for RealInput {
    fn cursor(&self) -> (i32, i32) { (0, 0) }
    fn move_to(&mut self, _x: i32, _y: i32) -> bool { false }
    fn button(&mut self, _b: Button, _down: bool) -> bool { false }
    fn key(&mut self, _vk: u16, _down: bool) -> bool { false }
    fn unicode(&mut self, _unit: u16) -> bool { false }
    fn wheel(&mut self, _delta: i32) -> bool { false }
    fn foreground(&self) -> u64 { 0 }
    fn release_but(&mut self, _keys: &[u16], _button: Option<Button>) {}
}

#[cfg(any(windows, target_os = "macos"))]
impl Drop for RealInput {
    fn drop(&mut self) {
        self.release_but(&[], None);
    }
}

/// Record-only body: same timing and checks, but no event reaches Windows. With a simulator, the fake desktop reacts.
pub struct DryInput {
    pub sim: Option<Arc<Sim>>,
}

impl InputSink for DryInput {
    fn cursor(&self) -> (i32, i32) {
        if self.sim.is_some() { (960, 540) } else { RealInput::default().cursor() }
    }
    fn move_to(&mut self, _: i32, _: i32) -> bool {
        true
    }
    fn button(&mut self, _: Button, _: bool) -> bool {
        true
    }
    fn key(&mut self, _: u16, _: bool) -> bool {
        true
    }
    fn unicode(&mut self, _: u16) -> bool {
        true
    }
    fn wheel(&mut self, _: i32) -> bool {
        true
    }
    fn foreground(&self) -> u64 {
        self.sim.as_ref().map_or_else(real_foreground, |s| s.foreground())
    }
    fn release_but(&mut self, _: &[u16], _: Option<Button>) {}
    fn start_menu_open(&self) -> bool {
        self.sim.as_ref().map_or_else(real_start_menu_open, |s| s.start_menu_open())
    }
    // record-only on the real screen never reaches any window, so only the pretend desktop has administrator windows
    fn out_of_reach(&self) -> bool {
        self.sim.as_ref().is_some_and(|s| s.admin())
    }
    fn out_of_reach_at(&self, x: i32, y: i32) -> bool {
        self.sim.as_ref().is_some_and(|s| s.admin_at(x, y))
    }
    fn finished(&mut self, a: &Action) {
        if let Some(s) = &self.sim {
            s.apply(a);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn elevation_of_known_processes() {
        assert_eq!(process_elevated(std::process::id()), we_are_elevated());
        // pid 4 is the Windows kernel, always out of reach for a normal program
        assert!(process_elevated(4) || we_are_elevated());
    }

    #[test]
    fn absolute_coordinates_hit_the_same_pixel() {
        // Windows maps back with v * size / 65536
        for (origin, size) in [(0, 1920), (0, 3840), (-1920, 4480), (0, 1080)] {
            for v in [origin, origin + 1, origin + size / 3, origin + size - 1] {
                let back = origin + (normalized(v, origin, size) as i64 * size as i64 / 65536) as i32;
                assert_eq!(back, v, "origin {origin} size {size}");
            }
        }
    }
}
