//! The displays, which one is being looked at, and when to look at another one.
//! Only one display is captured and shown to the model at a time; it follows the window in front unless the model chose one itself.
use std::sync::{Arc, Mutex, RwLock};
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(windows)]
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
#[cfg(windows)]
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
#[cfg(windows)]
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetCursorPos, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible};
#[cfg(windows)]
use windows::core::BOOL;

/// One display, in physical pixels of the virtual desktop. The primary one starts at (0, 0); others may start at negative values.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Display {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    /// Windows scaling in percent.
    pub scale: u32,
    pub primary: bool,
}

impl Display {
    fn overlap(&self, r: (i32, i32, i32, i32)) -> i64 {
        let w = (r.2.min(self.x + self.w as i32) - r.0.max(self.x)).max(0) as i64;
        let h = (r.3.min(self.y + self.h as i32) - r.1.max(self.y)).max(0) as i64;
        w * h
    }
}

/// The primary display first, the others from left to right and top to bottom, so that numbers stay the same between runs.
pub fn sorted(mut v: Vec<Display>) -> Vec<Display> {
    v.sort_by_key(|d| (!d.primary, d.x, d.y));
    v
}

#[cfg(windows)]
unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
    let out = unsafe { &mut *(out.0 as *mut Vec<Display>) };
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    if unsafe { GetMonitorInfoW(m, &mut info) }.as_bool() {
        let r = info.rcMonitor;
        let (mut dx, mut dy) = (96, 96);
        let _ = unsafe { GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) };
        out.push(Display {
            x: r.left,
            y: r.top,
            w: (r.right - r.left) as u32,
            h: (r.bottom - r.top) as u32,
            scale: dx * 100 / 96,
            primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
        });
    }
    true.into()
}

#[cfg(windows)]
pub fn list() -> Vec<Display> {
    let mut v: Vec<Display> = vec![];
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&raw mut v as isize)) };
    sorted(v)
}

#[cfg(target_os = "macos")]
pub fn list() -> Vec<Display> {
    crate::macos::displays::list()
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn list() -> Vec<Display> {
    vec![]
}

/// Windows that belong to no display in particular: the desktop itself and the taskbars.
pub fn spans_all(class: &str) -> bool {
    matches!(class, "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd")
}

/// The display that holds most of the window. One that covers all of them, like the veil while a part of the screen is being cut out, is on none in particular.
pub fn holding(displays: &[Display], r: (i32, i32, i32, i32)) -> Option<usize> {
    if displays.len() > 1 && displays.iter().all(|d| d.overlap(r) == d.w as i64 * d.h as i64) {
        return None;
    }
    let (i, d) = displays.iter().enumerate().max_by_key(|(_, d)| d.overlap(r))?;
    (d.overlap(r) > 0).then_some(i)
}

/// What is in front, and where the user is.
#[derive(Clone, Copy, Debug, Default)]
pub struct Front {
    /// 0: none at the moment, one goes and the next has not come yet.
    pub window: u64,
    /// The display it is on, if it is on one.
    pub on: Option<usize>,
    /// A window of this program that can be seen: the settings, or the field to type into.
    pub ours: bool,
    /// The display with the mouse on it.
    pub mouse: Option<usize>,
}

#[cfg(windows)]
pub fn front(displays: &[Display]) -> Front {
    unsafe {
        let h = GetForegroundWindow();
        let (mut p, mut process) = (POINT::default(), 0);
        let mouse = GetCursorPos(&mut p).ok().and_then(|_| holding(displays, (p.x, p.y, p.x + 1, p.y + 1)));
        GetWindowThreadProcessId(h, Some(&mut process));
        let ours = process == std::process::id() && IsWindowVisible(h).as_bool();
        let mut name = [0u16; 64];
        let n = GetClassNameW(h, &mut name) as usize;
        let mut r = RECT::default();
        let nowhere = h == HWND::default() || IsIconic(h).as_bool() || spans_all(&String::from_utf16_lossy(&name[..n])) || GetWindowRect(h, &mut r).is_err();
        Front { window: h.0 as u64, on: if nowhere { None } else { holding(displays, (r.left, r.top, r.right, r.bottom)) }, ours, mouse }
    }
}

#[cfg(target_os = "macos")]
pub fn front(displays: &[Display]) -> Front {
    crate::macos::displays::front(displays)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn front(_displays: &[Display]) -> Front {
    Front::default()
}

/// Left, top, right and bottom of what the taskbar takes of the display with this point. None if it hides itself, or if others keep a part
/// of that display free as well, so that nobody can tell which one it is.
#[cfg(windows)]
pub fn taskbar(at: (i32, i32)) -> Option<[i32; 4]> {
    let m = unsafe { MonitorFromPoint(POINT { x: at.0, y: at.1 }, MONITOR_DEFAULTTONULL) };
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let known = !m.is_invalid() && unsafe { GetMonitorInfoW(m, &mut info) }.as_bool();
    let of = |r: RECT| [r.left, r.top, r.right, r.bottom];
    known.then(|| taken(of(info.rcMonitor), of(info.rcWork))).flatten()
}

#[cfg(target_os = "macos")]
pub fn taskbar(at: (i32, i32)) -> Option<[i32; 4]> {
    crate::macos::displays::taskbar(at)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn taskbar(_at: (i32, i32)) -> Option<[i32; 4]> {
    None
}

/// The strip along one side that is left out of the part for windows.
#[cfg(any(windows, target_os = "macos", test))]
pub(crate) fn taken(all: [i32; 4], free: [i32; 4]) -> Option<[i32; 4]> {
    let mut sides = (0..4).filter(|&i| all[i] != free[i]);
    let (Some(i), None) = (sides.next(), sides.next()) else { return None };
    let mut strip = all;
    strip[(i + 2) % 4] = free[i];
    Some(strip)
}

/// On which side of an area a point lies. None: in it.
pub fn beside([x0, y0, x1, y1]: [i32; 4], (x, y): (i32, i32)) -> Option<&'static str> {
    [(y < y0, "above"), (y >= y1, "below"), (x < x0, "left of"), (x >= x1, "right of")].into_iter().find(|s| s.0).map(|s| s.1)
}

/// It has been closed, or is only hidden.
#[cfg(windows)]
fn closed(window: u64) -> bool {
    !unsafe { IsWindowVisible(HWND(window as *mut _)) }.as_bool()
}

#[cfg(target_os = "macos")]
fn closed(window: u64) -> bool {
    crate::macos::displays::window_closed(window)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn closed(_window: u64) -> bool {
    false
}

pub fn name_zh(displays: &[Display], i: usize) -> String {
    match (displays.len(), i) {
        (_, 0) => "主屏".into(),
        (2, 1) => "副屏".into(),
        _ => format!("第 {} 块屏", i + 1),
    }
}

fn side(d: &Display, of: &Display) -> &'static str {
    let (cx, cy) = (d.x + d.w as i32 / 2, d.y + d.h as i32 / 2);
    let (ox, oy) = (of.x + of.w as i32 / 2, of.y + of.h as i32 / 2);
    if (cx - ox).abs() >= (cy - oy).abs() {
        if cx < ox { "left of" } else { "right of" }
    } else if cy < oy {
        "above"
    } else {
        "below"
    }
}

/// One line for the model. Empty with a single display, so that nothing changes there.
/// `keys`: the display of the window that has the keyboard, if it is another one.
pub fn layout(displays: &[Display], now: usize, keys: Option<usize>) -> String {
    if displays.len() < 2 {
        return String::new();
    }
    let mut parts = vec![];
    for (i, d) in displays.iter().enumerate() {
        let mut s = format!("screen {} is {}x{}", i + 1, d.w, d.h);
        if d.primary {
            s += " (primary: taskbar with the start button, desktop icons)";
        } else {
            s += &format!(", {} screen 1", side(d, &displays[0]));
        }
        parts.push(s);
    }
    let keys = keys.map_or(String::new(), |k| format!(" The window in front is on screen {}, so keys and text go there and not to what you see: before you type anything here, click into the window you mean.", k + 1));
    format!(
        "Screens: {}. You see screen {}. Windows can open on any screen; if what you need is not on this one, call switch_display.{keys}",
        parts.join("; "),
        now + 1
    )
}

/// Which display is captured. Shared by the capture thread, the executor and the main loop.
pub struct View {
    displays: RwLock<Arc<Vec<Display>>>,
    want: AtomicUsize,
    /// The window in front and its display, as last seen.
    seen: Mutex<Option<(u64, Option<usize>)>>,
    /// Never followed: the console this program runs in.
    ignore: u64,
    after_ours: Mutex<AfterOurs>,
}

/// When a window of ours is closed, Windows puts the next one in front, on whatever display that is. The user has not chosen it.
#[derive(Default)]
struct AfterOurs {
    /// Our window, while it is in front.
    open: Option<u64>,
    /// The one that came by itself. It counts as soon as the mouse is on its display.
    came: Option<u64>,
}

impl View {
    pub fn new(displays: Vec<Display>, ignore: u64) -> Self {
        let displays = if displays.is_empty() { vec![Display { x: 0, y: 0, w: 1920, h: 1080, scale: 100, primary: true }] } else { displays };
        Self { displays: RwLock::new(Arc::new(displays)), want: AtomicUsize::new(0), seen: Mutex::new(None), ignore, after_ours: Mutex::default() }
    }

    /// Behind the interface it starts anew with every change of the settings, and their window may be closed by then: it begins where the mouse is.
    pub fn at_the_mouse(displays: Vec<Display>, now: Front) -> Self {
        let view = Self::new(displays, 0);
        if let Some(i) = now.mouse {
            view.switch(i);
        }
        view.after_ours.lock().unwrap().came = (!now.ours).then_some(now.window);
        view
    }

    pub fn displays(&self) -> Arc<Vec<Display>> {
        self.displays.read().unwrap().clone()
    }

    /// Display scaling, 1.0 at 100 %.
    pub fn scale(&self, i: usize) -> f32 {
        self.displays().get(i).map_or(1.0, |d| d.scale as f32 / 100.0)
    }

    /// The displays as they are now: plugged in or out, turned, moved, another resolution or scaling. True if anything is different.
    pub fn renew(&self, now: Vec<Display>) -> bool {
        let mut all = self.displays.write().unwrap();
        // none at all: they are switched off, and one will be back
        if now.is_empty() || **all == now {
            return false;
        }
        let old = all[self.want()];
        let to = holding(&now, (old.x, old.y, old.x + old.w as i32, old.y + old.h as i32)).unwrap_or(0);
        self.want.store(to, Ordering::Relaxed);
        *self.seen.lock().unwrap() = None;
        *all = Arc::new(now);
        true
    }

    pub fn want(&self) -> usize {
        self.want.load(Ordering::Relaxed)
    }

    /// Chosen on purpose: stays until another window comes to the front or the window moves.
    pub fn switch(&self, i: usize) -> bool {
        let all = self.displays.read().unwrap();
        if i >= all.len() {
            return false;
        }
        self.want.store(i, Ordering::Relaxed);
        true
    }

    /// Called often. Moves the view along with the window in front, unless that one is there only because one of ours was closed.
    pub fn look(&self) -> Option<usize> {
        self.see(front(&self.displays()), closed)
    }

    fn see(&self, now: Front, closed: impl Fn(u64) -> bool) -> Option<usize> {
        let mut a = self.after_ours.lock().unwrap();
        if now.ours {
            *a = AfterOurs { open: Some(now.window), came: None };
        } else if now.window != 0 {
            if let Some(w) = a.open.take() {
                a.came = closed(w).then_some(now.window);
            }
            if a.came == Some(now.window) && now.on != now.mouse {
                return None;
            }
            a.came = None;
        }
        self.follow(now.window, now.on)
    }

    /// The display of the window in front, if another one is looked at and that window is no news: somebody chose to look away from it. Whatever
    /// is typed goes there all the same.
    pub fn keys_elsewhere(&self, now: Front) -> Option<usize> {
        let known = *self.seen.lock().unwrap() == Some((now.window, now.on));
        let came = self.after_ours.lock().unwrap().came == Some(now.window);
        now.on.filter(|&d| (known || came) && d != self.want())
    }

    /// Moves the view when the window in front or its display changed.
    pub fn follow(&self, fg: u64, on: Option<usize>) -> Option<usize> {
        let all = self.displays.read().unwrap();
        let mut seen = self.seen.lock().unwrap();
        if *seen == Some((fg, on)) {
            return None;
        }
        *seen = Some((fg, on));
        let d = on.filter(|&d| fg != self.ignore && d < all.len() && d != self.want())?;
        self.want.store(d, Ordering::Relaxed);
        Some(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(x: i32, y: i32, w: u32, h: u32, scale: u32, primary: bool) -> Display {
        Display { x, y, w, h, scale, primary }
    }

    #[test]
    fn the_primary_comes_first_and_windows_belong_to_the_display_holding_most_of_them() {
        // a second display to the left and higher up, with another scaling
        let all = sorted(vec![d(-1920, -300, 1920, 1080, 100, false), d(0, 0, 2560, 1440, 150, true), d(2560, 0, 1280, 1024, 125, false)]);
        assert!(all[0].primary);
        assert_eq!((all[1].x, all[2].x), (-1920, 2560));
        assert_eq!(holding(&all, (-500, 100, 300, 600)), Some(1), "mostly on the left one");
        assert_eq!(holding(&all, (-100, 100, 900, 600)), Some(0));
        assert_eq!(holding(&all, (2600, 900, 2700, 1200)), Some(2));
        assert_eq!(holding(&all, (-5000, -5000, -4000, -4000)), None);
        assert_eq!(holding(&all, (-1920, -300, 3840, 1440)), None, "over all of them");
        assert_eq!(holding(&all[..1], (0, 0, 2560, 1440)), Some(0), "the only one there is");
        assert_eq!(name_zh(&all, 0), "主屏");
        assert_eq!(name_zh(&all, 2), "第 3 块屏");
        assert_eq!(name_zh(&all[..2], 1), "副屏");
    }

    #[test]
    fn the_taskbar_is_the_strip_that_windows_leave_free() {
        let all = [0, 0, 2560, 1440];
        let bar = taken(all, [0, 0, 2560, 1392]).unwrap();
        assert_eq!(bar, [0, 1392, 2560, 1440]);
        assert_eq!((beside(bar, (1280, 1381)), beside(bar, (1280, 1392)), beside(bar, (1280, 1416))), (Some("above"), None, None));
        let left = taken([-1920, 0, 0, 1080], [-1858, 0, 0, 1080]).unwrap();
        assert_eq!((left, beside(left, (-1800, 500))), ([-1920, 0, -1858, 1080], Some("right of")));
        assert_eq!(taken(all, [0, 40, 2560, 1440]), Some([0, 0, 2560, 40]));
        assert_eq!(taken(all, all), None, "it hides itself");
        assert_eq!(taken(all, [0, 30, 2560, 1392]), None, "something else keeps a side free as well");
    }

    #[test]
    fn the_model_hears_about_screens_only_when_there_are_several() {
        let one = [d(0, 0, 2560, 1440, 100, true)];
        assert_eq!(layout(&one, 0, None), "");
        let two = [d(0, 0, 2560, 1440, 100, true), d(2560, 249, 2560, 1440, 100, false)];
        assert!(layout(&two, 0, Some(1)).ends_with("The window in front is on screen 2, so keys and text go there and not to what you see: before you type anything here, click into the window you mean."));
        let l = layout(&two, 1, None);
        assert!(l.contains("screen 2 is 2560x1440, right of screen 1") && l.contains("You see screen 2"), "{l}");
        let above = [d(0, 0, 1920, 1080, 100, true), d(0, -1080, 1920, 1080, 100, false)];
        assert!(layout(&above, 0, None).contains("above screen 1"));
    }

    #[test]
    fn it_is_known_when_the_keyboard_is_elsewhere() {
        let view = View::new(vec![d(0, 0, 1920, 1080, 100, true), d(1920, 0, 1920, 1080, 100, false)], 0);
        let at = |window, on| Front { window, on, ..Default::default() };
        view.follow(7, Some(1));
        assert_eq!(view.keys_elsewhere(at(7, Some(1))), None, "it is looked at");
        view.switch(0);
        assert_eq!(view.keys_elsewhere(at(7, Some(1))), Some(1));
        assert_eq!(view.keys_elsewhere(at(8, Some(1))), None, "the view is about to follow this one");
        assert_eq!((view.keys_elsewhere(at(7, Some(0))), view.keys_elsewhere(at(7, None))), (None, None));
    }

    #[test]
    fn the_view_follows_new_windows_but_keeps_a_chosen_display() {
        let v = View::new(vec![d(0, 0, 100, 100, 100, true), d(100, 0, 100, 100, 100, false)], 99);
        assert_eq!(v.follow(99, Some(1)), None, "our own console is never followed");
        assert_eq!(v.follow(1, Some(0)), None, "already there");
        assert_eq!(v.follow(2, Some(1)), Some(1), "a new window on the other display");
        assert_eq!(v.want(), 1);
        assert!(v.switch(0));
        assert_eq!(v.follow(2, Some(1)), None, "the same window: the model's choice stays");
        assert_eq!(v.want(), 0);
        assert_eq!(v.follow(2, None), None, "the desktop or the taskbar say nothing");
        assert_eq!(v.follow(2, Some(1)), Some(1), "the window was moved");
        assert!(!v.switch(5));
        assert_eq!(View::new(vec![], 0).displays().len(), 1);
    }

    #[test]
    fn closing_a_window_of_ours_does_not_move_the_view() {
        const SETTINGS: u64 = 50;
        let two = || vec![d(0, 0, 100, 100, 100, true), d(100, 0, 100, 100, 100, false)];
        let front = |window, on, mouse| Front { window, on: Some(on), ours: window == SETTINGS, mouse: Some(mouse) };
        let (open, gone) = (|_: u64| false, |w: u64| w == SETTINGS);

        let v = View::new(two(), 0);
        assert_eq!(v.see(front(SETTINGS, 0, 0), open), None);
        // for a moment there is none in front, then Windows takes one on the other display
        assert_eq!(v.see(Front { mouse: Some(0), ..Default::default() }, gone), None);
        assert_eq!(v.see(front(2, 1, 0), gone), None, "nobody has chosen that window");
        assert_eq!((v.see(front(2, 1, 0), gone), v.want()), (None, 0));
        // it is in front already, so a click on it changes nothing more than where the mouse is
        assert_eq!(v.see(front(2, 1, 1), gone), Some(1), "the user has gone there");
        assert_eq!(v.see(front(3, 0, 1), gone), Some(0), "from then on as always, wherever the mouse is");

        // the settings stay open and another window comes to the front: opened by the model, or clicked on
        assert_eq!(v.see(front(SETTINGS, 0, 0), open), None);
        assert_eq!(v.see(front(2, 1, 0), open), Some(1));

        // one came by itself, and before the mouse gets there the next one is opened
        assert_eq!(v.see(front(SETTINGS, 0, 0), open), Some(0));
        assert_eq!(v.see(front(2, 1, 0), gone), None);
        assert_eq!(v.see(front(4, 1, 0), gone), Some(1));
    }

    #[test]
    fn after_a_change_of_the_settings_it_starts_where_the_mouse_is() {
        let two = || vec![d(0, 0, 100, 100, 100, true), d(100, 0, 100, 100, 100, false)];
        let shown = |_: u64| false;
        // the settings are closed already, and Windows has put a window on the other display in front
        let now = Front { window: 2, on: Some(1), ours: false, mouse: Some(0) };
        let v = View::at_the_mouse(two(), now);
        assert_eq!((v.see(now, shown), v.want()), (None, 0));
        assert_eq!(v.see(Front { mouse: Some(1), ..now }, shown), Some(1));
        // they are still open, on the second display: not back to the first one
        let now = Front { window: 50, on: Some(1), ours: true, mouse: Some(1) };
        let v = View::at_the_mouse(two(), now);
        assert_eq!((v.see(now, shown), v.want()), (None, 1));
        assert_eq!((v.see(Front { window: 3, on: Some(0), ours: false, mouse: Some(1) }, |w| w == 50), v.want()), (None, 1));
    }

    #[test]
    fn displays_may_come_go_and_change_while_it_runs() {
        let (main, side) = (d(0, 0, 2560, 1440, 100, true), d(-1920, 0, 1920, 1080, 125, false));
        let v = View::new(vec![main], 0);
        assert!(!v.renew(vec![main]) && !v.renew(vec![]), "nothing new, or all of them off for a moment");
        assert!(v.renew(vec![main, side]) && v.want() == 0 && v.switch(1));
        assert_eq!(v.scale(1), 1.25);
        // the one being looked at gets another resolution, then is turned upright, and stays the one
        assert!(v.renew(vec![main, d(-1280, 0, 1280, 720, 100, false)]) && v.want() == 1);
        assert!(v.renew(vec![main, d(-1080, 0, 1080, 1920, 100, false)]) && v.want() == 1);
        // it is unplugged: on to the one that is left, and the window in front counts anew
        assert_eq!(v.follow(7, Some(1)), None);
        assert!(v.renew(vec![main]) && v.want() == 0 && !v.switch(1));
        assert!(v.renew(vec![main, side]));
        assert_eq!(v.follow(7, Some(1)), Some(1), "plugged in again, with the same window on it");
    }

    #[test]
    fn real_displays_can_be_listed() {
        let all = list();
        assert!(!all.is_empty() && all[0].primary && (all[0].x, all[0].y) == (0, 0));
    }
}
