//! Android state bridge mirroring `src/ball.rs` (`Ball`, `Engine`, `Wish`).
//! Holds the latest `Front` (`Face`, `Note`, `Trouble`) + `Engine` state
//! in memory so Kotlin `MainActivity`, `FloatingBallService`, and `SubtitleOverlay`
//! render the exact same core state machine as Windows & macOS v0.3.0.

use crate::overlay::{Bar, Pointer, Press};
use crate::trouble::Trouble;
use crate::ui::{Face, Front};
use serde_json::json;
use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub enum Engine {
    Off,
    Starting,
    On,
    Trouble { text: String, button: String, why: String },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Wish {
    Press(Press),
    Mend(Trouble),
    Line(String),
}

#[derive(Clone, Debug)]
struct Snapshot {
    engine: String,
    engine_text: String,
    engine_button: String,
    engine_why: String,
    face: Face,
    bar_text: String,
    bar_stop: bool,
    bar_moves: bool,
    reply_text: String,
    trouble_text: String,
    hint: String,
    hidden: bool,
    pointer_x: i32,
    pointer_y: i32,
    action_label: String,
    action_at: Option<Instant>,
    thinking: bool,
    acting: bool,
    heard_text: String,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            engine: "off".into(),
            engine_text: String::new(),
            engine_button: String::new(),
            engine_why: String::new(),
            face: Face::default(),
            bar_text: String::new(),
            bar_stop: false,
            bar_moves: false,
            reply_text: String::new(),
            trouble_text: String::new(),
            hint: String::new(),
            hidden: false,
            pointer_x: -1,
            pointer_y: -1,
            action_label: String::new(),
            action_at: None,
            thinking: false,
            acting: false,
            heard_text: String::new(),
        }
    }
}

pub fn set_action_label(label: impl Into<String>) {
    if let Ok(mut s) = snap_slot().lock() {
        s.action_label = label.into();
        s.action_at = Some(Instant::now());
    }
}

pub fn set_work_phase(thinking: bool, acting: bool) {
    if let Ok(mut s) = snap_slot().lock() {
        s.thinking = thinking;
        s.acting = acting;
        if !thinking && !acting {
            s.action_label.clear();
            s.action_at = None;
        }
    }
}

pub fn set_heard_text(text: &str) {
    if let Ok(mut s) = snap_slot().lock() {
        s.heard_text = text.trim().to_string();
    }
}

static STATE: OnceLock<Mutex<Snapshot>> = OnceLock::new();
static SUBTITLES: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();

fn snap_slot() -> &'static Mutex<Snapshot> {
    STATE.get_or_init(|| Mutex::new(Snapshot::default()))
}

fn sub_slot() -> &'static Mutex<VecDeque<String>> {
    SUBTITLES.get_or_init(|| Mutex::new(VecDeque::new()))
}

pub fn push_error_subtitle(text: &str) {
    push_subtitle("error", text);
}

fn push_subtitle(kind: &str, text: &str) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    let item = json!({ "kind": kind, "text": trimmed }).to_string();
    if let Ok(mut q) = sub_slot().lock() {
        if q.len() >= 16 {
            q.pop_front();
        }
        q.push_back(item);
    }
}

pub fn set_reply_text(text: &str) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    if let Ok(mut s) = snap_slot().lock() {
        s.reply_text = trimmed.to_string();
    }
    push_subtitle("reply", trimmed);
}

pub fn drain_subtitles_json() -> String {
    let mut out = Vec::new();
    if let Ok(mut q) = sub_slot().lock() {
        while let Some(item) = q.pop_front() {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&item) {
                out.push(v);
            }
        }
    }
    serde_json::Value::Array(out).to_string()
}

pub fn status_json() -> String {
    let s = snap_slot().lock().map(|g| g.clone()).unwrap_or_default();
    let runtime_err = crate::android::runtime::last_error();
    let engine = if s.engine == "off" && !runtime_err.is_empty() {
        "trouble"
    } else {
        s.engine.as_str()
    };
    let engine_text = if s.engine_text.is_empty() && !runtime_err.is_empty() {
        runtime_err.as_str()
    } else {
        s.engine_text.as_str()
    };
    let recent_action = s.action_at.is_some_and(|t| t.elapsed() <= Duration::from_millis(1400));
    let phase = if s.acting || (s.bar_stop && recent_action) {
        "acting"
    } else if s.thinking || s.bar_stop {
        "thinking"
    } else {
        "idle"
    };
    let action_label = if !s.action_label.is_empty() {
        s.action_label.as_str()
    } else {
        s.bar_text.as_str()
    };
    json!({
        "engine": engine,
        "engine_text": engine_text,
        "engine_button": s.engine_button,
        "engine_why": s.engine_why,
        "live": s.face.live,
        "open": s.face.open,
        "up": s.face.up,
        "off": s.face.off,
        "question": s.face.question,
        "bar_text": s.bar_text,
        "bar_stop": s.bar_stop,
        "bar_moves": s.bar_moves,
        "phase": phase,
        "action_label": action_label,
        "heard_text": s.heard_text,
        "reply_text": s.reply_text,
        "trouble_text": s.trouble_text,
        "hint": s.hint,
        "hidden": s.hidden,
        "pointer_x": s.pointer_x,
        "pointer_y": s.pointer_y,
    })
    .to_string()
}

#[derive(Clone, Debug, Default)]
pub struct Ball;

impl Ball {
    pub fn engine(&self, e: Engine) {
        if let Ok(mut s) = snap_slot().lock() {
            match e {
                Engine::Off => {
                    s.engine = "off".into();
                    s.engine_text.clear();
                    s.engine_button.clear();
                    s.engine_why.clear();
                }
                Engine::Starting => {
                    s.engine = "starting".into();
                    s.engine_text.clear();
                    s.engine_button.clear();
                    s.engine_why.clear();
                }
                Engine::On => {
                    s.engine = "on".into();
                    s.engine_text.clear();
                    s.engine_button.clear();
                    s.engine_why.clear();
                }
                Engine::Trouble { text, button, why } => {
                    s.engine = "trouble".into();
                    s.engine_text = text.clone();
                    s.engine_button = button;
                    s.engine_why = why;
                    drop(s);
                    if text != "未连接账号" && text != "No account" {
                        push_subtitle("error", &text);
                    }
                }
            }
        }
    }

    pub fn told(&self, f: Front) {
        let mut sub: Option<(&'static str, String)> = None;
        if let Ok(mut s) = snap_slot().lock() {
            match f {
                Front::Face(face) => {
                    s.face = face;
                    if s.engine == "starting" {
                        s.engine = "on".into();
                    }
                }
                Front::Note(text) => {
                    s.reply_text = text.clone();
                    if !text.trim().is_empty() {
                        sub = Some(("reply", text));
                    }
                }
                Front::Trouble(Some(t)) => {
                    let msg = t.text();
                    s.trouble_text = msg.clone();
                    if !msg.trim().is_empty() {
                        sub = Some(("error", msg));
                    }
                }
                Front::Trouble(None) => {
                    s.trouble_text.clear();
                }
            }
        }
        if let Some((kind, text)) = sub {
            push_subtitle(kind, &text);
        }
    }

    pub fn pressed(&self, _p: Press) {}

    pub fn hint(&self, text: &str) {
        if let Ok(mut s) = snap_slot().lock() {
            s.hint = text.to_string();
        }
    }

    pub fn hide(&self, yes: bool) {
        if let Ok(mut s) = snap_slot().lock() {
            s.hidden = yes;
        }
    }

    pub fn from(&self, _mid: (f32, f32), _side: f32) {}

    pub fn pointer(&self, _size: i32, _rest: Duration) {}

    pub fn quit(&self) {}
}

impl Pointer for Ball {
    fn at(&self, x: i32, y: i32) {
        if let Ok(mut s) = snap_slot().lock() {
            s.pointer_x = x;
            s.pointer_y = y;
        }
        crate::android::input::pointer_move(x, y);
    }

    fn press(&self) {
        let (x, y) = snap_slot().lock().map(|s| (s.pointer_x, s.pointer_y)).unwrap_or((-1, -1));
        if x >= 0 && y >= 0 {
            crate::android::input::pointer_press(x, y);
        }
    }

    fn stay(&self) {}

    fn leave(&self) {
        if let Ok(mut s) = snap_slot().lock() {
            s.pointer_x = -1;
            s.pointer_y = -1;
        }
        crate::android::input::pointer_hide();
    }

    fn bar(&self, bar: Option<Bar>) {
        if let Ok(mut s) = snap_slot().lock() {
            match bar {
                Some(b) => {
                    s.bar_text = b.text;
                    s.bar_stop = b.stop;
                    s.bar_moves = b.moves;
                }
                None => {
                    s.bar_text.clear();
                    s.bar_stop = false;
                    s.bar_moves = false;
                }
            }
        }
    }
}
