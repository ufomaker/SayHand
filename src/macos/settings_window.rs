//! macOS `WKWebView` settings window hosting `assets/settings.html` verbatim.

use crate::accounts::Who;
use crate::app::App;
use crate::audio::{self, AudioEv, Source};
use crate::macos::{bridge, keys as mac_keys, ui_bridge};
use crate::ui::t;
use crate::{chatgpt, keys, level_meter, prompts};
use base64::Engine;
use serde_json::{Value, json};
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SIZE: (f32, f32) = (440.0, 672.0);
const BALL: ((f32, f32), f32) = ((220.0, 226.0), 264.0);
const HTML: &str = include_str!("../../assets/settings.html");

static OPEN_HANDLE: Mutex<Option<usize>> = Mutex::new(None);
static WANTED: Mutex<&'static str> = Mutex::new("");

pub fn push_quota(snap: &crate::quota::Snapshot) {
    let g = OPEN_HANDLE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(p) = *g else { return };
    let msg = json!({"say": "quota", "quota": snap});
    if let Ok(c) = CString::new(msg.to_string()) {
        unsafe { ui_bridge::sh_settings_post_json(p as *mut c_void, c.as_ptr()) };
    }
}

pub fn is_open() -> bool {
    OPEN_HANDLE.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

pub fn complain(what: &str) {
    let c = CString::new(what.replace('\0', "")).unwrap_or_default();
    unsafe { ui_bridge::sh_ui_alert(c.as_ptr()) };
}

pub fn show(what: &str) {
    let url = match what {
        "privacy" => t(
            concat!("https://github.com/Lenfaa/sayhand", "/blob/main/README.zh-CN.md#%E9%9A%90%E7%A7%81"),
            concat!("https://github.com/Lenfaa/sayhand", "/blob/main/README.md#privacy"),
        ),
        "key-deepseek" => "https://platform.deepseek.com/api_keys",
        "key-api" => "https://platform.openai.com/api-keys",
        "pay-deepseek" => "https://platform.deepseek.com/top_up",
        "pay-api" => "https://platform.openai.com/settings/organization/billing/overview",
        "usage" => chatgpt::USAGE,
        "webview2" => "https://developer.apple.com/safari/",
        _ => return,
    };
    ui_bridge::open_url(url);
}

fn with_pictures(html: &str) -> String {
    let uri = |png: &[u8]| format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png));
    html.replace("{{ball}}", &uri(include_bytes!("../../assets/ball.png")))
        .replace("{{pen}}", &uri(include_bytes!("../../assets/pen.png")))
        .replace("{{light}}", &uri(include_bytes!("../../assets/light.png")))
}

fn for_an_agent(folder: &std::path::Path) -> String {
    let (guide, settings) = (folder.join(t(prompts::GUIDES[0].0, prompts::GUIDES[1].0)), folder.join(prompts::SETTINGS));
    let (guide, settings) = (guide.display(), settings.display());
    t(
        format!("请帮我调整 SayHand 的设置。\n先读设置说明：{guide}\n再改设置文件：{settings}\n先问我想要什么效果，只改需要改的行，改完告诉我改了什么。保存后 SayHand 会自己重新读取。"),
        format!("Please help me adjust the settings of SayHand.\nRead the guide first: {guide}\nThen edit the settings file: {settings}\nAsk me what I want to achieve, change only the lines that need it, and tell me what you changed. SayHand reads the file again by itself once it is saved."),
    )
}

#[derive(Clone, Copy, Default)]
struct Grab {
    held: u8,
    most: u8,
    last: u16,
}

impl Grab {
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

struct GrabHook {
    run_loop: usize,
    thread: Option<std::thread::JoinHandle<()>>,
}

struct GrabState {
    grab: Grab,
    on: Box<dyn Fn(u16, u8) + Send>,
}

extern "C" fn grab_event(ctx: *mut c_void, ev: *const bridge::ShEventData) -> bool {
    if ctx.is_null() || ev.is_null() {
        return false;
    }
    let st = unsafe { &mut *(ctx as *mut GrabState) };
    let ev = unsafe { *ev };
    match ev.kind {
        1 | 2 | 3 => {
            let Some(vk) = mac_keys::macos_to_vk(ev.keycode) else {
                return false;
            };
            let down = match ev.kind {
                1 => true,
                2 => false,
                _ => mac_keys::modifier_is_down(vk, ev.flags),
            };
            if let Some((k, m)) = st.grab.on(vk, down) {
                (st.on)(k, m);
            }
            true
        }
        _ => false,
    }
}

extern "C" fn grab_ready(ctx: *mut c_void, ok: bool, rl: usize, _err: *const c_char) {
    let tx = unsafe { &*(ctx as *const std::sync::mpsc::Sender<usize>) };
    let _ = tx.send(if ok { rl } else { 0 });
}

impl GrabHook {
    fn start(on: impl Fn(u16, u8) + Send + 'static) -> Option<Self> {
        let (tx, rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let mut st = GrabState { grab: Grab::default(), on: Box::new(on) };
            unsafe {
                bridge::sh_tap_run_on_current_thread(
                    grab_event,
                    (&raw mut st).cast(),
                    grab_ready,
                    (&raw const tx as *mut std::sync::mpsc::Sender<usize>).cast(),
                );
            }
        });
        match rx.recv().ok()? {
            0 => {
                let _ = thread.join();
                None
            }
            rl => Some(Self { run_loop: rl, thread: Some(thread) }),
        }
    }
}

impl Drop for GrabHook {
    fn drop(&mut self) {
        if self.run_loop != 0 {
            let rl = std::mem::take(&mut self.run_loop);
            unsafe { bridge::sh_tap_stop(rl) };
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Ear(Arc<AtomicBool>);
impl Drop for Ear {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

fn loud(peak: f32) -> f32 {
    ((level_meter::db(peak) as f32 + 55.0) / 45.0).clamp(0.0, 1.0)
}

fn names(all: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for n in all {
        if !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

fn s_of(who: Who) -> &'static str {
    match who {
        Who::DeepSeek => "deepseek",
        Who::Plan => "plan",
        Who::Api => "api",
    }
}

fn state_of(app: &App, mics: &[String]) -> Value {
    let mut s = app.accounts().state(mics);
    s["first"] = app.guiding().into();
    s["page"] = (*WANTED.lock().unwrap()).into();
    s
}

fn connected(app: &App, mics: &[String], who: &str, first: bool) -> Value {
    if first {
        app.first_account();
    }
    app.changed(false);
    json!({"say": "connected", "who": who, "state": state_of(app, mics)})
}

struct WinState {
    app: Arc<App>,
    ptr: Mutex<Option<usize>>,
    mics: Mutex<Option<Vec<String>>>,
    ready: AtomicBool,
    ear: Mutex<Option<Ear>>,
    grab: Mutex<Option<GrabHook>>,
    login: Mutex<Option<tokio::task::AbortHandle>>,
    op_lock: Mutex<()>,
}

impl WinState {
    fn spawn_op(self: &Arc<Self>, f: impl FnOnce(&Arc<Self>) + Send + 'static) {
        let st = self.clone();
        self.app.runtime.spawn_blocking(move || {
            let _guard = st.op_lock.lock().unwrap_or_else(|e| e.into_inner());
            f(&st);
        });
    }

    fn say(&self, v: &Value) {
        let g = self.ptr.lock().unwrap_or_else(|e| e.into_inner());
        let Some(p) = *g else { return };
        if let Ok(c) = CString::new(v.to_string()) {
            unsafe { ui_bridge::sh_settings_post_json(p as *mut c_void, c.as_ptr()) };
        }
    }

    fn send_state(&self) {
        if !self.ready.load(Ordering::Relaxed) {
            return;
        }
        if let Some(mics) = self.mics.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            self.say(&json!({"say": "state", "state": state_of(&self.app, mics)}));
        }
    }

    fn look_for_mics(self: &Arc<Self>) {
        let st = self.clone();
        std::thread::spawn(move || {
            let found = names(audio::mics().into_iter().map(|m| m.1.name));
            let changed = {
                let mut cur = st.mics.lock().unwrap();
                if cur.as_ref() == Some(&found) {
                    false
                } else {
                    *cur = Some(found);
                    true
                }
            };
            if changed {
                st.send_state();
            }
        });
    }

    fn hear(self: &Arc<Self>) {
        let over = Arc::new(AtomicBool::new(false));
        *self.ear.lock().unwrap() = Some(Ear(over.clone()));
        let mic = self.app.accounts().microphone();
        let st = self.clone();
        std::thread::spawn(move || {
            let (tx, mut sound) = tokio::sync::mpsc::unbounded_channel();
            let st2 = st.clone();
            let level = move |e| {
                if let AudioEv::Level(l) = e {
                    st2.say(&json!({"say": "level", "v": loud(l)}));
                }
            };
            let _open = audio::start(&Source::Mic(mic), tx, level);
            while !over.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(40));
                while sound.try_recv().is_ok() {}
            }
        });
    }

    fn on_grab(self: &Arc<Self>, vk: u16, mods: u8) {
        let name = keys::name_of(vk, mods);
        if name.is_some() || vk == keys::ESC {
            *self.grab.lock().unwrap() = None;
        }
        self.say(&match name {
            Some(key) => json!({"say": "key", "name": keys::pretty(&key), "key": key}),
            None if vk == keys::ESC => json!({"say": "key", "stop": true}),
            None => json!({"say": "key"}),
        });
    }

    fn later(self: &Arc<Self>, f: impl std::future::Future<Output = Value> + Send + 'static) -> tokio::task::AbortHandle {
        let st = self.clone();
        self.app.runtime.spawn(async move { st.say(&f.await) }).abort_handle()
    }

    fn finish(&self) {
        let (mut bx, mut by, mut bs) = (0.0f32, 0.0f32, 0.0f32);
        let ok = {
            let g = self.ptr.lock().unwrap_or_else(|e| e.into_inner());
            g.is_some_and(|p| unsafe {
                ui_bridge::sh_settings_ball_origin(p as *mut c_void, BALL.0.0, BALL.0.1, BALL.1, &mut bx, &mut by, &mut bs)
            })
        };
        let from = ok.then_some(((bx, by), bs));
        self.app.guided(from);
    }

    fn on(self: &Arc<Self>, m: &Value) {
        let s = |k: &str| m[k].as_str().unwrap_or("");
        let who = Who::named(s("who"));
        match s("do") {
            "ready" => {
                self.ready.store(true, Ordering::Relaxed);
                self.say(&json!({"say": "quota", "quota": self.app.quota.snapshot()}));
                // AppKit coordinates are already in logical points; do NOT multiply by devicePixelRatio.
                if let Some(p) = *self.ptr.lock().unwrap_or_else(|e| e.into_inner()) {
                    unsafe {
                        ui_bridge::sh_settings_fit(p as *mut c_void, SIZE.0, SIZE.1);
                        ui_bridge::sh_settings_focus(p as *mut c_void);
                    }
                }
                self.spawn_op(|st| st.send_state());
            }
            "set" => {
                let (id, value) = (s("id").to_string(), s("value").to_string());
                self.spawn_op(move |st| {
                    match st.app.accounts().set(&id, &value) {
                        Ok(()) => {
                            st.app.speak();
                            st.app.changed(false);
                        }
                        Err(e) => complain(&format!("{e:#}")),
                    }
                    if id == "mic" && st.ear.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
                        st.hear();
                    }
                    st.send_state();
                });
            }
            "set_minicpm_key" => {
                let key = s("key").trim().to_string();
                self.spawn_op(move |st| {
                    match st.app.accounts().set_minicpm_key(&key) {
                        Ok(()) => {
                            st.app.changed(false);
                            st.say(&json!({"say": "minicpm_key_saved", "ok": true}));
                        }
                        Err(e) => {
                            let safe = crate::quota::redact_secrets(&format!("{e:#}"));
                            st.say(&json!({"say": "minicpm_key_saved", "ok": false, "why": safe}));
                        }
                    }
                    st.send_state();
                });
            }
            "reset" => {
                self.spawn_op(|st| {
                    match st.app.accounts().reset() {
                        Ok(()) => st.app.changed(false),
                        Err(e) => complain(&format!("{e:#}")),
                    }
                    st.send_state();
                });
            }
            "connect" => {
                let (Some(who), app, key, to) = (who, self.app.clone(), s("key").to_string(), s("as").to_string()) else { return };
                let mics = self.mics.lock().unwrap().clone().unwrap_or_default();
                self.later(async move {
                    let (all, first) = (app.accounts(), !app.accounts().ready());
                    match all.connect(who, &key, &to).await {
                        Ok(()) => connected(&app, &mics, s_of(who), first),
                        Err(why) => json!({"say": "failed", "why": why}),
                    }
                });
            }
            "login" => {
                if let Some(login) = self.login.lock().unwrap().take() {
                    login.abort();
                }
                let fresh = m["fresh"].as_bool().unwrap_or(false);
                let (app, mics) = (self.app.clone(), self.mics.lock().unwrap().clone().unwrap_or_default());
                let h = self.later(async move {
                    let first = !app.accounts().ready();
                    let done = chatgpt::login(fresh).await.and_then(|_| app.accounts().signed_in());
                    match done {
                        Ok(()) => connected(&app, &mics, "plan", first),
                        Err(e) => {
                            let msg = format!("{e:#}");
                            let other = msg.contains("另一个账号");
                            let membership = msg.contains("3p_login_app_membership_required");
                            let why = if membership {
                                t("当前账号无法访问上次绑定的应用注册。请点击「换个账号」重新注册，或改用 API Key", "This account can’t access the previously bound app registration. Choose “Use another account” to re-register, or use an API key")
                            } else if other {
                                t("请选择「更换账号或工作区」", "Choose “Switch account or workspace”")
                            } else {
                                t("登录失败", "Sign-in failed")
                            };
                            json!({"say": "failed", "why": why, "cure": if other || membership { "other" } else { "again" }})
                        }
                    }
                });
                *self.login.lock().unwrap() = Some(h);
            }
            "cancel" => {
                if let Some(l) = self.login.lock().unwrap().take() {
                    l.abort();
                }
            }
            "cut" => {
                let (Some(who), app, mics) = (who, self.app.clone(), self.mics.lock().unwrap().clone().unwrap_or_default()) else { return };
                self.later(async move {
                    let _ = app.accounts().cut(who).await;
                    app.changed(true);
                    json!({"say": "state", "state": state_of(&app, &mics)})
                });
            }
            "balance" => {
                let app = self.app.clone();
                self.later(async move { json!({"say": "balance", "text": app.accounts().balance().await.unwrap_or_default()}) });
            }
            "quota" => {
                self.say(&json!({"say": "quota", "quota": self.app.quota.snapshot()}));
            }
            "quota_refresh" => {
                let app = self.app.clone();
                self.later(async move {
                    let snap = app.quota.refresh_now().await;
                    json!({"say": "quota", "quota": snap})
                });
            }
            "quota_budget" => {
                let total_usd = m["total_usd"].as_f64().unwrap_or(0.0);
                let since = m["since"].as_str().unwrap_or("").to_string();
                let refresh_s = m["refresh_s"].as_u64().unwrap_or(300);
                let show_on_ball = m["show_on_ball"].as_bool().unwrap_or(true);
                self.spawn_op(move |st| {
                    match st.app.accounts().set_budget(total_usd, &since, refresh_s, show_on_ball) {
                        Ok(()) => {
                            st.app.changed(false);
                            st.app.quota.sync_local();
                            st.send_state();
                            st.say(&json!({"say": "quota", "quota": st.app.quota.snapshot()}));
                            let app = st.app.clone();
                            st.later(async move {
                                let snap = app.quota.refresh_now().await;
                                json!({"say": "quota", "quota": snap})
                            });
                        }
                        Err(e) => {
                            st.say(&json!({"say": "quota_err", "why": format!("{e:#}")}));
                        }
                    }
                });
            }
            "quota_admin_key" => {
                let clear = m["clear"].as_bool().unwrap_or(false);
                let key = s("key").to_string();
                self.spawn_op(move |st| {
                    let res = if clear {
                        st.app.accounts().cut_admin_key()
                    } else {
                        st.app.accounts().set_admin_key(&key)
                    };
                    match res {
                        Ok(()) => {
                            st.app.quota.poke();
                            let app = st.app.clone();
                            st.later(async move {
                                let snap = app.quota.refresh_now().await;
                                json!({"say": "quota", "quota": snap})
                            });
                        }
                        Err(e) => {
                            st.say(&json!({"say": "quota_err", "why": crate::quota::redact_secrets(&format!("{e:#}"))}));
                        }
                    }
                });
            }
            "paste" => {
                if let Some(text) = ui_bridge::clipboard_read() {
                    self.say(&json!({"say": "pasted", "text": text}));
                }
            }
            "open" => show(s("what")),
            "agent" => {
                let _ = ui_bridge::clipboard_write(&for_an_agent(&self.app.accounts().0.0));
            }
            "prefs" => {
                let text = s("text").to_string();
                self.spawn_op(move |st| {
                    if let Err(e) = st.app.accounts().set_preferences(&text) {
                        complain(&format!("{e:#}"));
                    }
                    st.send_state();
                });
            }
            "forget" => {
                self.spawn_op(|st| {
                    if let Err(e) = st.app.accounts().clear_history() {
                        complain(&format!("{e:#}"));
                    }
                    st.send_state();
                });
            }
            "hear" => {
                *self.ear.lock().unwrap() = None;
                if m["on"] == true {
                    self.hear();
                    self.look_for_mics();
                }
            }
            "grab" => {
                *self.grab.lock().unwrap() = None;
                if m["on"] == true {
                    let st = self.clone();
                    match GrabHook::start(move |k, mods| st.on_grab(k, mods)) {
                        Some(h) => *self.grab.lock().unwrap() = Some(h),
                        None => self.say(&json!({"say": "key", "stop": true})),
                    }
                }
            }
            "finish" => {
                self.finish();
                close();
            }
            "close" => close(),
            _ => {}
        }
    }
}

extern "C" fn on_web_msg(ctx: *mut c_void, json_utf8: *const c_char) {
    if ctx.is_null() || json_utf8.is_null() {
        return;
    }
    let st = unsafe { Arc::from_raw(ctx as *const WinState) };
    let st_clone = st.clone();
    let _ = Arc::into_raw(st);
    let raw = unsafe { CStr::from_ptr(json_utf8).to_string_lossy().into_owned() };
    if let Ok(v) = serde_json::from_str::<Value>(&raw) {
        st_clone.on(&v);
    }
}

extern "C" fn on_web_closed(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    let st = unsafe { Arc::from_raw(ctx as *const WinState) };
    // Clear global and per-window handles under lock before releasing resources or Arc<WinState>.
    {
        let mut g = OPEN_HANDLE.lock().unwrap_or_else(|e| e.into_inner());
        let mut p = st.ptr.lock().unwrap_or_else(|e| e.into_inner());
        if *g == *p {
            *g = None;
        }
        *p = None;
    }
    *st.ear.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *st.grab.lock().unwrap_or_else(|e| e.into_inner()) = None;
    if let Some(l) = st.login.lock().unwrap_or_else(|e| e.into_inner()).take() {
        l.abort();
    }
    st.app.guided(None);
    st.app.greet();
    drop(st);
}

pub fn open(app: Arc<App>, page: &'static str) {
    *WANTED.lock().unwrap_or_else(|e| e.into_inner()) = page;
    {
        let g = OPEN_HANDLE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = *g {
            unsafe { ui_bridge::sh_settings_focus(existing as *mut c_void) };
            if !page.is_empty() {
                let msg = json!({"say": "go", "page": page});
                if let Ok(c) = CString::new(msg.to_string()) {
                    unsafe { ui_bridge::sh_settings_post_json(existing as *mut c_void, c.as_ptr()) };
                }
            }
            return;
        }
    }

    let st = Arc::new(WinState {
        app,
        ptr: Mutex::new(None),
        mics: Mutex::new(None),
        ready: AtomicBool::new(false),
        ear: Mutex::new(None),
        grab: Mutex::new(None),
        login: Mutex::new(None),
        op_lock: Mutex::new(()),
    });
    let ctx_ptr = Arc::into_raw(st.clone()) as *mut c_void;
    let html = CString::new(with_pictures(HTML)).unwrap_or_default();
    let ptr = unsafe {
        ui_bridge::sh_settings_open(html.as_ptr(), SIZE.0, SIZE.1, on_web_msg, on_web_closed, ctx_ptr)
    };
    if ptr.is_null() {
        unsafe { drop(Arc::from_raw(ctx_ptr as *const WinState)) };
        complain(t("无法打开设置窗口", "The settings window can’t be opened"));
        return;
    }
    {
        let mut g = OPEN_HANDLE.lock().unwrap_or_else(|e| e.into_inner());
        let mut p = st.ptr.lock().unwrap_or_else(|e| e.into_inner());
        *p = Some(ptr as usize);
        *g = Some(ptr as usize);
    }
    st.look_for_mics();
}

pub fn close() {
    let old = OPEN_HANDLE.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(p) = old {
        unsafe { ui_bridge::sh_settings_close(p as *mut c_void) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_needs_nothing_from_outside() {
        let page = with_pictures(HTML);
        assert!(!page.contains("{{") && page.contains("default-src 'none'"));
        for outside in ["http://", "https://", "src=\"", "@import"] {
            assert!(!page.contains(outside), "{outside}");
        }
        assert!(page.len() < 2_000_000);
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
        assert_eq!(press(&[(ctrl, true), (ctrl, false)]), [None]);
        assert_eq!(press(&[(ctrl, true), (b'C' as u16, true), (b'C' as u16, false), (ctrl, false)]), [None]);
    }

    #[test]
    fn the_same_microphone_is_there_once() {
        assert_eq!(names(["a", "b", "a"].map(String::from).into_iter()), ["a", "b"]);
        assert!(loud(0.0) == 0.0 && loud(0.0005) == 0.0 && loud(0.05) > 0.5 && loud(1.0) == 1.0);
    }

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
