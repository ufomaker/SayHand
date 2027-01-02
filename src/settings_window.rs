//! The settings window: an ordinary window of Windows, and in it the page assets/settings.html, shown by WebView2. The page is part of the
//! program, so it opens without the network. Everything here lives on a thread of its own that ends with the window, and with it goes all the
//! memory the page needed. The advanced settings have a second window of the same kind, which shows another part of the same page.
//! The library for WebView2 uses an older version of the windows crate. Only this file knows both.
use crate::accounts::{Side, Who};
use crate::app::App;
use crate::audio::{self, AudioEv, Source};
use crate::auth::Auth;
use crate::overlay::scaling;
use crate::ui::t;
use crate::{chatgpt, hearing, keys, latency, level_meter, offers, probe, prompts, tray};
use anyhow::{Context, Result, anyhow};
use base64::Engine;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::task::AbortHandle;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{CoTaskMemPWSTR, CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler, NavigationStartingEventHandler, NewWindowRequestedEventHandler, ProcessFailedEventHandler, WebMessageReceivedEventHandler, take_pwstr};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{ClientToScreen, CreateSolidBrush, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, w};
use windows62::Win32::Foundation::{E_POINTER, HWND as OldHwnd, RECT as OldRect};
use windows62::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows62::core::{Interface, PCWSTR as OldPcwstr, PWSTR as OldPwstr};

/// Inside, in pixels at 100 % scaling and with text of the usual size.
const SIZE: (f32, f32) = (440.0, 672.0);
const SIZE_ADVANCED: (f32, f32) = (920.0, 460.0);
/// Where the ball is on the last page of the first steps: its middle, and how wide its picture is. The same numbers stand in the page.
const BALL: ((f32, f32), f32) = ((220.0, 226.0), 264.0);
/// Colors as Windows wants them: blue, green, red.
const PAGE: u32 = 0xFFFFFF;
const TITLE: u32 = 0x716764;

/// Something for the page has arrived from another thread.
const NEWS: u32 = WM_APP + 1;
/// A key was pressed while the user is looking for one to hold; and somebody wants to see another page.
const GRABBED: u32 = WM_APP + 2;
const GO: u32 = WM_APP + 3;
/// If the page is not there by then, the window is shown without it.
const LATE: usize = 1;
const LATE_MS: u32 = 1500;
/// If the page is still not there after this time, it is loaded once more, each time with twice the patience. After that it is not going to come.
const AGAIN: usize = 2;
const AGAIN_MS: u32 = 4000;
const LOADS: u32 = 3;
/// Before the window goes, the page keeps what is being written in it. If it does not say within this time that it has, the window goes anyway.
const LEAVING: usize = 3;
const LEAVING_MS: u32 = 500;
/// What drew the page has ended.
const LOST: u32 = WM_APP + 4;
/// Something the page shows has turned out differently while it is open.
const ANEW: u32 = WM_APP + 5;
/// The page is ready to go.
const LEFT: u32 = WM_APP + 6;

const HTML: &str = include_str!("../assets/settings.html");

/// Which of the two windows.
#[derive(Clone, Copy, PartialEq)]
enum Which {
    First,
    Advanced,
}

/// The two of them; 0: it is not open, -1: it is just being made.
static OPEN: [AtomicIsize; 2] = [const { AtomicIsize::new(0) }; 2];

/// The page that is wanted in the first one: "work", "hear", "speak", or "" for the first page.
static WANTED: Mutex<&str> = Mutex::new("");

impl Which {
    const BOTH: [Self; 2] = [Self::First, Self::Advanced];

    fn size(self) -> (f32, f32) {
        if self == Self::First { SIZE } else { SIZE_ADVANCED }
    }

    fn title(self) -> &'static str {
        if self == Self::First { "SayHand" } else { t("进阶设置", "Advanced") }
    }

    fn there(self) -> &'static AtomicIsize {
        &OPEN[self as usize]
    }

    /// Tell it something, if it is open.
    fn tell(self, what: u32) {
        let h = self.there().load(Ordering::SeqCst);
        if h > 0 {
            let _ = unsafe { PostMessageW(Some(HWND(h as *mut _)), what, WPARAM(0), LPARAM(0)) };
        }
    }

    /// Show it, or bring it to the front.
    fn open(self, app: Arc<App>) {
        match self.there().compare_exchange(0, -1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => drop(std::thread::spawn(move || {
                let end = serve(self, app.clone());
                self.there().store(0, Ordering::SeqCst);
                if self == Self::First {
                    // whoever closes it in the middle of the first steps is through with them, too
                    app.guided(None);
                    app.greet();
                }
                if let Err(e) = end {
                    complain(&format!("{e:#}"));
                }
            })),
            Err(-1) => {}
            Err(h) => unsafe {
                let _ = ShowWindow(HWND(h as *mut _), SW_RESTORE);
                let _ = SetForegroundWindow(HWND(h as *mut _));
            },
        }
    }
}

/// The first one is.
pub fn is_open() -> bool {
    Which::First.there().load(Ordering::SeqCst) != 0
}

/// Show the first one, or bring it to the front.
pub fn open(app: Arc<App>, page: &'static str) {
    *WANTED.lock().unwrap() = page;
    crate::fast::settings_opened();
    Which::First.open(app);
    Which::First.tell(GO);
}

pub fn close() {
    Which::BOTH.iter().for_each(|w| w.tell(WM_CLOSE));
}

pub fn complain(what: &str) {
    unsafe { MessageBoxW(None, &HSTRING::from(what), w!("SayHand"), MB_OK | MB_ICONERROR) };
}

/// Where it is written what is sent to whom, in Chinese and in English. The Chinese heading is "隐私".
const PRIVACY: [&str; 2] = ["https://github.com/Lenfaa/SayHand/blob/main/README.md#%E9%9A%90%E7%A7%81", "https://github.com/Lenfaa/SayHand/blob/main/README.en.md#privacy"];

/// Opens in the browser of the user. The page only names what it wants, it cannot name an address.
pub fn show(what: &str) {
    let url = match what {
        "privacy" => t(PRIVACY[0], PRIVACY[1]),
        "key-deepseek" => "https://platform.deepseek.com/api_keys",
        "key-api" => "https://platform.openai.com/api-keys",
        "pay-deepseek" => "https://platform.deepseek.com/top_up",
        "pay-api" => "https://platform.openai.com/settings/organization/billing/overview",
        "usage" => chatgpt::USAGE,
        "release" => crate::newest::LATEST,
        "webview2" => "https://developer.microsoft.com/microsoft-edge/webview2/",
        _ => return,
    };
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL) };
}

/// What the page shows is not true any more, wherever it is open.
pub fn refresh() {
    Which::BOTH.iter().for_each(|w| w.tell(ANEW));
}

/// The text on the clipboard, as far as it can be a key.
fn clipboard(h: HWND) -> Option<String> {
    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        OpenClipboard(Some(h)).ok()?;
        let read = || {
            let data = HGLOBAL(GetClipboardData(CF_UNICODETEXT).ok()?.0);
            let p = GlobalLock(data).cast::<u16>();
            if p.is_null() {
                return None;
            }
            let n = (0..4096).take_while(|i| *p.add(*i) != 0).count();
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            let _ = GlobalUnlock(data);
            Some(s.trim().to_string())
        };
        let s = read();
        let _ = CloseClipboard();
        s
    }
}

/// Puts a text on the clipboard.
fn copy(h: HWND, text: &str) -> windows::core::Result<()> {
    const CF_UNICODETEXT: u32 = 13;
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    unsafe {
        OpenClipboard(Some(h))?;
        let put = || {
            EmptyClipboard()?;
            // it belongs to Windows from then on
            let data = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2)?;
            let p = GlobalLock(data).cast::<u16>();
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                let _ = GlobalUnlock(data);
            }
            SetClipboardData(CF_UNICODETEXT, Some(HANDLE(data.0))).map(drop)
        };
        let done = put();
        let _ = CloseClipboard();
        done
    }
}

/// What the user gives to an AI that is to change the settings that are not in this window.
fn for_an_agent(folder: &std::path::Path) -> String {
    let (guide, settings) = (folder.join(t(prompts::GUIDES[0].0, prompts::GUIDES[1].0)), folder.join(prompts::SETTINGS));
    let (guide, settings) = (guide.display(), settings.display());
    t(
        format!("请帮我调整 SayHand 的设置。\n先读设置说明：{guide}\n再改设置文件：{settings}\n先问我想要什么效果，只改需要改的行，改完告诉我改了什么。保存后 SayHand 会自己重新读取。"),
        format!("Please help me adjust the settings of SayHand.\nRead the guide first: {guide}\nThen edit the settings file: {settings}\nAsk me what I want to achieve, change only the lines that need it, and tell me what you changed. SayHand reads the file again by itself once it is saved."),
    )
}

// ---- the key to hold ----

/// The user presses the key they want to hold from now on. No other program sees any of it.
#[derive(Clone, Copy, Default)]
struct Grab {
    window: isize,
    /// The modifiers that are down, those that were down together since the first of them, and the last one.
    held: u8,
    most: u8,
    last: u16,
}

impl Grab {
    /// Some: this is it, with the modifiers that go with it. Modifiers count when the first of them is let go.
    fn on(&mut self, vk: u16, down: bool) -> Option<(u16, u8)> {
        let m = keys::modifier(vk);
        if m == 0 {
            self.most = 0;
            return down.then_some((vk, self.held));
        }
        if down {
            (self.held, self.most, self.last) = (self.held | m, self.most | m, vk);
            return None;
        }
        self.held &= !m;
        Some((self.last, std::mem::take(&mut self.most))).filter(|x| x.1 != 0)
    }
}

thread_local! {
    static GRAB: Cell<Option<Grab>> = const { Cell::new(None) };
}

/// True: it was for us.
fn grabbed(vk: u16, down: bool) -> bool {
    let Some(mut g) = GRAB.get() else { return false };
    if let Some((vk, mods)) = g.on(vk, down) {
        let _ = unsafe { PostMessageW(Some(HWND(g.window as *mut _)), GRABBED, WPARAM(vk as usize), LPARAM(mods as isize)) };
    }
    GRAB.set(Some(g));
    true
}

unsafe extern "system" fn on_key(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        let k = unsafe { &*(l.0 as *const KBDLLHOOKSTRUCT) };
        if grabbed(k.vkCode as u16, matches!(w.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN)) {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

unsafe extern "system" fn on_mouse(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 && matches!(w.0 as u32, WM_XBUTTONDOWN | WM_XBUTTONUP) {
        let k = unsafe { &*(l.0 as *const MSLLHOOKSTRUCT) };
        let vk = if k.mouseData >> 16 == 1 { keys::MOUSE4 } else { keys::MOUSE5 };
        if grabbed(vk, w.0 as u32 == WM_XBUTTONDOWN) {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, w, l) }
}

/// The newest hook is asked first, so the one that waits for the present key hears nothing of it. Gone when this is dropped.
struct Hooks([HHOOK; 2]);

impl Hooks {
    fn new(window: HWND) -> Result<Self> {
        unsafe {
            let module = GetModuleHandleW(None)?;
            let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), Some(module.into()), 0)?;
            let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), Some(module.into()), 0).inspect_err(|_| drop(UnhookWindowsHookEx(keyboard)))?;
            GRAB.set(Some(Grab { window: window.0 as isize, ..Default::default() }));
            Ok(Self([keyboard, mouse]))
        }
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        GRAB.set(None);
        self.0.iter().for_each(|h| drop(unsafe { UnhookWindowsHookEx(*h) }));
    }
}

// ---- the microphone ----

/// A microphone whose loudness the page shows. Nothing of it is kept or sent anywhere.
struct Ear(Arc<AtomicBool>);

impl Drop for Ear {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// How far the bars go for a sound that is so loud, 0 to 1: a quiet room shows nothing.
fn loud(peak: f32) -> f32 {
    ((level_meter::db(peak) as f32 + 55.0) / 45.0).clamp(0.0, 1.0)
}

/// Something for the window from another thread.
enum News {
    Say(Value),
    /// The microphones there are.
    Mics(Vec<String>),
}

/// Something that takes a while. When nobody keeps this any more, it is given up.
struct Doing(AbortHandle);

impl Drop for Doing {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Window {
    which: Which,
    app: Arc<App>,
    hwnd: HWND,
    controller: ICoreWebView2Controller,
    web: ICoreWebView2,
    news: (Sender<News>, Receiver<News>),
    /// None: they are still being looked for. The page comes without them at first.
    mics: Option<Vec<String>>,
    /// The page is there.
    ready: bool,
    /// How often it was loaded.
    loads: u32,
    ear: Option<Ear>,
    hooks: Option<Hooks>,
    /// The user is signing in, or a service of theirs is being tried. Whoever goes somewhere else does not want it any more.
    doing: Option<Doing>,
    /// A service of theirs is being asked which models it has.
    asking: Option<Doing>,
    /// It is being tried how long the models take, each by its `Side`.
    timing: [Option<Doing>; 2],
}

thread_local! {
    /// The next page that is asked for is our own.
    static OURS: Cell<bool> = const { Cell::new(false) };
    static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
}

impl Window {
    fn say(&self, v: &Value) {
        let text = CoTaskMemPWSTR::from(v.to_string().as_str());
        let _ = unsafe { self.web.PostWebMessageAsJson(*text.as_ref().as_pcwstr()) };
    }

    fn state(&self) {
        if self.ready {
            let mut state = state_of(&self.app, self.mics.as_deref().unwrap_or_default());
            state["talk"]["looking"] = json!(self.mics.is_none());
            if self.which == Which::Advanced {
                state["advanced"] = self.app.accounts().advanced();
                // the language may be another one now
                let _ = unsafe { SetWindowTextW(self.hwnd, &HSTRING::from(self.which.title())) };
            }
            self.say(&json!({"say": "state", "state": state}));
        }
    }

    /// Something is different from now on, here and in the other window.
    fn changed(&self) {
        self.state();
        Which::BOTH.iter().filter(|w| **w != self.which).for_each(|w| w.tell(ANEW));
    }

    /// Load the page, and look later whether it has come.
    fn load(&mut self) -> Result<()> {
        self.ready = false;
        self.loads += 1;
        let html = CoTaskMemPWSTR::from(with_pictures(HTML).as_str());
        OURS.set(true);
        unsafe {
            SetTimer(Some(self.hwnd), AGAIN, AGAIN_MS << (self.loads - 1), None);
            Ok(self.web.NavigateToString(*html.as_ref().as_pcwstr())?)
        }
    }

    /// An empty window is of no use to anybody: try again, and in the end say so instead.
    fn load_again(&mut self) {
        if self.loads >= LOADS || self.load().is_err() {
            self.loads = LOADS + 1;
            let _ = unsafe { PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
    }

    /// For other threads to tell the window something.
    fn teller(&self) -> impl Fn(News) + Clone + Send + 'static {
        let (tx, h) = (self.news.0.clone(), self.hwnd.0 as isize);
        move |n| {
            if tx.send(n).is_ok() {
                let _ = unsafe { PostMessageW(Some(HWND(h as *mut _)), NEWS, WPARAM(0), LPARAM(0)) };
            }
        }
    }

    /// Which microphones there are takes a moment to find out.
    fn look_for_mics(&self) {
        let tell = self.teller();
        std::thread::spawn(move || tell(News::Mics(names(audio::mics().into_iter().map(|m| m.1.name)))));
    }

    /// From now on the page is told how loud it is.
    fn hear(&mut self) {
        let (to, mut sound) = unbounded_channel();
        self.app.runtime.spawn(async move { while sound.recv().await.is_some() {} });
        self.listen(to);
    }

    /// The same, and `to` gets every sound. The microphone is closed when nobody is there any more to get them.
    fn listen(&mut self, to: UnboundedSender<Vec<i16>>) {
        let (tell, over) = (self.teller(), Arc::new(AtomicBool::new(false)));
        self.ear = Some(Ear(over.clone()));
        let mic = self.app.accounts().microphone();
        // opening it takes a moment, and it lives as long as this thread
        std::thread::spawn(move || {
            let level = move |e| {
                if let AudioEv::Level(l) = e {
                    tell(News::Say(json!({"say": "level", "v": loud(l)})));
                }
            };
            let Ok(_open) = audio::start(&Source::Mic(mic), to.clone(), level) else { return };
            while !over.load(Ordering::Relaxed) && !to.is_closed() {
                std::thread::sleep(Duration::from_millis(40));
            }
        });
    }

    /// See how long the model on this side takes at the moment.
    fn time(&mut self, side: Side) -> Doing {
        let cfg = self.app.accounts().in_use();
        let now = move |step: &str, times: Value, why: &str| json!({"say": "time", "side": side.name(), "step": step, "times": times, "why": why});
        let end = move |r: Result<Value, String>| match r {
            Ok(times) => now("done", times, ""),
            Err(why) => now("failed", Value::Null, &why),
        };
        match side {
            Side::Work => self.later(async move { end(latency::work(&cfg).await) }),
            Side::Hear => {
                let ((to, sound), tell) = (unbounded_channel(), self.teller());
                self.listen(to);
                self.later(async move { end(latency::hear(&cfg, sound, |step| tell(News::Say(now(step, Value::Null, "")))).await) })
            }
        }
    }

    /// The user has pressed something while looking for a key to hold.
    fn pressed(&mut self, vk: u16, mods: u8) {
        if self.hooks.is_none() {
            return;
        }
        let name = keys::name_of(vk, mods);
        if name.is_some() || vk == keys::ESC {
            self.hooks = None;
        }
        self.say(&match name {
            Some(key) => json!({"say": "key", "name": keys::pretty(&key), "key": key}),
            None if vk == keys::ESC => json!({"say": "key", "stop": true}),
            None => json!({"say": "key"}),
        });
    }

    /// The first steps are done: the ball leaves the window for its place at the top of the screen.
    fn finish(&self) {
        let mut r = RECT::default();
        let mut corner = POINT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
            let _ = ClientToScreen(self.hwnd, &mut corner);
        }
        let k = r.right as f32 / SIZE.0;
        self.app.guided(Some(((corner.x as f32 + BALL.0.0 * k, corner.y as f32 + BALL.0.1 * k), BALL.1 * k)));
    }

    /// Do something that takes a while; what comes of it goes to the page, if anybody still wants it then.
    fn later(&self, f: impl Future<Output = Value> + Send + 'static) -> Doing {
        Doing(self.in_any_case(f))
    }

    /// The same, whatever happens to the window.
    fn in_any_case(&self, f: impl Future<Output = Value> + Send + 'static) -> AbortHandle {
        let tell = self.teller();
        self.app.runtime.spawn(async move { tell(News::Say(f.await)) }).abort_handle()
    }

    /// Something was pressed.
    fn on(&mut self, m: &Value) {
        let s = |k: &str| m[k].as_str().unwrap_or("");
        let (who, side) = (Who::named(s("who")), Side::named(s("side")));
        match s("do") {
            "ready" => {
                self.ready = true;
                let _ = unsafe { KillTimer(Some(self.hwnd), AGAIN) };
                self.state();
                let _ = self.fit(m["scale"].as_f64().unwrap_or(1.0));
                if self.which == Which::First {
                    let (tell, app) = (self.teller(), self.app.clone());
                    self.app.runtime.spawn(async move {
                        if called_anew(&app).await {
                            tell(News::Say(json!({"say": "full", "services": services(&app)})));
                        }
                    });
                }
            }
            // there is something to see now
            "drawn" => {
                self.appear();
                let _ = unsafe { SetForegroundWindow(self.hwnd) };
                self.focus();
            }
            "set" => {
                match self.app.accounts().set(s("id"), s("value")) {
                    Ok(()) => {
                        self.app.speak();
                        self.app.changed(false);
                    }
                    Err(e) => complain(&format!("{e:#}")),
                }
                if s("id") == "mic" && self.ear.is_some() {
                    self.hear();
                }
                self.changed();
            }
            "reset" => {
                match self.app.accounts().reset() {
                    Ok(()) => self.app.changed(false),
                    Err(e) => complain(&format!("{e:#}")),
                }
                self.changed();
            }
            "connect" => {
                let (Some(who), Some(side), app, key) = (who, side, self.app.clone(), s("key").to_string()) else { return };
                let mics = self.mics.clone().unwrap_or_default();
                self.in_any_case(async move {
                    let (all, first) = (app.accounts(), !app.accounts().ready());
                    match all.connect(side, who, &key).await {
                        Ok(()) => connected(&app, &mics, side, who, first),
                        Err(why) => json!({"say": "failed", "why": why}),
                    }
                });
            }
            "login" => {
                self.doing = None;
                let fresh = m["fresh"].as_bool().unwrap_or(false);
                let (app, mics) = (self.app.clone(), self.mics.clone().unwrap_or_default());
                self.doing = Some(self.later(async move {
                    let first = !app.accounts().ready();
                    let done = async {
                        let plan = chatgpt::login(fresh).await?;
                        if let Err(e) = plan.allowed().await {
                            // of no use here, so it does not stand there as if it were connected
                            let _ = chatgpt::logout().await;
                            return Err(e);
                        }
                        app.accounts().signed_in()
                    };
                    match done.await {
                        Ok(()) => connected(&app, &mics, Side::Work, Who::Plan, first),
                        Err(e) => {
                            let why = format!("{e:#}");
                            crate::say!("登录失败：{why}");
                            crate::log::sign_in_failed(std::path::Path::new(&app.accounts().in_use().log.dir), &why);
                            json!({"say": "failed", "why": why_not(&why), "cure": if other_account(&why) { "other" } else { "again" }})
                        }
                    }
                }));
            }
            "cancel" => self.doing = None,
            "test" => {
                self.doing = None;
                let (Some(side), app, [id, url, key, model]) = (side, self.app.clone(), ["id", "url", "key", "model"].map(|k| s(k).to_string())) else { return };
                self.doing = Some(self.later(async move { tried(&app, side, &id, &url, &key, &model).await }));
            }
            "models" => {
                self.asking = None;
                let (Some(side), n, app, [id, url, key]) = (side, m["n"].clone(), self.app.clone(), ["id", "url", "key"].map(|k| s(k).to_string())) else { return };
                self.asking = Some(self.later(async move { json!({"say": "models", "n": n, "names": offered(&app, side, &id, &url, &key).await.into_iter().map(|o| [o.id, o.full]).collect::<Vec<_>>()}) }));
            }
            "use" => {
                let Some(side) = side else { return };
                let first = !self.app.accounts().ready();
                match self.app.accounts().enter(side, s("id"), s("name"), s("url"), s("key"), s("model")) {
                    Ok(id) => {
                        // only to be shown: it works without
                        if let Some(full) = m["full"].as_str() {
                            let _ = offers::keep(s("url"), s("model"), full);
                        }
                        let mut done = connected(&self.app, self.mics.as_deref().unwrap_or_default(), side, Who::Custom, first);
                        done["id"] = id.into();
                        self.say(&done);
                    }
                    Err(e) => self.say(&tested(false, &format!("{e:#}"), "")),
                }
            }
            // whoever is at work finishes with the one from before
            "pick" => {
                let Some(side) = side else { return };
                match self.app.accounts().pick(side, s("id")) {
                    Ok(()) => self.app.changed(false),
                    Err(e) => complain(&format!("{e:#}")),
                }
                self.changed();
            }
            "rename" => {
                if let Err(e) = self.app.accounts().rename(s("id"), s("name")) {
                    complain(&format!("{e:#}"));
                }
                self.changed();
            }
            // without its key nobody can go on with it, so if it is in use, it stops now
            "drop" => {
                match self.app.accounts().drop_service(s("id")) {
                    Ok(used) => self.app.changed(used),
                    Err(e) => complain(&format!("{e:#}")),
                }
                self.changed();
            }
            "cut" => {
                let (Some(who), app, mics) = (who, self.app.clone(), self.mics.clone().unwrap_or_default()) else { return };
                self.in_any_case(async move {
                    let _ = app.accounts().cut(who).await;
                    app.changed(true);
                    Which::Advanced.tell(ANEW);
                    json!({"say": "state", "state": state_of(&app, &mics)})
                });
            }
            "paste" => {
                if let Some(text) = clipboard(self.hwnd).filter(|t| !t.is_empty()) {
                    self.say(&json!({"say": "pasted", "text": text}));
                }
            }
            "open" => show(s("what")),
            "agent" => {
                if let Err(e) = copy(self.hwnd, &for_an_agent(&self.app.accounts().0.0)) {
                    complain(&e.message());
                }
            }
            // whoever is at work reads these again by itself
            "prefs" => {
                let all = |k: &str| Some(m[k].as_array()?.iter().filter_map(|l| l.as_str().map(String::from)).collect::<Vec<_>>());
                let done = self.app.accounts().set_preferences(all("was").as_deref(), &all("now").unwrap_or_default());
                if let Err(e) = &done {
                    complain(&format!("{e:#}"));
                }
                self.state();
                if done.is_err() {
                    self.say(&json!({"say": "unsaved"}));
                }
            }
            "forget" => {
                if let Err(e) = self.app.accounts().clear_history() {
                    complain(&format!("{e:#}"));
                }
                self.state();
            }
            "hear" => {
                self.ear = None;
                if m["on"] == true {
                    self.hear();
                    self.look_for_mics();
                }
            }
            "advanced" => Which::Advanced.open(self.app.clone()),
            "time" => {
                let Some(side) = side else { return };
                self.timing[side as usize] = None;
                if m["on"] == true {
                    self.timing[side as usize] = Some(self.time(side));
                }
            }
            "grab" => {
                self.hooks = None;
                if m["on"] == true {
                    match Hooks::new(self.hwnd) {
                        Ok(h) => self.hooks = Some(h),
                        Err(_) => self.say(&json!({"say": "key", "stop": true})),
                    }
                }
            }
            "finish" => {
                self.finish();
                let _ = unsafe { PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            }
            "close" => drop(unsafe { PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }),
            "left" => drop(unsafe { PostMessageW(Some(self.hwnd), LEFT, WPARAM(0), LPARAM(0)) }),
            _ => {}
        }
    }

    /// The page is made in a window that is not there yet, and so it stays hidden until it is told otherwise, even in a window that is there.
    fn appear(&self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), LATE);
            // the page first, so that there is something to see as soon as the window is there
            let _ = self.controller.SetIsVisible(true);
            let _ = ShowWindow(self.hwnd, SW_SHOW);
        }
    }

    fn focus(&self) {
        let _ = unsafe { self.controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) };
    }

    /// As large as the page wants to be. If that is too large for the display, the page has to do with less.
    fn fit(&self, wants: f64) -> Result<()> {
        unsafe {
            let mut w = RECT::default();
            GetWindowRect(self.hwnd, &mut w)?;
            let (on, k) = display(POINT { x: (w.left + w.right) / 2, y: (w.top + w.bottom) / 2 });
            let (r, page) = place(self.which.size(), on, k, wants as f32)?;
            if (page as f64) < wants {
                let (c, mut now) = (self.controller.cast::<ICoreWebView2Controller3>()?, 0.0);
                c.RasterizationScale(&mut now)?;
                c.SetShouldDetectMonitorScaleChanges(false)?;
                c.SetRasterizationScale(now * page as f64 / wants)?;
            }
            SetWindowPos(self.hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE)?;
        }
        // our own message about the new size came while we were busy here
        self.fill();
        Ok(())
    }

    fn fill(&self) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
            let _ = self.controller.SetBounds(OldRect { left: 0, top: 0, right: r.right, bottom: r.bottom });
        }
    }
}

/// They have signed in with one that is not the one of the last time, or that may not be used here: only another one helps.
fn other_account(why: &str) -> bool {
    ["另一个账号", "不支持在第三方程序中使用订阅"].iter().any(|w| why.contains(w))
}

/// What came of a try. `bad`: the line that is to blame, if it is one of them.
fn tested(ok: bool, text: &str, bad: &str) -> Value {
    json!({"say": "tested", "ok": ok, "text": text, "bad": bad})
}

/// The models a service of the user's own says it has. Empty: it does not say, or does not answer.
async fn offered(app: &App, side: Side, id: &str, url: &str, key: &str) -> Vec<offers::Offer> {
    let (Ok(key), Ok(http)) = (app.accounts().key_for(id, url, key), crate::vision::client()) else { return vec![] };
    let auth = key.map(Auth::Key);
    match side {
        Side::Work => probe::offers(&http, url, auth.as_ref()).await,
        Side::Hear => hearing::offers(&http, url, auth.as_ref()).await,
    }
}

/// Ask the services of the user's own what they call the models that are used there: the same id may be a newer version than the last time.
/// Those whose ids say everything are not asked again. Returns whether there is something new.
async fn called_anew(app: &App) -> bool {
    let Ok(http) = crate::vision::client() else { return false };
    let mut new = false;
    for x in services(app).as_array().into_iter().flatten() {
        let s = |k: &str| x[k].as_str().unwrap_or_default();
        let models: Vec<&str> = [s("work"), s("hear")].into_iter().filter(|m| !m.is_empty() && offers::kept(s("url"), m).is_none_or(|full| !full.is_empty())).collect();
        if models.is_empty() {
            continue;
        }
        let Ok(key) = app.accounts().key_for(s("id"), s("url"), "") else { continue };
        for o in offers::all(&http, s("url"), key.map(Auth::Key).as_ref()).await.iter().filter(|o| models.contains(&o.id.as_str())) {
            if offers::kept(s("url"), &o.id).as_ref() != Some(&o.full) {
                new |= offers::keep(s("url"), &o.id, &o.full).is_ok();
            }
        }
    }
    new
}

/// Try a service of the user's own: a few small questions, and what comes of them in one sentence.
async fn tried(app: &App, side: Side, id: &str, url: &str, key: &str, model: &str) -> Value {
    let key = match app.accounts().key_for(id, url, key) {
        Ok(k) => k,
        Err(why) => return tested(false, &why, "key"),
    };
    let auth = key.map(Auth::Key);
    let http = match crate::vision::client() {
        Ok(h) => h,
        Err(e) => return tested(false, &format!("{e:#}"), ""),
    };
    // kept as soon as it is known: whoever uses this address and this model later need not find out again
    let done = match side {
        Side::Work => probe::probe(&http, url, model, auth.as_ref(), |_| {}).await.map(|f| (f.text(), probe::keep(&f, url, model))),
        Side::Hear => hearing::probe(&http, url, model, auth.as_ref()).await.map(|h| (h.text(), hearing::keep(&h, url, model))),
    };
    match done {
        Ok((text, Ok(()))) => tested(true, &text, ""),
        Ok((_, Err(e))) => tested(false, &format!("{e:#}"), ""),
        Err(why) => tested(false, &why.text(), why.field()),
    }
}

/// Why a sign-in did not work, short enough for the one line there is for it. `why`: everything that is known about it.
fn why_not(why: &str) -> String {
    let known = [
        ("另一个账号", "这不是上次登录的账号。要换成它，请选择「换个账号」", "This is not the account you used last time. To change to it, use another account"),
        ("不支持在第三方程序中使用订阅", "这个账号或工作区不能在其他程序里使用订阅。\n可以找管理员开通，或者换个账号", "The plan of this account or workspace can’t be used in other apps.\nAsk its admin, or use another account"),
        ("等待登录超时", "等了太久没有登录，请再试一次", "It took too long, please try again"),
        ("授权被拒绝", "你在网页上没有同意授权", "Access was not allowed in the browser"),
        ("未授权使用订阅", "没有同意使用订阅，请重新登录并同意", "Please sign in again and allow the use of the plan"),
        ("unsupported_country", "OpenAI 不支持当前网络所在的地区", "OpenAI does not support the region you are in"),
        ("无法连接登录服务", "连不上登录服务，请检查网络或代理", "No connection, check the network or the proxy"),
        ("无法获取登录服务的公钥", "连不上登录服务，请检查网络或代理", "No connection, check the network or the proxy"),
        ("另一个进程占用", "另一个 SayHand 正在登录", "Another SayHand is signing in"),
        ("无法监听本地端口", "本机收不到登录结果，可能被安全软件拦住", "The result can’t be received, security software may block it"),
        ("无法写入", "登录信息无法保存到这台电脑", "The sign-in can’t be saved on this PC"),
        ("无法读取", "这台电脑上的登录信息无法读取", "The sign-in saved on this PC can’t be read"),
        ("登录结果", "登录结果没有通过检查，请再试一次", "The result could not be verified, please try again"),
        ("登录服务返回", "登录结果没有通过检查，请再试一次", "The result could not be verified, please try again"),
    ];
    if let Some(k) = known.iter().find(|k| why.contains(k.0)) {
        return t(k.1, k.2).into();
    }
    // a code tells those who help more than nothing
    let after = |what: &str| why.split_once(what).map(|(_, s)| s.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').take(26).collect::<String>()).filter(|s| !s.is_empty());
    match (after("HTTP "), after("登录失败：")) {
        (Some(code), _) | (_, Some(code)) => format!("{}{code}{}", t("OpenAI 没有接受登录（", "OpenAI refused the sign-in ("), t("）", ")")),
        _ => t("登录失败，请再试一次", "Sign-in failed, please try again").into(),
    }
}

/// Everything the page shows.
fn state_of(app: &App, mics: &[String]) -> Value {
    let mut s = app.accounts().state(mics);
    s["first"] = app.guiding().into();
    s["page"] = (*WANTED.lock().unwrap()).into();
    s["services"] = more(app, s["services"].take());
    s
}

fn services(app: &App) -> Value {
    more(app, app.accounts().state(&[])["services"].take())
}

/// What the page shows of the services besides what is in the settings.
fn more(app: &App, mut services: Value) -> Value {
    for x in services.as_array_mut().into_iter().flatten() {
        let full = |side: &str| offers::kept(x["url"].as_str().unwrap_or_default(), x[side].as_str().unwrap_or_default()).unwrap_or_default();
        let full = json!({"work": full("work"), "hear": full("hear")});
        x["after"] = app.accounts().after(x["id"].as_str().unwrap_or_default());
        x["full"] = full;
    }
    services
}

/// The same name twice is of no use: the settings know them by their names.
fn names(all: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for n in all {
        if !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

fn connected(app: &App, mics: &[String], side: Side, who: Who, first: bool) -> Value {
    if first {
        app.first_account();
    }
    app.changed(false);
    Which::Advanced.tell(ANEW);
    json!({"say": "connected", "side": side.name(), "who": who.name(), "state": state_of(app, mics)})
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // messages come in while the page is being told something, too
    let with = |f: &mut dyn FnMut(&mut Window)| {
        WINDOW.with(|x| {
            if let Ok(mut x) = x.try_borrow_mut()
                && let Some(x) = x.as_mut()
            {
                f(x);
            }
        })
    };
    // the page goes first, then the window it is in
    let go = || unsafe {
        let _ = ShowWindow(h, SW_HIDE);
        PostQuitMessage(0)
    };
    match m {
        NEWS => with(&mut |x| {
            while let Ok(n) = x.news.1.try_recv() {
                match n {
                    News::Say(v) => x.say(&v),
                    News::Mics(m) if x.mics.as_ref() == Some(&m) => {}
                    News::Mics(m) => {
                        x.mics = Some(m);
                        x.state();
                    }
                }
            }
        }),
        GRABBED => with(&mut |x| x.pressed(w.0 as u16, l.0 as u8)),
        GO => with(&mut |x| {
            let page = *WANTED.lock().unwrap();
            if x.ready && !page.is_empty() {
                x.say(&json!({"say": "go", "page": page}));
            }
        }),
        // they do something else now
        WM_ACTIVATE if w.0 & 0xFFFF == 0 => with(&mut |x| {
            if x.hooks.take().is_some() {
                x.say(&json!({"say": "key", "stop": true}));
            }
        }),
        WM_TIMER if w.0 == LATE => unsafe {
            let _ = KillTimer(Some(h), LATE);
            let _ = ShowWindow(h, SW_SHOW);
            with(&mut |x| x.appear());
        },
        WM_TIMER if w.0 == AGAIN => {
            let _ = unsafe { KillTimer(Some(h), AGAIN) };
            with(&mut |x| {
                if !x.ready {
                    x.load_again();
                }
            });
        }
        LOST => with(&mut |x| x.load_again()),
        ANEW => with(&mut |x| x.state()),
        WM_SIZE => with(&mut |x| x.fill()),
        WM_SETFOCUS => with(&mut |x| x.focus()),
        WM_MOVE => with(&mut |x| drop(unsafe { x.controller.NotifyParentWindowPositionChanged() })),
        WM_DPICHANGED => unsafe {
            let r = &*(l.0 as *const RECT);
            let _ = SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
        },
        WM_CLOSE => {
            let mut told = false;
            with(&mut |x| {
                told = x.ready;
                if told {
                    x.say(&json!({"say": "leave"}));
                }
            });
            if told { _ = unsafe { SetTimer(Some(h), LEAVING, LEAVING_MS, None) } } else { go() }
        }
        WM_TIMER if w.0 == LEAVING => go(),
        LEFT => go(),
        _ => return unsafe { DefWindowProcW(h, m, w, l) },
    }
    LRESULT(0)
}

const STYLE: WINDOW_STYLE = WINDOW_STYLE(WS_OVERLAPPED.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0);

/// Where the window goes, in the middle of this display, and how much larger than at 100 % its page can be. `k`: scaling of the display.
/// `page`: how much larger the page wants to be, for whoever has set larger text in Windows gets a larger page.
fn place(size: (f32, f32), on: RECT, k: f32, page: f32) -> Result<(RECT, f32)> {
    let mut rim = RECT::default();
    unsafe { AdjustWindowRectExForDpi(&mut rim, STYLE, false, WINDOW_EX_STYLE(0), (96.0 * k) as u32)? };
    let (rw, rh) = (rim.right - rim.left, rim.bottom - rim.top);
    let page = page.min((on.right - on.left - rw) as f32 / size.0).min((on.bottom - on.top - rh) as f32 / size.1);
    let (w, h) = ((size.0 * page).round() as i32 + rw, (size.1 * page).round() as i32 + rh);
    let (left, top) = ((on.left + on.right - w) / 2, (on.top + on.bottom - h) / 2);
    Ok((RECT { left, top, right: left + w, bottom: top + h }, page))
}

/// The display with this point on it, without the taskbar, and its scaling.
fn display(p: POINT) -> (RECT, f32) {
    let mut i = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = unsafe { GetMonitorInfoW(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), &mut i) };
    (i.rcWork, scaling((p.x, p.y)))
}

/// On the display with the mouse on it. Not shown yet.
fn frame(which: Which) -> Result<HWND> {
    unsafe {
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let (on, k) = display(p);
        let module = GetModuleHandleW(None)?;
        let class = w!("sayhand settings");
        // registering twice is harmless
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: module.into(),
            lpszClassName: class,
            hbrBackground: CreateSolidBrush(COLORREF(PAGE)),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: tray::icon(tray::COLORED, 0).unwrap_or_default(),
            ..Default::default()
        });
        let (r, _) = place(which.size(), on, k, k)?;
        let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), class, &HSTRING::from(which.title()), STYLE, r.left, r.top, r.right - r.left, r.bottom - r.top, None, None, Some(module.into()), None)?;
        // as white as the page. Windows 10 does not know these, and keeps its own colors
        for (what, color) in [(DWMWA_CAPTION_COLOR, PAGE), (DWMWA_TEXT_COLOR, TITLE), (DWMWA_BORDER_COLOR, 0xEAE7E6)] {
            let _ = DwmSetWindowAttribute(hwnd, what, (&raw const color).cast(), size_of::<u32>() as u32);
        }
        if let Some(i) = tray::icon(tray::COLORED, GetSystemMetrics(SM_CXSMICON)) {
            SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(i.0 as isize)));
        }
        Ok(hwnd)
    }
}

/// Ends when the user closes the window.
fn serve(which: Which, app: Arc<App>) -> Result<()> {
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let end = inside(which, app);
    unsafe { CoUninitialize() };
    end
}

fn inside(which: Which, app: Arc<App>) -> Result<()> {
    if available().is_none() {
        let sure = unsafe { MessageBoxW(None, t(w!("需要 Microsoft Edge WebView2"), w!("Microsoft Edge WebView2 is required")), w!("SayHand"), MB_OKCANCEL) };
        if sure == IDOK {
            show("webview2");
        }
        return Ok(());
    }
    let hwnd = frame(which)?;
    unsafe { SetTimer(Some(hwnd), LATE, LATE_MS, None) };
    let made = page(hwnd);
    let (controller, web) = match made {
        Ok(x) => x,
        Err(e) => {
            let _ = unsafe { DestroyWindow(hwnd) };
            return Err(e.context(t("无法打开设置窗口", "The settings window can’t be opened")));
        }
    };
    WINDOW.set(Some(Window { which, app, hwnd, controller: controller.clone(), web: web.clone(), news: channel(), mics: None, ready: false, loads: 0, ear: None, hooks: None, doing: None, asking: None, timing: [None, None] }));
    WINDOW.with_borrow(|x| {
        let x = x.as_ref().expect("just set");
        x.look_for_mics();
        x.fill();
        // it took so long that the window is there already
        if unsafe { IsWindowVisible(hwnd) }.as_bool() {
            x.appear();
        }
    });
    which.there().store(hwnd.0 as isize, Ordering::SeqCst);
    // if that fails, it is tried again like a page that does not come
    WINDOW.with_borrow_mut(|x| drop(x.as_mut().expect("just set").load()));
    unsafe {
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        // the processes behind the page end with this
        let _ = controller.Close();
    }
    let never = WINDOW.take().is_some_and(|w| w.loads > LOADS);
    let _ = unsafe { DestroyWindow(hwnd) };
    if never {
        return Err(anyhow!(t("无法打开设置窗口", "The settings window can’t be opened")));
    }
    Ok(())
}

fn with_pictures(html: &str) -> String {
    let uri = |png: &[u8]| format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png));
    html.replace("{{ball}}", &uri(include_bytes!("../assets/ball.png"))).replace("{{pen}}", &uri(include_bytes!("../assets/pen.png"))).replace("{{light}}", &uri(include_bytes!("../assets/light.png")))
}

/// The version of WebView2 on this machine. Windows 11 has it from the beginning.
fn available() -> Option<String> {
    let mut v = OldPwstr::null();
    unsafe { GetAvailableCoreWebView2BrowserVersionString(OldPcwstr::null(), &mut v) }.ok()?;
    Some(take_pwstr(v)).filter(|v| !v.is_empty())
}

/// The empty page in this window.
fn page(hwnd: HWND) -> Result<(ICoreWebView2Controller, ICoreWebView2)> {
    let parent = OldHwnd(hwnd.0);
    let folder = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA?")?;
    let folder = CoTaskMemPWSTR::from(std::path::Path::new(&folder).join("SayHand").join("window").to_string_lossy().as_ref());
    let (tx, rx) = channel();
    CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
        Box::new(move |done| unsafe {
            CreateCoreWebView2EnvironmentWithOptions(OldPcwstr::null(), *folder.as_ref().as_pcwstr(), None, &done).map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |code, env| {
            code?;
            let _ = tx.send(env.ok_or_else(|| windows62::core::Error::from(E_POINTER)));
            Ok(())
        }),
    )
    .map_err(|e| anyhow!("{e}"))?;
    let env: ICoreWebView2Environment = rx.recv()??;
    let (tx, rx) = channel();
    CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
        Box::new(move |done| unsafe {
            // nothing of what is typed here is remembered by the browser
            let env = env.cast::<ICoreWebView2Environment10>().map_err(webview2_com::Error::WindowsError)?;
            let options = env.CreateCoreWebView2ControllerOptions().map_err(webview2_com::Error::WindowsError)?;
            options.SetIsInPrivateModeEnabled(true).map_err(webview2_com::Error::WindowsError)?;
            env.CreateCoreWebView2ControllerWithOptions(parent, &options, &done).map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |code, c| {
            code?;
            let _ = tx.send(c.ok_or_else(|| windows62::core::Error::from(E_POINTER)));
            Ok(())
        }),
    )
    .map_err(|e| anyhow!("{e}"))?;
    let controller: ICoreWebView2Controller = rx.recv()??;
    unsafe {
        let web = controller.CoreWebView2()?;
        if let Ok(c) = controller.cast::<ICoreWebView2Controller2>() {
            c.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: 255, G: 255, B: 255 })?;
        }
        // nothing in it reminds of a browser
        let s = web.Settings()?;
        s.SetAreDefaultContextMenusEnabled(false)?;
        s.SetAreDevToolsEnabled(false)?;
        s.SetIsZoomControlEnabled(false)?;
        s.SetIsStatusBarEnabled(false)?;
        if let Ok(s) = s.cast::<ICoreWebView2Settings3>() {
            s.SetAreBrowserAcceleratorKeysEnabled(false)?;
        }
        if let Ok(s) = s.cast::<ICoreWebView2Settings4>() {
            s.SetIsPasswordAutosaveEnabled(false)?;
            s.SetIsGeneralAutofillEnabled(false)?;
        }
        let mut token = 0;
        web.add_WebMessageReceived(
            &WebMessageReceivedEventHandler::create(Box::new(|_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut text = OldPwstr::null();
                args.WebMessageAsJson(&mut text)?;
                if let Ok(v) = serde_json::from_str::<Value>(&take_pwstr(text)) {
                    WINDOW.with(|x| {
                        if let Ok(mut x) = x.try_borrow_mut()
                            && let Some(x) = x.as_mut()
                        {
                            x.on(&v);
                        }
                    });
                }
                Ok(())
            })),
            &mut token,
        )?;
        // our own page is the only one that is ever shown
        web.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                if !OURS.take() && let Some(args) = args {
                    args.SetCancel(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        web.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED;
                if let Some(args) = args {
                    args.ProcessFailedKind(&mut kind)?;
                }
                // the others come back by themselves
                if [COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED, COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED].contains(&kind) {
                    let _ = PostMessageW(Some(hwnd), LOST, WPARAM(0), LPARAM(0));
                }
                Ok(())
            })),
            &mut token,
        )?;
        web.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(|_, args| match args {
                Some(args) => args.SetHandled(true),
                None => Ok(()),
            })),
            &mut token,
        )?;
        Ok((controller, web))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privacy_opens_the_text_in_the_language_of_the_user() {
        let read = |name: &str| std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(name)).unwrap().replace("\r\n", "\n");
        for (url, name, end, heading) in [(PRIVACY[0], "README.md", "隐私", "## 隐私"), (PRIVACY[1], "README.en.md", "privacy", "## Privacy")] {
            let url = reqwest::Url::parse(url).unwrap();
            assert_eq!(url.path(), format!("/Lenfaa/SayHand/blob/main/{name}"));
            // as a browser writes the heading into the address
            let mut same = url.clone();
            same.set_fragment(Some(end));
            assert_eq!(url, same);
            assert!(read(name).contains(&format!("\n{heading}\n")), "{name}");
        }
    }

    #[test]
    fn it_says_why_a_sign_in_did_not_work() {
        for (why, said) in [
            ("登录的是另一个账号，原登录保持不变。更换账号请运行 sayhand login --new", "这不是上次登录的账号。要换成它，请选择「换个账号」"),
            ("等待登录超时: deadline has elapsed", "等了太久没有登录，请再试一次"),
            ("授权被拒绝", "你在网页上没有同意授权"),
            ("无法连接登录服务: error sending request for url (https://auth.openai.com/)", "连不上登录服务，请检查网络或代理"),
            ("换取凭据失败：HTTP 403 Forbidden unsupported_country_region_territory", "OpenAI 不支持当前网络所在的地区"),
            ("换取凭据失败：HTTP 400 Bad Request invalid_grant", "OpenAI 没有接受登录（400）"),
            ("登录失败：server_error", "OpenAI 没有接受登录（server_error）"),
            ("登录结果校验失败: 签名无效", "登录结果没有通过检查，请再试一次"),
            ("缺少 USERPROFILE", "登录失败，请再试一次"),
        ] {
            assert_eq!(why_not(why), said);
        }
        assert!(other_account("登录的是另一个账号，原登录保持不变") && !other_account("授权被拒绝"));
    }

    #[test]
    fn the_page_needs_nothing_from_outside() {
        // how an address begins, in the field where the user writes one
        let page = with_pictures(HTML).replace("placeholder: \"https://\"", "");
        assert!(!page.contains("{{") && page.contains("default-src 'none'"));
        for outside in ["http://", "https://", "src=\"", "@import"] {
            assert!(!page.contains(outside), "{outside}");
        }
        // what fits into one call
        assert!(page.len() < 2_000_000);
    }

    #[test]
    fn the_window_is_as_large_as_its_page_and_stays_on_the_display() {
        let size = |r: RECT| (r.right - r.left, r.bottom - r.top);
        let on = RECT { left: 100, top: 0, right: 2660, bottom: 1392 };
        let (usual, _) = place(SIZE, on, 1.0, 1.0).unwrap();
        let (large, page) = place(SIZE, on, 1.0, 1.1).unwrap();
        assert_eq!((size(large).0 - size(usual).0, size(large).1 - size(usual).1, page), (44, 67, 1.1), "only the page grows, not the rim");
        assert!((usual.left + usual.right - 2760).abs() <= 1);
        // a small display, and text more than twice as large
        let on = RECT { left: 0, top: 0, right: 1366, bottom: 728 };
        let (r, page) = place(SIZE, on, 1.0, 2.25).unwrap();
        assert!(r.top >= 0 && r.bottom <= 728 && page > 0.95 && page < 1.1, "{r:?} {page}");
    }

    #[test]
    fn modifiers_count_when_they_are_let_go() {
        let press = |all: &[(u16, bool)]| {
            let mut g = Grab::default();
            all.iter().filter_map(|(k, down)| g.on(*k, *down)).map(|(k, m)| keys::name_of(k, m)).collect::<Vec<_>>()
        };
        let (ctrl, alt, right) = (0xA2, 0xA4, keys::RIGHT_CTRL);
        let name = |s: &str| vec![Some(s.to_string())];
        assert_eq!(press(&[(0x77, true), (0x77, false)]), name("f8"));
        assert_eq!(press(&[(ctrl, true), (ctrl, true), (alt, true), (ctrl, false), (alt, false)]), name("ctrl+alt"));
        assert_eq!(press(&[(right, true), (right, false)]), name("right_ctrl"));
        assert_eq!(press(&[(ctrl, true), (ctrl, false)]), [None], "one alone begins too many shortcuts");
        assert_eq!(press(&[(ctrl, true), (b'C' as u16, true), (b'C' as u16, false), (ctrl, false)]), [None], "and this is one");
    }

    #[test]
    fn the_same_microphone_is_there_once() {
        assert_eq!(names(["a", "b", "a"].map(String::from).into_iter()), ["a", "b"]);
        assert!(loud(0.0) == 0.0 && loud(0.0005) == 0.0 && loud(0.05) > 0.5 && loud(1.0) == 1.0);
    }

    /// The ball that leaves the window begins where the page has drawn it.
    #[test]
    fn the_page_and_the_window_agree_where_the_ball_is() {
        assert!(HTML.contains(&format!("ready: [{}, {}]", BALL.1, BALL.0.1)) && BALL.0.0 * 2.0 == SIZE.0);
    }

    #[test]
    fn everything_the_page_asks_for_is_understood() {
        let source = include_str!("settings_window.rs");
        for part in HTML.split("tell(\"").skip(1) {
            let name = part.split('"').next().unwrap();
            assert!(source.contains(&format!("\"{name}\" =>")), "{name}");
        }
    }
}
