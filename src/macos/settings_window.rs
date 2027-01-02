//! macOS `WKWebView` settings window hosting `assets/settings.html` verbatim,
//! aligned 1:1 with upstream Windows `src/settings_window.rs` (v0.3.0).

use crate::accounts::{Side, Who};
use crate::app::App;
use crate::audio::{self, AudioEv, Source};
use crate::auth::Auth;
use crate::macos::{bridge, keys as mac_keys, ui_bridge};
use crate::ui::t;
use crate::{chatgpt, hearing, keys, latency, level_meter, offers, probe, prompts};
use base64::Engine;
use serde_json::{Value, json};
use std::ffi::{CStr, CString, c_char, c_void};
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SIZE: (f32, f32) = (440.0, 672.0);
const SIZE_ADVANCED: (f32, f32) = (920.0, 460.0);
const BALL: ((f32, f32), f32) = ((220.0, 226.0), 264.0);
const HTML: &str = include_str!("../../assets/settings.html");
const PRIVACY: [&str; 2] = [
    "https://github.com/Lenfaa/SayHand/blob/main/README.md#%E9%9A%90%E7%A7%81",
    "https://github.com/Lenfaa/SayHand/blob/main/README.en.md#privacy",
];

#[derive(Clone, Copy, PartialEq)]
enum Which {
    First,
    Advanced,
}

impl Which {
    const BOTH: [Self; 2] = [Self::First, Self::Advanced];

    fn size(self) -> (f32, f32) {
        if self == Self::First { SIZE } else { SIZE_ADVANCED }
    }
}

static OPEN_PTR: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static WANTED: Mutex<&'static str> = Mutex::new("");
static OPEN_STATE: [Mutex<Option<Arc<WinState>>>; 2] = [const { Mutex::new(None) }; 2];

/// Push live quota/balance snapshot into open macOS settings windows.
pub fn push_quota(snap: &crate::quota::Snapshot) {
    for w in Which::BOTH {
        if let Some(st) = OPEN_STATE[w as usize].lock().unwrap().clone() {
            st.say(&json!({"say": "quota", "quota": snap}));
        }
    }
}

pub fn is_open() -> bool {
    OPEN_PTR[Which::First as usize].load(Ordering::SeqCst) != 0
}

pub fn complain(what: &str) {
    let c = CString::new(what.replace('\0', "")).unwrap_or_default();
    unsafe { ui_bridge::sh_ui_alert(c.as_ptr()) };
}

pub fn show(what: &str) {
    let url = match what {
        "privacy" => t(PRIVACY[0], PRIVACY[1]),
        "key-deepseek" => "https://platform.deepseek.com/api_keys",
        "key-api" => "https://platform.openai.com/api-keys",
        "pay-deepseek" => "https://platform.deepseek.com/top_up",
        "pay-api" => "https://platform.openai.com/settings/organization/billing/overview",
        "usage" => chatgpt::USAGE,
        "release" => crate::newest::LATEST,
        "webview2" => "https://developer.apple.com/safari/",
        _ => return,
    };
    ui_bridge::open_url(url);
}

/// Push fresh state when something the page shows changes while the window is open.
pub fn refresh() {
    for w in Which::BOTH {
        if let Some(st) = OPEN_STATE[w as usize].lock().unwrap().clone() {
            st.send_state();
        }
    }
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
            unsafe { bridge::sh_tap_stop(self.run_loop) };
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

fn other_account(why: &str) -> bool {
    ["另一个账号", "不支持在第三方程序中使用订阅"].iter().any(|w| why.contains(w))
}

fn tested(ok: bool, text: &str, bad: &str) -> Value {
    json!({"say": "tested", "ok": ok, "text": text, "bad": bad})
}

async fn offered(app: &App, side: Side, id: &str, url: &str, key: &str) -> Vec<offers::Offer> {
    let (Ok(key), Ok(http)) = (app.accounts().key_for(id, url, key), crate::vision::client()) else { return vec![] };
    let auth = key.map(Auth::Key);
    match side {
        Side::Work => probe::offers(&http, url, auth.as_ref()).await,
        Side::Hear => hearing::offers(&http, url, auth.as_ref()).await,
    }
}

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
        ("无法写入", "登录信息无法保存到这台电脑", "The sign-in can’t be saved on this Mac"),
        ("无法读取", "这台电脑上的登录信息无法读取", "The sign-in saved on this Mac can’t be read"),
        ("登录结果", "登录结果没有通过检查，请再试一次", "The result could not be verified, please try again"),
        ("登录服务返回", "登录结果没有通过检查，请再试一次", "The result could not be verified, please try again"),
    ];
    if let Some(k) = known.iter().find(|k| why.contains(k.0)) {
        return t(k.1, k.2).into();
    }
    let after = |what: &str| why.split_once(what).map(|(_, s)| s.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').take(26).collect::<String>()).filter(|s| !s.is_empty());
    match (after("HTTP "), after("登录失败：")) {
        (Some(code), _) | (_, Some(code)) => format!("{}{code}{}", t("OpenAI 没有接受登录（", "OpenAI refused the sign-in ("), t("）", ")")),
        _ => t("登录失败，请再试一次", "Sign-in failed, please try again").into(),
    }
}

fn state_of(app: &App, mics: &[String]) -> Value {
    let mut s = app.accounts().state(mics);
    s["first"] = app.guiding().into();
    s["page"] = (*WANTED.lock().unwrap()).into();
    s["services"] = more(app, s["services"].take());
    s["quota"] = json!(app.quota.snapshot());
    s
}

fn services(app: &App) -> Value {
    more(app, app.accounts().state(&[])["services"].take())
}

fn more(app: &App, mut services: Value) -> Value {
    for x in services.as_array_mut().into_iter().flatten() {
        let full = |side: &str| offers::kept(x["url"].as_str().unwrap_or_default(), x[side].as_str().unwrap_or_default()).unwrap_or_default();
        let full = json!({"work": full("work"), "hear": full("hear")});
        x["after"] = app.accounts().after(x["id"].as_str().unwrap_or_default());
        x["full"] = full;
    }
    services
}

fn connected(app: &App, mics: &[String], side: Side, who: Who, first: bool) -> Value {
    if first {
        app.first_account();
    }
    app.changed(false);
    app.quota.poke();
    if let Some(st) = OPEN_STATE[Which::Advanced as usize].lock().unwrap().clone() {
        st.send_state();
    }
    json!({"say": "connected", "side": side.name(), "who": who.name(), "state": state_of(app, mics)})
}

struct WinState {
    which: Which,
    app: Arc<App>,
    ptr: AtomicUsize,
    mics: Mutex<Option<Vec<String>>>,
    ready: AtomicBool,
    ear: Mutex<Option<Ear>>,
    grab: Mutex<Option<GrabHook>>,
    doing: Mutex<Option<tokio::task::AbortHandle>>,
    asking: Mutex<Option<tokio::task::AbortHandle>>,
    timing: Mutex<[Option<tokio::task::AbortHandle>; 2]>,
}

impl WinState {
    fn say(&self, v: &Value) {
        let p = self.ptr.load(Ordering::SeqCst);
        if p == 0 {
            return;
        }
        if let Ok(c) = CString::new(v.to_string()) {
            unsafe { ui_bridge::sh_settings_post_json(p as *mut c_void, c.as_ptr()) };
        }
    }

    fn send_state(&self) {
        if !self.ready.load(Ordering::Relaxed) {
            return;
        }
        let guard = self.mics.lock().unwrap();
        let mut state = state_of(&self.app, guard.as_deref().unwrap_or_default());
        state["talk"]["looking"] = json!(guard.is_none());
        if self.which == Which::Advanced {
            state["advanced"] = self.app.accounts().advanced();
        }
        drop(guard);
        self.say(&json!({"say": "state", "state": state}));
    }

    fn changed_both(&self) {
        self.send_state();
        let other = if self.which == Which::First { Which::Advanced } else { Which::First };
        if let Some(st) = OPEN_STATE[other as usize].lock().unwrap().clone() {
            st.send_state();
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

    fn hear_with_tx(self: &Arc<Self>, tx: tokio::sync::mpsc::UnboundedSender<Vec<i16>>) {
        let over = Arc::new(AtomicBool::new(false));
        *self.ear.lock().unwrap() = Some(Ear(over.clone()));
        let mic = self.app.accounts().microphone();
        let st = self.clone();
        std::thread::spawn(move || {
            let st2 = st.clone();
            let level = move |e| {
                if let AudioEv::Level(l) = e {
                    st2.say(&json!({"say": "level", "v": loud(l)}));
                }
            };
            let _open = audio::start(&Source::Mic(mic), tx.clone(), level);
            while !over.load(Ordering::Relaxed) && !tx.is_closed() {
                std::thread::sleep(Duration::from_millis(40));
            }
        });
    }

    fn hear(self: &Arc<Self>) {
        let (tx, mut sound) = tokio::sync::mpsc::unbounded_channel();
        self.app.runtime.spawn(async move {
            while sound.recv().await.is_some() {}
        });
        self.hear_with_tx(tx);
    }

    fn time(self: &Arc<Self>, side: Side) -> tokio::task::AbortHandle {
        let cfg = self.app.accounts().in_use();
        let now = move |step: &str, times: Value, why: &str| json!({"say": "time", "side": side.name(), "step": step, "times": times, "why": why});
        let end = move |r: Result<Value, String>| match r {
            Ok(times) => now("done", times, ""),
            Err(why) => now("failed", Value::Null, &why),
        };
        match side {
            Side::Work => self.later(async move { end(latency::work(&cfg).await) }),
            Side::Hear => {
                let (to, sound) = tokio::sync::mpsc::unbounded_channel();
                self.hear_with_tx(to);
                let st = self.clone();
                self.later(async move {
                    end(latency::hear(&cfg, sound, |step| st.say(&now(step, Value::Null, ""))).await)
                })
            }
        }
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

    fn later(self: &Arc<Self>, f: impl Future<Output = Value> + Send + 'static) -> tokio::task::AbortHandle {
        let st = self.clone();
        self.app.runtime.spawn(async move { st.say(&f.await) }).abort_handle()
    }

    fn give_up(&self) {
        if let Some(d) = self.doing.lock().unwrap().take() {
            d.abort();
        }
    }

    fn finish(&self) {
        let p = self.ptr.load(Ordering::SeqCst);
        let (mut bx, mut by, mut bs) = (0.0f32, 0.0f32, 0.0f32);
        let from = (p != 0
            && unsafe {
                ui_bridge::sh_settings_ball_origin(p as *mut c_void, BALL.0.0, BALL.0.1, BALL.1, &mut bx, &mut by, &mut bs)
            })
        .then_some(((bx, by), bs));
        self.app.guided(from);
    }

    fn on(self: &Arc<Self>, m: &Value) {
        let s = |k: &str| m[k].as_str().unwrap_or("");
        let (who, side) = (Who::named(s("who")), Side::named(s("side")));
        match s("do") {
            "ready" => {
                self.ready.store(true, Ordering::Relaxed);
                self.send_state();
                let scale = m["scale"].as_f64().unwrap_or(1.0) as f32;
                let (bw, bh) = self.which.size();
                let p = self.ptr.load(Ordering::SeqCst);
                if p != 0 {
                    unsafe {
                        ui_bridge::sh_settings_fit(p as *mut c_void, bw * scale.clamp(0.85, 1.5), bh * scale.clamp(0.85, 1.5));
                        ui_bridge::sh_settings_focus(p as *mut c_void);
                    }
                }
                if self.which == Which::First {
                    let st = self.clone();
                    let app = self.app.clone();
                    self.app.runtime.spawn(async move {
                        if called_anew(&app).await {
                            st.say(&json!({"say": "full", "services": services(&app)}));
                        }
                    });
                }
            }
            "drawn" => {
                let p = self.ptr.load(Ordering::SeqCst);
                if p != 0 {
                    unsafe { ui_bridge::sh_settings_focus(p as *mut c_void) };
                }
            }
            "set" => {
                match self.app.accounts().set(s("id"), s("value")) {
                    Ok(()) => {
                        self.app.speak();
                        self.app.changed(false);
                    }
                    Err(e) => complain(&format!("{e:#}")),
                }
                if s("id") == "mic" && self.ear.lock().unwrap().is_some() {
                    self.hear();
                }
                self.changed_both();
            }
            "reset" => {
                match self.app.accounts().reset() {
                    Ok(()) => self.app.changed(false),
                    Err(e) => complain(&format!("{e:#}")),
                }
                self.changed_both();
            }
            "connect" => {
                let (Some(who), Some(side), app, key) = (who, side, self.app.clone(), s("key").to_string()) else { return };
                let mics = self.mics.lock().unwrap().clone().unwrap_or_default();
                self.later(async move {
                    let (all, first) = (app.accounts(), !app.accounts().ready());
                    match all.connect(side, who, &key).await {
                        Ok(()) => connected(&app, &mics, side, who, first),
                        Err(why) => json!({"say": "failed", "why": why}),
                    }
                });
            }
            "login" => {
                self.give_up();
                let fresh = m["fresh"].as_bool().unwrap_or(false);
                let (app, mics) = (self.app.clone(), self.mics.lock().unwrap().clone().unwrap_or_default());
                let h = self.later(async move {
                    let first = !app.accounts().ready();
                    let done = async {
                        let plan = chatgpt::login(fresh).await?;
                        if let Err(e) = plan.allowed().await {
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
                });
                *self.doing.lock().unwrap() = Some(h);
            }
            "cancel" => self.give_up(),
            "test" => {
                self.give_up();
                let (Some(side), app, [id, url, key, model]) = (side, self.app.clone(), ["id", "url", "key", "model"].map(|k| s(k).to_string())) else { return };
                let h = self.later(async move { tried(&app, side, &id, &url, &key, &model).await });
                *self.doing.lock().unwrap() = Some(h);
            }
            "models" => {
                if let Some(a) = self.asking.lock().unwrap().take() {
                    a.abort();
                }
                let (Some(side), n, app, [id, url, key]) = (side, m["n"].clone(), self.app.clone(), ["id", "url", "key"].map(|k| s(k).to_string())) else { return };
                let h = self.later(async move {
                    json!({"say": "models", "n": n, "names": offered(&app, side, &id, &url, &key).await.into_iter().map(|o| [o.id, o.full]).collect::<Vec<_>>()})
                });
                *self.asking.lock().unwrap() = Some(h);
            }
            "use" => {
                let Some(side) = side else { return };
                let first = !self.app.accounts().ready();
                match self.app.accounts().enter(side, s("id"), s("name"), s("url"), s("key"), s("model")) {
                    Ok(id) => {
                        if let Some(full) = m["full"].as_str() {
                            let _ = offers::keep(s("url"), s("model"), full);
                        }
                        let mics = self.mics.lock().unwrap().clone().unwrap_or_default();
                        let mut done = connected(&self.app, &mics, side, Who::Custom, first);
                        done["id"] = id.into();
                        self.say(&done);
                    }
                    Err(e) => self.say(&tested(false, &format!("{e:#}"), "")),
                }
            }
            "pick" => {
                let Some(side) = side else { return };
                match self.app.accounts().pick(side, s("id")) {
                    Ok(()) => self.app.changed(false),
                    Err(e) => complain(&format!("{e:#}")),
                }
                self.send_state();
            }
            "rename" => {
                if let Err(e) = self.app.accounts().rename(s("id"), s("name")) {
                    complain(&format!("{e:#}"));
                }
                self.send_state();
            }
            "drop" => {
                match self.app.accounts().drop_service(s("id")) {
                    Ok(used) => self.app.changed(used),
                    Err(e) => complain(&format!("{e:#}")),
                }
                self.send_state();
            }
            "cut" => {
                let (Some(who), app, mics) = (who, self.app.clone(), self.mics.lock().unwrap().clone().unwrap_or_default()) else { return };
                self.later(async move {
                    let _ = app.accounts().cut(who).await;
                    app.changed(true);
                    json!({"say": "state", "state": state_of(&app, &mics)})
                });
            }
            "paste" => {
                if let Some(text) = ui_bridge::clipboard_read() {
                    self.say(&json!({"say": "pasted", "text": text}));
                }
            }
            "refresh_quota" => {
                let app = self.app.clone();
                self.app.runtime.spawn(async move {
                    let _ = app.quota.refresh_now().await;
                });
            }
            "open_logs" => {
                let dir = self.app.accounts().0.0.join("logs");
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::process::Command::new("open").arg(dir).spawn();
            }
            "advanced" => open_which(Which::Advanced, self.app.clone(), "advanced"),
            "time" => {
                let Some(side) = side else { return };
                if let Some(old) = self.timing.lock().unwrap()[side as usize].take() {
                    old.abort();
                }
                if m["on"] == true {
                    let h = self.time(side);
                    self.timing.lock().unwrap()[side as usize] = Some(h);
                }
            }
            "open" => show(s("what")),
            "agent" => {
                let _ = ui_bridge::clipboard_write(&for_an_agent(&self.app.accounts().0.0));
            }
            "prefs" => {
                let all = |k: &str| Some(m[k].as_array()?.iter().filter_map(|l| l.as_str().map(String::from)).collect::<Vec<_>>());
                let done = self.app.accounts().set_preferences(all("was").as_deref(), &all("now").unwrap_or_default());
                if let Err(e) = &done {
                    complain(&format!("{e:#}"));
                }
                self.send_state();
                if done.is_err() {
                    self.say(&json!({"say": "unsaved"}));
                }
            }
            "forget" => {
                if let Err(e) = self.app.accounts().clear_history() {
                    complain(&format!("{e:#}"));
                }
                self.send_state();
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
                close_which(self.which);
            }
            "close" => close_which(self.which),
            "left" => close_which(self.which),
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
    *st.ear.lock().unwrap() = None;
    *st.grab.lock().unwrap() = None;
    st.give_up();
    if let Some(a) = st.asking.lock().unwrap().take() {
        a.abort();
    }
    for slot in st.timing.lock().unwrap().iter_mut() {
        if let Some(a) = slot.take() {
            a.abort();
        }
    }
    let idx = st.which as usize;
    OPEN_PTR[idx].store(0, Ordering::SeqCst);
    *OPEN_STATE[idx].lock().unwrap() = None;
    if st.which == Which::First {
        st.app.guided(None);
        st.app.greet();
    }
    drop(st);
}

fn open_which(which: Which, app: Arc<App>, page: &'static str) {
    if which == Which::First {
        *WANTED.lock().unwrap() = page;
        crate::fast::settings_opened();
    }
    let idx = which as usize;
    let existing = OPEN_PTR[idx].load(Ordering::SeqCst);
    if existing != 0 {
        unsafe { ui_bridge::sh_settings_focus(existing as *mut c_void) };
        if which == Which::First && !page.is_empty() {
            let msg = json!({"say": "go", "page": page});
            if let Ok(c) = CString::new(msg.to_string()) {
                unsafe { ui_bridge::sh_settings_post_json(existing as *mut c_void, c.as_ptr()) };
            }
        }
        return;
    }

    let st = Arc::new(WinState {
        which,
        app,
        ptr: AtomicUsize::new(0),
        mics: Mutex::new(None),
        ready: AtomicBool::new(false),
        ear: Mutex::new(None),
        grab: Mutex::new(None),
        doing: Mutex::new(None),
        asking: Mutex::new(None),
        timing: Mutex::new([None, None]),
    });
    *OPEN_STATE[idx].lock().unwrap() = Some(st.clone());
    let ctx_ptr = Arc::into_raw(st.clone()) as *mut c_void;
    let html = CString::new(with_pictures(HTML)).unwrap_or_default();
    let (bw, bh) = which.size();
    let ptr = unsafe {
        ui_bridge::sh_settings_open(html.as_ptr(), bw, bh, on_web_msg, on_web_closed, ctx_ptr)
    };
    if ptr.is_null() {
        *OPEN_STATE[idx].lock().unwrap() = None;
        unsafe { drop(Arc::from_raw(ctx_ptr as *const WinState)) };
        complain(t("无法打开设置窗口", "The settings window can’t be opened"));
        return;
    }
    st.ptr.store(ptr as usize, Ordering::SeqCst);
    OPEN_PTR[idx].store(ptr as usize, Ordering::SeqCst);
    st.look_for_mics();
}

pub fn open(app: Arc<App>, page: &'static str) {
    open_which(Which::First, app, page);
}

fn close_which(which: Which) {
    let p = OPEN_PTR[which as usize].swap(0, Ordering::SeqCst);
    if p != 0 {
        unsafe { ui_bridge::sh_settings_close(p as *mut c_void) };
    }
}

pub fn close() {
    Which::BOTH.iter().for_each(|&w| close_which(w));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_needs_nothing_from_outside() {
        let page = with_pictures(HTML).replace("placeholder: \"https://\"", "");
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

    #[test]
    fn privacy_opens_the_text_in_the_language_of_the_user() {
        let _ = PRIVACY;
        assert!(PRIVACY[0].contains("README.md") && PRIVACY[1].contains("README.en.md"));
    }

    #[test]
    fn it_says_why_a_sign_in_did_not_work() {
        assert!(why_not("HTTP 403").contains("403"));
        assert!(other_account("另一个账号"));
        assert!(other_account("不支持在第三方程序中使用订阅"));
    }
}
