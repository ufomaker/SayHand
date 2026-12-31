//! Unified Android runtime hosting the exact upstream `crate::app::App` + `crate::agent::Agent`
//! (Windows & macOS v0.3.0 parity).

use crate::agent::{Agent, Ev, Hearing, Opts, Parts};
use crate::app::{self, App};
use crate::audio::Source;
use crate::auth::Auth;
use crate::config::{self, Config};
use crate::executor::{self, Executor};
use crate::input_hook::{GuardEv, Touch};
use crate::ledger::Ledger;
use crate::log::Log;
use crate::memory::Memory;
use crate::overlay::Tip;
use crate::prompts::{self, Prompts};
use crate::{annotate, annotate_window, capture, chatgpt, conversation, displays, fast, frame, frame_history, hearing, input, key, keys, pointer_lease, probe, transcriber, vision, wire};
use anyhow::{Context, Result, anyhow};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
static APP: OnceLock<Mutex<Option<Arc<App>>>> = OnceLock::new();
static STARTED: AtomicBool = AtomicBool::new(false);
static WORK_TX: OnceLock<Mutex<Option<tokio::sync::mpsc::UnboundedSender<Ev>>>> = OnceLock::new();
static LAST_ERROR: OnceLock<Mutex<String>> = OnceLock::new();

fn last_error_slot() -> &'static Mutex<String> {
    LAST_ERROR.get_or_init(|| Mutex::new(String::new()))
}

pub fn set_last_error(msg: String) {
    if let Ok(mut g) = last_error_slot().lock() {
        *g = msg.clone();
    }
    crate::android::jni_bridge::log_error(&msg);
}

pub fn last_error() -> String {
    last_error_slot().lock().map(|g| g.clone()).unwrap_or_default()
}

fn rt() -> &'static tokio::runtime::Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("sayhand-rt")
            .build()
            .expect("create SayHand Tokio runtime")
    })
}

fn app_slot() -> &'static Mutex<Option<Arc<App>>> {
    APP.get_or_init(|| Mutex::new(None))
}

fn work_tx_slot() -> &'static Mutex<Option<tokio::sync::mpsc::UnboundedSender<Ev>>> {
    WORK_TX.get_or_init(|| Mutex::new(None))
}

pub fn app() -> Option<Arc<App>> {
    app_slot().lock().ok().and_then(|g| g.clone())
}

pub fn start(files_dir: &str) {
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let home_dir = PathBuf::from(files_dir);
    crate::android::jni_bridge::log_info(&format!("runtime::start files_dir={files_dir}"));
    crate::android::self_check::set_files_dir(files_dir.to_string());
    let handle = rt().handle().clone();
    let res = std::thread::Builder::new()
        .name("sayhand-app".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let a = app::start_android(home_dir, handle, |created| {
                    *app_slot().lock().unwrap() = Some(created);
                    crate::android::jni_bridge::log_info("runtime::app slot populated");
                });
                if let Some(a) = a {
                    *app_slot().lock().unwrap() = Some(a);
                }
                crate::android::jni_bridge::log_info("runtime::start_android exited");
            }));
            if let Err(payload) = outcome {
                let detail = payload
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_string())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "unknown panic payload".into());
                set_last_error(format!("sayhand-app panicked: {detail}"));
            }
        });
    if let Err(e) = res {
        set_last_error(format!("failed to spawn sayhand-app thread: {e}"));
    }
}

pub fn reload() {
    if let Some(a) = app() {
        a.changed(false);
    }
}

pub fn send_talk(down: bool) {
    if down {
        capture::request_fresh_if_needed(Duration::from_millis(500));
    }
    if let Some(tx) = work_tx_slot().lock().ok().and_then(|g| g.clone()) {
        let _ = tx.send(Ev::Guard(GuardEv::Talk(down)));
    } else if down {
        crate::android::jni_bridge::log_error("send_talk dropped: WORK_TX is None");
    }
}

pub fn send_text(text: &str) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    capture::request_fresh_if_needed(Duration::from_millis(500));
    if let Some(tx) = work_tx_slot().lock().ok().and_then(|g| g.clone()) {
        let _ = tx.send(Ev::Typed(crate::console_input::Typed::Line(trimmed.to_string())));
    } else {
        crate::android::jni_bridge::log_error("send_text dropped: WORK_TX is None");
        crate::ball::push_error_subtitle("引擎正在连接，请稍候重试");
    }
}

pub fn send_stop() {
    if let Some(tx) = work_tx_slot().lock().ok().and_then(|g| g.clone()) {
        let _ = tx.send(Ev::Guard(GuardEv::Stop));
    }
}

pub fn send_confirm(yes: bool) {
    if let Some(tx) = work_tx_slot().lock().ok().and_then(|g| g.clone()) {
        let _ = tx.send(Ev::Guard(if yes { GuardEv::Confirm } else { GuardEv::Refuse }));
    }
}

pub fn send_takeover(x: i32, y: i32) {
    if let Some(tx) = work_tx_slot().lock().ok().and_then(|g| g.clone()) {
        let _ = tx.send(Ev::Guard(GuardEv::Takeover(Touch::Button, Some((x, y)))));
    }
}

async fn authorize(cfg: &Config) -> Result<Auth> {
    let b = &cfg.provider;
    if b.auth == config::AuthMode::ApiKey {
        let key = cfg.key(&b.key_env);
        return Ok(Auth::Key(if b.api == config::Api::Custom { key.unwrap_or_else(|_| key::Key::none()) } else { key? }));
    }
    let p = chatgpt::Plan::open()?;
    if fast::doubted(&b.url, &b.model) {
        let p = p.clone();
        let _ = tokio::time::timeout(Duration::from_secs(5), tokio::spawn(async move { p.renew_early().await })).await;
    }
    Ok(Auth::Plan(p))
}

async fn own_service(cfg: &Config, auth: &Auth, http: &reqwest::Client) -> Result<Option<Arc<wire::Service>>> {
    let b = &cfg.provider;
    if b.api != config::Api::Custom {
        return Ok(None);
    }
    let found = match probe::kept(&b.url, &b.model) {
        Some(f) => f,
        None => {
            let f = probe::probe(http, &b.url, &b.model, Some(auth), |_| ()).await.map_err(|r| anyhow!("{}", r.text()))?;
            let _ = probe::keep(&f, &b.url, &b.model);
            f
        }
    };
    Ok(Some(Arc::new(found.service())))
}

async fn build_hearing(cfg: &Config, http: &reqwest::Client) -> Result<Hearing> {
    if let Some(live) = cfg.duplex() {
        let key = cfg.key(&live.key_env).with_context(|| format!("{} 需要 API key，ChatGPT 订阅不包含语音接口；也可以将 [hear] always 设为 false", live.model))?;
        return Ok(Hearing::Always { live, key, http: http.clone() });
    }
    let Some(to) = cfg.transcriber().map_err(anyhow::Error::msg)? else {
        return Ok(Hearing::Held(None));
    };
    if to.api == config::Api::Custom {
        let key = cfg.key(&to.key_env).unwrap_or_else(|_| key::Key::none());
        let own = match hearing::kept(&to.url, &to.model) {
            Some(h) => h,
            None => {
                let h = hearing::probe(http, &to.url, &to.model, Some(&Auth::Key(key.clone()))).await.map_err(|r| anyhow!("{}", r.text()))?;
                let _ = hearing::keep(&h, &to.url, &to.model);
                h
            }
        };
        let by = Arc::new(transcriber::Transcriber::new(to, key)?.by(Some(own)));
        return Ok(if cfg.hears_all() { Hearing::Open(by) } else { Hearing::Held(Some(by)) });
    }
    if cfg.hears_all() {
        let key = cfg.key(&to.key_env).context("不按键说话需要转写服务的 key；也可以将 [hear] always 设为 false")?;
        return Ok(Hearing::Open(Arc::new(transcriber::Transcriber::new(to, key)?)));
    }
    Ok(Hearing::Held(cfg.key(&to.key_env).ok().and_then(|k| transcriber::Transcriber::new(to, k).ok().map(Arc::new))))
}

/// Unified `crate::run(...)` implementation for Android — wires `AndroidInput` + `capture::frame_store()`
/// + `audio` PCM channel straight into the EXACT upstream `Agent` loop!
pub async fn run_engine(mut cfg: Config, prompts: Prompts, face: Option<Arc<App>>) -> Result<()> {
    crate::android::jni_bridge::log_info("run_engine: begin");
    let dir = PathBuf::from(&cfg.log.dir);
    let log = Log::start(&cfg.log)?;
    let auth = authorize(&cfg).await?;
    crate::android::jni_bridge::log_info("run_engine: authorize ok");
    let ledger = Ledger::open(&dir.join("costs.jsonl"), cfg.budget.clone(), cfg.provider.price.clone())?.on_plan(auth.plan().is_some());
    let http = vision::client()?;
    let service = own_service(&cfg, &auth, &http).await?;
    if let Some(s) = &service {
        cfg.model.quick &= !s.thinks;
        if s.places == wire::Places::Thousandths {
            cfg.provider.small_height = 0;
        }
    }
    let hearing = build_hearing(&cfg, &http).await?;
    crate::android::jni_bridge::log_info("run_engine: hearing ok");
    let whole = matches!(hearing, Hearing::Held(_));
    let talk = matches!(hearing, Hearing::Held(Some(_)));
    let store = capture::frame_store();
    if cfg.model.film {
        store.film();
    }
    let all = displays::list();
    let now = displays::front(&all);
    let view = Arc::new(displays::View::at_the_mouse(all, now));
    let _cap = capture::start(store.clone(), cfg.screen.fps, view.clone());
    let screens = view.displays().len() > 1;
    let line = Some(match cfg.provider.api {
        config::Api::OpenAi => conversation::Line::new(&cfg.provider.at("responses"), auth.clone(), log.clone()).on_one_lane(auth.plan().is_some()),
        config::Api::DeepSeek | config::Api::Custom => conversation::Line::telling_all(cfg.provider.clone(), auth.clone(), log.clone(), http.clone()).at_service(service),
    });
    let memory = Memory::usual(cfg.memory.keep_days);
    let case = prompts::Case {
        screens,
        small: cfg.provider.small_height > 0,
        parts: cfg.provider.api != config::Api::OpenAi,
        twice: cfg.provider.second_look,
        precise: cfg.provider.precise,
        ahead: whole && talk,
        ask_first: cfg.session.ask_first,
        elevated: false,
        whole,
        film: cfg.model.film,
        open_task: cfg.live.open_task,
        memory: memory.is_some(),
        records: memory.as_ref().is_some_and(|m| m.records()),
        english: cfg.lang() == config::Lang::En,
        short_wait: cfg.looks_early(),
        wipe_step: cfg.wipes_along(),
    };
    let vision = Arc::new(vision::Vision {
        http,
        auth,
        provider: cfg.provider.clone(),
        quality: cfg.screen.jpeg_quality,
        prompts: Arc::new(prompts),
        case,
        line,
    });
    let generation = Arc::new(AtomicU64::new(1));
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    *work_tx_slot().lock().unwrap() = Some(tx.clone());

    let body: Box<dyn input::InputSink> = Box::new(crate::android::input::AndroidInput::default());
    let rest = Duration::from_secs_f64(cfg.mouse.rest_s);
    let tip = match &face {
        Some(a) => {
            a.ball.pointer(cfg.mouse.size as i32, rest);
            Tip::new(a.ball.clone(), rest)
        }
        None => Tip::default(),
    };
    let ours = |store: &Arc<frame::FrameStore>| {
        let store = store.clone();
        move |areas: &[annotate::Rf]| {
            let r = |a: &annotate::Rf| frame::Rect { x0: a[0].floor() as i32, y0: a[1].floor() as i32, x1: a[2].ceil() as i32, y1: a[3].ceil() as i32 };
            store.set_ours(&areas.iter().map(r).collect::<Vec<_>>())
        }
    };
    let ink = annotate::Ink::start(
        || Ok(Box::new(annotate_window::Canvas::new()?)),
        ours(&store),
        tip.clone(),
    )
    .unwrap_or_else(|_| annotate::Ink::unseen(ours(&store)));
    let lease = Arc::new(pointer_lease::Lease::default());
    let next = Arc::new(executor::Next::default());
    let (jobs, jobs_rx) = std::sync::mpsc::channel();
    let exec_tx = tx.clone();
    let ms = Duration::from_millis;
    let exec = Executor {
        body,
        tip: tip.clone(),
        marks: ink.watch.clone(),
        lease: lease.clone(),
        still: ms(cfg.mouse.still_ms),
        patience: ms(cfg.mouse.patience_ms),
        store: store.clone(),
        speed: cfg.mouse.speed,
        paces: (&cfg.mouse).into(),
        letter: cfg.keyboard.letter_ms,
        settle: frame::Settle { first: ms(cfg.screen.first_change_ms), quiet: ms(cfg.screen.quiet_ms), max: ms(cfg.screen.max_settle_ms) },
        stroke: ms(cfg.mouse.stroke_ms),
        generation: generation.clone(),
        reserved: vec![],
        aimed: None,
        practice: false,
        last_press: std::time::Instant::now(),
        hurried: false,
        rested: false,
        drifted: false,
        notes: Default::default(),
        next: next.clone(),
        follows: false,
        grip: executor::Grip::default(),
        search: false,
        eager: cfg.first_look(),
        short: cfg.looks_early(),
        closer: cfg.provider.precise.then(|| vision.closer(view.clone(), ledger.clone(), log.clone())),
        look: None,
        caret_license: None,
    };
    let executor = std::thread::Builder::new()
        .name("sayhand-exec".into())
        .spawn(move || exec.run(jobs_rx, move |o| drop(exec_tx.send(Ev::Executed(o)))))
        .context("spawn executor")?;

    let pages = frame_history::Pages::start(store.clone(), input::real_front_title);
    let opts = Opts {
        source: Source::Mic("Android 麦克风".into()),
        sim: None,
        execute: true,
        early_audio: false,
        once: None,
        autostart: true,
        mic: "Android 麦克风".into(),
        touch: Default::default(),
        say: Default::default(),
    };
    if let Some(a) = &face {
        a.up(
            tx.clone(),
            match &hearing {
                Hearing::Always { .. } | Hearing::Open(_) => app::Heard::Always,
                Hearing::Held(Some(_)) => app::Heard::Key(keys::pretty(&cfg.hotkeys.talk)),
                Hearing::Held(None) => app::Heard::Typing,
            },
        );
        a.ball.engine(crate::ball::Engine::On);
    }
    crate::android::jni_bridge::log_info("run_engine: agent up");
    let number = generation.clone();
    executor::until_let_go(
        Agent::new(Parts { cfg, view, log, ledger, vision, store, pages, generation, next, tip, jobs, tx, ink, opts, hearing, memory }).run(rx),
        number,
        executor,
    )
    .await;
    *work_tx_slot().lock().unwrap() = None;
    crate::android::jni_bridge::log_info("run_engine: exited");
    Ok(())
}
