//! Android WebView settings window hosting exact upstream `assets/settings.html` (v0.3.0).
//! Mirrors Windows `src/settings_window.rs` & macOS `src/macos/settings_window.rs` 1:1.

use crate::accounts::{Side, Who};
use crate::app::App;
use crate::audio::{self, AudioEv, Source};
use crate::auth::Auth;
use crate::ui::t;
use crate::{chatgpt, hearing, level_meter, offers, probe, prompts};
use base64::Engine;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const HTML: &str = include_str!("../../assets/settings.html");
const PRIVACY: [&str; 2] = [
    "https://github.com/Lenfaa/SayHand/blob/main/README.md#%E9%9A%90%E7%A7%81",
    "https://github.com/Lenfaa/SayHand/blob/main/README.en.md#privacy",
];

static OPEN: AtomicBool = AtomicBool::new(false);
static WANTED: OnceLock<Mutex<String>> = OnceLock::new();
static OUTBOX: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();
static APP_REF: OnceLock<Mutex<Option<Arc<App>>>> = OnceLock::new();
static EAR: OnceLock<Mutex<Option<Ear>>> = OnceLock::new();
static DOING: OnceLock<Mutex<Option<tokio::task::AbortHandle>>> = OnceLock::new();
static ASKING: OnceLock<Mutex<Option<tokio::task::AbortHandle>>> = OnceLock::new();
static HOTKEY_LABEL: OnceLock<Mutex<String>> = OnceLock::new();

fn hotkey_label_slot() -> &'static Mutex<String> {
    HOTKEY_LABEL.get_or_init(|| Mutex::new("长按音量减".to_string()))
}

fn hotkey_label() -> String {
    hotkey_label_slot()
        .lock()
        .map(|s| s.clone())
        .unwrap_or_else(|_| "长按音量减".to_string())
}

pub fn set_hotkey_label(label: &str) {
    let trimmed = label.trim();
    let value = if trimmed.is_empty() { "长按音量减" } else { trimmed };
    if let Ok(mut slot) = hotkey_label_slot().lock() {
        *slot = value.to_string();
    }
    refresh();
}

fn wanted_slot() -> &'static Mutex<String> {
    WANTED.get_or_init(|| Mutex::new(String::new()))
}

fn outbox() -> &'static Mutex<VecDeque<String>> {
    OUTBOX.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn app_slot() -> &'static Mutex<Option<Arc<App>>> {
    APP_REF.get_or_init(|| Mutex::new(None))
}

fn ear_slot() -> &'static Mutex<Option<Ear>> {
    EAR.get_or_init(|| Mutex::new(None))
}

fn doing_slot() -> &'static Mutex<Option<tokio::task::AbortHandle>> {
    DOING.get_or_init(|| Mutex::new(None))
}

fn asking_slot() -> &'static Mutex<Option<tokio::task::AbortHandle>> {
    ASKING.get_or_init(|| Mutex::new(None))
}

fn emit(v: Value) {
    if let Ok(mut q) = outbox().lock() {
        q.push_back(v.to_string());
    }
}

pub fn poll_messages_json() -> String {
    let mut items = Vec::new();
    if let Ok(mut q) = outbox().lock() {
        while let Some(s) = q.pop_front() {
            items.push(s);
        }
    }
    serde_json::to_string(&items).unwrap_or_else(|_| "[]".into())
}

pub fn notify_open_url(url: &str) {
    #[cfg(target_os = "android")]
    crate::android::jni_bridge::log_info("settings_window::notify_open_url");
    emit(json!({"say": "_open_url", "url": url}));
}

pub fn is_open() -> bool {
    OPEN.load(Ordering::SeqCst)
}

pub fn complain(what: &str) {
    emit(json!({"say": "_alert", "text": what}));
}

pub fn show(what: &str) {
    let url = match what {
        "privacy" => t(PRIVACY[0], PRIVACY[1]),
        "key-deepseek" => "https://platform.deepseek.com/api_keys",
        "key-api" => "https://platform.openai.com/api-keys",
        "pay-deepseek" => "https://platform.deepseek.com/top_up",
        "pay-api" => "https://platform.openai.com/settings/organization/billing/overview",
        "usage" => chatgpt::USAGE,
        "webview2" => "https://developer.android.com/",
        _ => return,
    };
    notify_open_url(url);
}

pub fn refresh() {
    if is_open()
        && let Some(app) = app_slot().lock().ok().and_then(|g| g.clone())
    {
        send_state(&app);
    }
}

pub fn open(app: Arc<App>, page: &'static str) {
    *app_slot().lock().unwrap() = Some(app);
    *wanted_slot().lock().unwrap() = page.to_string();
    crate::fast::settings_opened();
    if OPEN.swap(true, Ordering::SeqCst) && !page.is_empty() {
        emit(json!({"say": "go", "page": page}));
    }
}

pub fn open_page_from_ui(page: &str) {
    *wanted_slot().lock().unwrap() = page.to_string();
    crate::fast::settings_opened();
    if let Ok(mut q) = outbox().lock() {
        q.retain(|s| !s.contains("\"_close\""));
    }
    OPEN.store(true, Ordering::SeqCst);
}

pub fn close_from_ui() {
    if OPEN.swap(false, Ordering::SeqCst) {
        *ear_slot().lock().unwrap() = None;
        give_up();
        if let Some(a) = asking_slot().lock().unwrap().take() {
            a.abort();
        }
        if let Some(app) = app_slot().lock().ok().and_then(|g| g.clone()) {
            app.guided(None);
        }
    }
    if let Ok(mut q) = outbox().lock() {
        q.retain(|s| !s.contains("\"_close\""));
    }
}

pub fn close() {
    if OPEN.swap(false, Ordering::SeqCst) {
        *ear_slot().lock().unwrap() = None;
        give_up();
        if let Some(a) = asking_slot().lock().unwrap().take() {
            a.abort();
        }
        if let Some(app) = app_slot().lock().ok().and_then(|g| g.clone()) {
            app.guided(None);
        }
        emit(json!({"say": "_close"}));
    }
}

pub fn clipboard_pasted(text: &str) {
    if !text.trim().is_empty() {
        emit(json!({"say": "pasted", "text": text.trim()}));
    }
}

/// Renders exact upstream `assets/settings.html` with inlined images + Android WebView bridge shim.
pub fn render_html() -> String {
    let uri = |png: &[u8]| format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png));
    let html = HTML
        .replace("{{ball}}", &uri(include_bytes!("../../assets/ball.png")))
        .replace("{{pen}}", &uri(include_bytes!("../../assets/pen.png")))
        .replace("{{light}}", &uri(include_bytes!("../../assets/light.png")));
    let shim = r#"<meta name="viewport" content="width=device-width, initial-scale=1.0, maximum-scale=1.0, user-scalable=no">
<style>
  :root {
    --bg: transparent;
    --ink: #0f172a;
    --sub: #5b6b82;
    --line: #e6eef8;
    --soft: #edf3fa;
    --over: #e2ecf8;
    --down: #d6e4f5;
    --btn: #1a73e8;
    --bad: #dc2626;
  }
  html {
    background: linear-gradient(155deg, #dceeff 0%, #f4f8ff 52%, #fff2ec 100%) fixed !important;
    overflow-x: hidden !important;
    overflow-y: auto !important;
    -webkit-overflow-scrolling: touch;
  }
  body {
    background: transparent !important;
    overflow-x: hidden !important;
    overflow-y: auto !important;
    -webkit-overflow-scrolling: touch;
    font-family: -apple-system, "PingFang SC", "Noto Sans CJK SC", "MiSans", sans-serif !important;
  }
  main {
    width: 100% !important;
    max-width: 440px !important;
    min-height: 100%;
    height: auto;
    margin: 0 auto;
    padding: 8px 14px 34px !important;
    overflow-x: hidden !important;
  }
  h1 {
    font-size: 24px !important;
    font-weight: 600 !important;
    letter-spacing: -0.02em;
    color: #0f172a !important;
  }
  .rows {
    background: rgba(255, 255, 255, 0.92) !important;
    border: 1px solid #e6eef8 !important;
    border-radius: 20px !important;
    padding: 4px 14px !important;
    box-shadow: 0 6px 20px rgba(15, 23, 42, 0.05) !important;
    margin-top: 10px;
    max-width: 100% !important;
  }
  .rows.many {
    margin: 10px 0 0 !important;
    padding: 4px 14px !important;
    background: rgba(255, 255, 255, 0.92) !important;
  }
  .row {
    gap: 8px !important;
    font-size: 14.5px !important;
    min-height: 52px !important;
  }
  .row:last-child { border-bottom: 0 !important; }
  button.row::before, .who > button:first-child::before {
    inset: 3px -8px !important;
    border-radius: 14px !important;
  }
  .cards {
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr) !important;
    gap: 10px !important;
    width: 100% !important;
  }
  .card {
    background: rgba(255, 255, 255, 0.92) !important;
    border: 1px solid #e6eef8 !important;
    border-radius: 20px !important;
    box-shadow: 0 6px 20px rgba(15, 23, 42, 0.05) !important;
    padding: 12px 13px !important;
    height: 112px !important;
  }
  .card:hover { background: #ffffff !important; }
  .seg {
    --c: 76px !important;
    height: 38px !important;
    background: #edf3fa !important;
    border-radius: 999px !important;
    padding: 3px !important;
    flex-shrink: 0 !important;
  }
  .seg.wide { width: 100% !important; }
  .thumb {
    height: 32px !important;
    background: linear-gradient(135deg, #1a73e8, #2563eb) !important;
    border-radius: 999px !important;
    box-shadow: 0 3px 10px rgba(26, 115, 232, 0.28) !important;
  }
  .seg:active .thumb { height: 30px !important; }
  .seg button {
    border-radius: 999px !important;
    font-size: 13px !important;
    white-space: nowrap !important;
  }
  .foot, .low {
    gap: 10px !important;
    flex-wrap: wrap !important;
    margin: 18px 0 0 !important;
    padding-bottom: 12px !important;
  }
  .foot .txt, .low .txt { font-size: 13px !important; }
  .go {
    background: linear-gradient(135deg, #1a73e8, #2563eb) !important;
    border-radius: 999px !important;
    box-shadow: 0 8px 20px rgba(26, 115, 232, 0.24) !important;
    font-weight: 600 !important;
  }
  .go:hover { background: #1557b0 !important; }
  .go:active { background: #134a96 !important; }
  .go:disabled {
    background: #e8eef6 !important;
    color: #8b9bb0 !important;
    box-shadow: none !important;
  }
  .go.plain {
    background: rgba(255, 255, 255, 0.92) !important;
    color: #0f172a !important;
    border: 1px solid #e6eef8 !important;
    box-shadow: 0 4px 12px rgba(15, 23, 42, 0.04) !important;
  }
  .field {
    background: rgba(255, 255, 255, 0.94) !important;
    border: 1px solid #d7e3f4 !important;
    border-radius: 16px !important;
    box-shadow: 0 3px 10px rgba(15, 23, 42, 0.03) !important;
  }
  .field:focus-within {
    box-shadow: 0 0 0 2px rgba(26, 115, 232, 0.35) !important;
    border-color: #1a73e8 !important;
  }
  .keys kbd {
    background: #f4f8ff !important;
    color: #1a73e8 !important;
    border: 1px solid #d0e2ff !important;
    border-radius: 10px !important;
    box-shadow: 0 2px 6px rgba(26, 115, 232, 0.12) !important;
    font-size: 13px !important;
    font-weight: 600 !important;
    height: 32px !important;
    padding: 0 11px !important;
    white-space: nowrap !important;
  }
</style>
<script>
(function() {
  const listeners = [];
  window.__sayhandSay = function(raw) {
    try {
      const data = typeof raw === "string" ? JSON.parse(raw) : raw;
      listeners.forEach(fn => { try { fn({ data }); } catch (e) {} });
    } catch (e) {}
  };
  window.chrome = window.chrome || {};
  window.chrome.webview = {
    postMessage: function(msg) {
      if (window.AndroidSettings && window.AndroidSettings.postMessage) {
        window.AndroidSettings.postMessage(JSON.stringify(msg));
      }
    },
    addEventListener: function(type, fn) {
      if (type === "message" && typeof fn === "function") listeners.push(fn);
    }
  };
})();
</script>"#;
    html.replace("</head>", &format!("{shim}\n</head>"))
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

fn give_up() {
    if let Some(d) = doing_slot().lock().unwrap().take() {
        d.abort();
    }
}

fn for_an_agent(folder: &std::path::Path) -> String {
    let (guide, settings) = (folder.join(t(prompts::GUIDES[0].0, prompts::GUIDES[1].0)), folder.join(prompts::SETTINGS));
    let (guide, settings) = (guide.display(), settings.display());
    t(
        format!("请帮我调整 SayHand 的设置。\n先读设置说明：{guide}\n再改设置文件：{settings}\n先问我想要什么效果，只改需要改的行，改完告诉我改了什么。保存后 SayHand 会自己重新读取。"),
        format!("Please help me adjust the settings of SayHand.\nRead the guide first: {guide}\nThen edit the settings file: {settings}\nAsk me what I want to achieve, change only the lines that need it, and tell me what you changed. SayHand reads the file again by itself once it is saved."),
    )
}

fn other_account(why: &str) -> bool {
    ["另一个账号", "不支持在第三方程序中使用订阅", "3p_login_app_membership_required"].iter().any(|w| why.contains(w))
}

fn tested(ok: bool, text: &str, bad: &str) -> Value {
    json!({"say": "tested", "ok": ok, "text": text, "bad": bad})
}

fn state_of(app: &App, mics: &[String]) -> Value {
    let mut s = app.accounts().state(mics);
    s["first"] = app.guiding().into();
    s["page"] = wanted_slot().lock().unwrap().clone().into();
    s["talk"]["name"] = json!(hotkey_label());
    s["services"] = more(app, s["services"].take());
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

fn send_state(app: &App) {
    let mics = vec!["Android 麦克风".to_string()];
    let mut state = state_of(app, &mics);
    state["talk"]["looking"] = json!(false);
    emit(json!({"say": "state", "state": state}));
}

fn connected(app: &App, side: Side, who: Who, first: bool) -> Value {
    if first {
        app.first_account();
    }
    if app.guiding() && app.accounts().ready() {
        app.guided(None);
    } else {
        app.changed(false);
    }
    json!({"say": "connected", "side": side.name(), "who": who.name(), "state": state_of(app, &["Android 麦克风".to_string()])})
}

fn later(app: &Arc<App>, f: impl Future<Output = Value> + Send + 'static) -> tokio::task::AbortHandle {
    app.runtime.spawn(async move { emit(f.await) }).abort_handle()
}

fn start_hear(app: &Arc<App>) {
    let over = Arc::new(AtomicBool::new(false));
    *ear_slot().lock().unwrap() = Some(Ear(over.clone()));
    let mic = app.accounts().microphone();
    std::thread::spawn(move || {
        let (tx, mut sound) = tokio::sync::mpsc::unbounded_channel();
        let level = move |e| {
            if let AudioEv::Level(l) = e {
                emit(json!({"say": "level", "v": loud(l)}));
            }
        };
        let _open = audio::start(&Source::Mic(mic), tx, level);
        while !over.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(40));
            while sound.try_recv().is_ok() {}
        }
    });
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
        ("3p_login_app_membership_required", "当前账号无法访问上次绑定的应用注册。请点击「换个账号」重新注册，或改用 API Key", "This account can’t access the previously bound app registration. Choose “Use another account” to re-register, or use an API key"),
        ("不支持在第三方程序中使用订阅", "这个账号或工作区不能在其他程序里使用订阅。\n可以找管理员开通，或者换个账号", "The plan of this account or workspace can’t be used in other apps.\nAsk its admin, or use another account"),
        ("等待登录超时", "等了太久没有登录，请再试一次", "It took too long, please try again"),
        ("授权被拒绝", "你在网页上没有同意授权", "Access was not allowed in the browser"),
        ("未授权使用订阅", "没有同意使用订阅，请重新登录并同意", "Please sign in again and allow the use of the plan"),
        ("unsupported_country", "OpenAI 不支持当前网络所在的地区", "OpenAI does not support the region you are in"),
        ("无法连接登录服务", "连不上登录服务，请检查网络或代理", "No connection, check the network or the proxy"),
        ("另一个进程占用", "另一个 SayHand 正在登录", "Another SayHand is signing in"),
        ("无法监听本地端口", "本机收不到登录结果", "The result can’t be received"),
        ("登录结果", "登录结果没有通过检查，请再试一次", "The result could not be verified, please try again"),
    ];
    if let Some(k) = known.iter().find(|k| why.contains(k.0)) {
        return t(k.1, k.2).into();
    }
    t("登录失败，请再试一次", "Sign-in failed, please try again").into()
}

pub fn handle_message(json_str: &str) {
    let Some(app) = crate::android::runtime::app() else {
        complain("核心尚未就绪");
        return;
    };
    *app_slot().lock().unwrap() = Some(app.clone());
    let Ok(m) = serde_json::from_str::<Value>(json_str) else { return };
    let s = |k: &str| m[k].as_str().unwrap_or("");
    let (who, side) = (Who::named(s("who")), Side::named(s("side")));
    match s("do") {
        "ready" => {
            OPEN.store(true, Ordering::SeqCst);
            send_state(&app);
            let app2 = app.clone();
            app.runtime.spawn(async move {
                if called_anew(&app2).await {
                    emit(json!({"say": "full", "services": services(&app2)}));
                }
            });
        }
        "drawn" => {}
        "set" => {
            match app.accounts().set(s("id"), s("value")) {
                Ok(()) => {
                    app.speak();
                    app.changed(false);
                }
                Err(e) => complain(&format!("{e:#}")),
            }
            send_state(&app);
        }
        "reset" => {
            match app.accounts().reset() {
                Ok(()) => app.changed(false),
                Err(e) => complain(&format!("{e:#}")),
            }
            send_state(&app);
        }
        "connect" => {
            let (Some(who), Some(side), app2, key) = (who, side, app.clone(), s("key").to_string()) else { return };
            later(&app, async move {
                let (all, first) = (app2.accounts(), !app2.accounts().ready());
                match all.connect(side, who, &key).await {
                    Ok(()) => connected(&app2, side, who, first),
                    Err(why) => json!({"say": "failed", "why": why}),
                }
            });
        }
        "login" => {
            give_up();
            let fresh = m["fresh"].as_bool().unwrap_or(false);
            let app2 = app.clone();
            let h = later(&app, async move {
                let first = !app2.accounts().ready();
                let done = async {
                    let plan = chatgpt::login(fresh).await?;
                    if let Err(e) = plan.allowed().await {
                        let _ = chatgpt::logout().await;
                        return Err(e);
                    }
                    app2.accounts().signed_in()
                };
                match done.await {
                    Ok(()) => connected(&app2, Side::Work, Who::Plan, first),
                    Err(e) => {
                        let why = format!("{e:#}");
                        #[cfg(target_os = "android")]
                        crate::android::jni_bridge::log_error(&format!("chatgpt login failed: {why}"));
                        json!({"say": "failed", "why": why_not(&why), "cure": if other_account(&why) { "other" } else { "again" }})
                    }
                }
            });
            *doing_slot().lock().unwrap() = Some(h);
        }
        "cancel" => give_up(),
        "test" => {
            give_up();
            let (Some(side), app2, [id, url, key, model]) = (side, app.clone(), ["id", "url", "key", "model"].map(|k| s(k).to_string())) else { return };
            let h = later(&app, async move { tried(&app2, side, &id, &url, &key, &model).await });
            *doing_slot().lock().unwrap() = Some(h);
        }
        "models" => {
            if let Some(a) = asking_slot().lock().unwrap().take() {
                a.abort();
            }
            let (Some(side), n, app2, [id, url, key]) = (side, m["n"].clone(), app.clone(), ["id", "url", "key"].map(|k| s(k).to_string())) else { return };
            let h = later(&app, async move {
                json!({"say": "models", "n": n, "names": offered(&app2, side, &id, &url, &key).await.into_iter().map(|o| [o.id, o.full]).collect::<Vec<_>>()})
            });
            *asking_slot().lock().unwrap() = Some(h);
        }
        "use" => {
            let Some(side) = side else { return };
            let first = !app.accounts().ready();
            match app.accounts().enter(side, s("id"), s("name"), s("url"), s("key"), s("model")) {
                Ok(id) => {
                    if let Some(full) = m["full"].as_str() {
                        let _ = offers::keep(s("url"), s("model"), full);
                    }
                    let mut done = connected(&app, side, Who::Custom, first);
                    done["id"] = id.into();
                    emit(done);
                }
                Err(e) => emit(tested(false, &format!("{e:#}"), "")),
            }
        }
        "pick" => {
            let Some(side) = side else { return };
            match app.accounts().pick(side, s("id")) {
                Ok(()) => app.changed(false),
                Err(e) => complain(&format!("{e:#}")),
            }
            send_state(&app);
        }
        "rename" => {
            if let Err(e) = app.accounts().rename(s("id"), s("name")) {
                complain(&format!("{e:#}"));
            }
            send_state(&app);
        }
        "drop" => {
            match app.accounts().drop_service(s("id")) {
                Ok(used) => app.changed(used),
                Err(e) => complain(&format!("{e:#}")),
            }
            send_state(&app);
        }
        "cut" => {
            let (Some(who), app2) = (who, app.clone()) else { return };
            later(&app, async move {
                let _ = app2.accounts().cut(who).await;
                app2.changed(true);
                json!({"say": "state", "state": state_of(&app2, &["Android 麦克风".to_string()])})
            });
        }
        "paste" => emit(json!({"say": "_paste"})),
        "open" => show(s("what")),
        "agent" => emit(json!({"say": "_copy", "text": for_an_agent(&app.accounts().0.0)})),
        "prefs" => {
            let all = |k: &str| Some(m[k].as_array()?.iter().filter_map(|l| l.as_str().map(String::from)).collect::<Vec<_>>());
            let done = app.accounts().set_preferences(all("was").as_deref(), &all("now").unwrap_or_default());
            if let Err(e) = &done {
                complain(&format!("{e:#}"));
            }
            send_state(&app);
            if done.is_err() {
                emit(json!({"say": "unsaved"}));
            }
        }
        "forget" => {
            if let Err(e) = app.accounts().clear_history() {
                complain(&format!("{e:#}"));
            }
            send_state(&app);
        }
        "hear" => {
            *ear_slot().lock().unwrap() = None;
            if m["on"] == true {
                start_hear(&app);
            }
        }
        // Android uses customizable hardware voice hotkeys via a native picker dialog.
        "grab" => {
            emit(json!({"say": "key", "stop": true}));
            if m["on"].as_bool().unwrap_or(true) {
                emit(json!({"say": "_pick_hotkey"}));
            }
        }
        "finish" => {
            app.guided(None);
            close();
        }
        "close" => close(),
        _ => {}
    }
}
