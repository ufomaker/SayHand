//! Android screenshot -> main model -> AccessibilityService closed-loop planner.
//!
//! Aligned with upstream SayHand desktop optimizations and round-2 open-source learnings:
//! - Reused HTTP keep-alive pool + WebSocket `conversation::Line` long-connection reuse
//!   (with `on_one_lane(true)` no-`stream_id` single-lane handling for ChatGPT plans, upstream `38e161b`).
//! - Real `twice` dual-dispatch racing to cut tail latency on non-subscription APIs.
//! - `look_closer` on-demand crop zoom + automatic `pressed` red-ring zoom when a tap caused no change
//!   (reusing `crate::crops::Whole`, marked `conversation::ONCE` so transient images are not re-sent).
//! - Opt-in `precise_click` pre-tap enlarged verification (`dab3b09`, off by default) with `not_here` rejection.
//! - Enforced `budget_daily_usd` / `budget_total_usd` hard limits via shared `crate::ledger::Ledger::hold`.
//! - `keep_tokens` context cap + `CLEARING_SHARE` (85%) compaction signal.
//! - `FrameStore` static-screen / target-region diffing (`differs` / `region_changed`).
//! - Hybrid perception (`ui_tree_text` compact accessibility summary, inspired by Mobilerun/MobileUse).
//! - Programmatic sensitive-action guard (`confirm_sensitive`, inspired by Open-AutoGLM).
//! - Mid-task `meanwhile_note` voice injection.

use crate::android::{displays, settings, voice};
use crate::auth::Auth;
use crate::chatgpt;
use crate::config::{Budget, OPENAI_URL, Price, at};
use crate::conversation::{self, Line, ONCE};
use crate::crops::{View, Whole};
use crate::frame::{Frame, FrameStore, Rect, to_native};
use crate::key::Key;
use crate::ledger::{Hold, Ledger, token_cost};
use crate::log::Log;
use anyhow::{Context, Result, bail};
use base64::Engine;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

/// Hard wall-clock timeout for a single planning call so a stalled model can never freeze the loop.
pub const STEP_TIMEOUT: Duration = Duration::from_secs(35);
/// Timeout for an opt-in pre-tap `precise_click` enlarged verification (`dab3b09`).
const SECOND_LOOK_TIMEOUT: Duration = Duration::from_secs(6);
/// Pixel tolerance below which a pre-tap refinement does not move the target (upstream `HAIR`).
const PRECISE_HAIR_PX: i32 = 4;
/// Upstream `9abd531` / `dab3b09`: reject pressing where an enlarged look did not find the target.
const SAME_PLACE: i32 = 12;
const NOT_THERE_MOST: usize = 2;
const MAX_UPLOAD_HEIGHT: u32 = 600;
const HYBRID_UPLOAD_HEIGHT: u32 = 1080;
const PORTRAIT_FAST_MAX_W: u32 = 512;
const PORTRAIT_FAST_MAX_H: u32 = 1024;
const JPEG_QUALITY: u8 = 68;
/// Aligned with upstream SayHand default `[screen].jpeg_quality` (85) for hybrid GPT escalation.
pub const UPSTREAM_HD_JPEG_QUALITY: u8 = crate::minicpm_duplex::UPSTREAM_DEFAULT_JPEG_QUALITY;
/// Upstream `CLEARING_SHARE`: warn the model before context compaction resets the session.
const CLEARING_SHARE: f64 = 0.85;
const KEEP_TOKENS_OPENAI: u64 = 32_000;
const KEEP_TOKENS_DEEPSEEK: u64 = 48_000;
const WS_CONNECT_WAIT: Duration = Duration::from_millis(1200);
const SESSION_IDLE_RESET: Duration = Duration::from_secs(180);
const MAX_UI_TREE_CHARS: usize = 1000;
const MAX_ACT_STEPS: usize = 5;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum AndroidDecision {
    OpenApp {
        name: String,
        #[serde(default)]
        reason: String,
    },
    Tap {
        x: i32,
        y: i32,
        #[serde(default)]
        target: String,
        #[serde(default)]
        reason: String,
    },
    LongPress {
        x: i32,
        y: i32,
        #[serde(default = "default_long_press_ms")]
        duration_ms: u64,
        #[serde(default)]
        reason: String,
    },
    Swipe {
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        #[serde(default = "default_swipe_ms")]
        duration_ms: u64,
        #[serde(default)]
        reason: String,
    },
    InputText {
        text: String,
        #[serde(default)]
        x: Option<i32>,
        #[serde(default)]
        y: Option<i32>,
        #[serde(default)]
        reason: String,
    },
    PressKey {
        /// "back" | "home" | "recents" | "enter"
        key: String,
        #[serde(default)]
        reason: String,
    },
    LookCloser {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        #[serde(default)]
        reason: String,
    },
    Wait {
        #[serde(default = "default_wait_ms")]
        ms: u64,
        #[serde(default)]
        reason: String,
    },
    Annotate {
        #[serde(default)]
        id: String,
        /// "circle" | "box" | "arrow" | "line" | "text"
        shape: String,
        #[serde(default)]
        x0: i32,
        #[serde(default)]
        y0: i32,
        #[serde(default)]
        x1: i32,
        #[serde(default)]
        y1: i32,
        #[serde(default)]
        points: Vec<[i32; 2]>,
        #[serde(default)]
        text: String,
        #[serde(default = "default_annotate_color")]
        color: String,
        #[serde(default = "default_annotate_stay")]
        stay: String,
        #[serde(default)]
        reason: String,
    },
    ClearAnnotations {
        #[serde(default)]
        id: String,
        #[serde(default)]
        reason: String,
    },
    Done {
        #[serde(default)]
        summary: String,
    },
    Fail {
        #[serde(default)]
        reason: String,
    },
}

fn default_long_press_ms() -> u64 {
    600
}
fn default_swipe_ms() -> u64 {
    350
}
fn default_wait_ms() -> u64 {
    900
}
fn default_annotate_color() -> String {
    "violet".into()
}
fn default_annotate_stay() -> String {
    "long".into()
}

#[derive(Clone, Debug, Serialize)]
pub struct StepResponse {
    pub ok: bool,
    pub cancelled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision: Option<AndroidDecision>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<AndroidDecision>,
    pub steps_count: usize,
    pub model: String,
    pub api: String,
    /// Actual transport used: "ws_multilane" | "ws_one_lane" | "http_responses" | "http_chat"
    pub transport: String,
    pub tier: String,
    pub ms: u64,
    pub encode_ms: u64,
    pub ws_wait_ms: u64,
    pub model_ms: u64,
    pub first_step_ms: u64,
    pub sent_w: u32,
    pub sent_h: u32,
    pub native_w: u32,
    pub native_h: u32,
    pub image_kb: usize,
    pub kb: usize,
    pub hedged_twice: bool,
    pub needs_confirm: bool,
    pub refined_miss: bool,
    pub budget_blocked: bool,
    pub closer_attached: bool,
    pub pressed_ring_attached: bool,
    /// When true and the step took effect, the task completes without an extra `done` VLM roundtrip.
    pub finish: bool,
    pub finish_summary: String,
    /// Whether the request continued an existing WS `previous_response_id` session without re-sending history.
    pub ws_reused: bool,
    /// Whether a complex `think` request bypassed single-lane WS (`38e161b`).
    pub off_lane_think: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub precise_moved: Option<[i32; 2]>,
    pub tokens_used: u64,
    pub cached_tokens: u64,
    pub error: String,
}

impl StepResponse {
    fn err(msg: String, cancelled: bool) -> Self {
        Self {
            ok: false,
            cancelled,
            decision: None,
            steps: Vec::new(),
            steps_count: 0,
            model: String::new(),
            api: String::new(),
            transport: String::new(),
            tier: String::new(),
            ms: 0,
            encode_ms: 0,
            ws_wait_ms: 0,
            model_ms: 0,
            first_step_ms: 0,
            sent_w: 0,
            sent_h: 0,
            native_w: 0,
            native_h: 0,
            image_kb: 0,
            kb: 0,
            hedged_twice: false,
            needs_confirm: false,
            refined_miss: false,
            budget_blocked: false,
            closer_attached: false,
            pressed_ring_attached: false,
            finish: false,
            finish_summary: String::new(),
            ws_reused: false,
            off_lane_think: false,
            precise_moved: None,
            tokens_used: 0,
            cached_tokens: 0,
            error: settings::redact_text(&msg),
        }
    }

    fn budget_err(msg: String) -> Self {
        let mut r = Self::err(msg, false);
        r.budget_blocked = true;
        r
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ScreenDiff {
    pub has_before: bool,
    pub screen_changed: bool,
    pub region_changed: bool,
}

/// Persistent session state across steps of a task.
struct SessionState {
    config_sig: String,
    cached_plan: Option<Arc<chatgpt::Plan>>,
    line: Option<Line>,
    ws_single_lane: bool,
    /// When true, omit `"service_tier": "fast"` for the current `config_sig`.
    plain_tier: bool,
    last_conn: Option<u64>,
    last_response_id: Option<String>,
    last_call_id: Option<String>,
    last_lane: Option<String>,
    last_activity_at: Option<Instant>,
    tokens_used: u64,
    cleared_warned: bool,
    /// Enlarged crop requested by the model via `look_closer` (in `sent` coordinates).
    pending_closer: Option<[i32; 4]>,
    /// Last tap coordinate in native screen coordinates for `pressed` red-ring zoom.
    last_tap_native: Option<(i32, i32)>,
    /// Timestamp when the last mutating action began (for `FrameStore::settle`).
    last_action_start: Option<Instant>,
    /// Frame captured right before the last gesture for static-screen / target-region diffing.
    pre_action_frame: Option<Arc<Frame>>,
    /// Dedicated diff detector instance (independent from live capture store).
    diff_store: FrameStore,
    /// Coordinates where an enlarged pre-tap look did not find the target (`9abd531`).
    not_there: Vec<(i32, i32)>,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            config_sig: String::new(),
            cached_plan: None,
            line: None,
            ws_single_lane: false,
            plain_tier: false,
            last_conn: None,
            last_response_id: None,
            last_call_id: None,
            last_lane: None,
            last_activity_at: None,
            tokens_used: 0,
            cleared_warned: false,
            pending_closer: None,
            last_tap_native: None,
            last_action_start: None,
            pre_action_frame: None,
            diff_store: FrameStore::default(),
            not_there: Vec::new(),
        }
    }
}

impl SessionState {
    fn insists(&self, p: (i32, i32)) -> bool {
        let near = |q: &(i32, i32)| (q.0 - p.0).abs().max((q.1 - p.1).abs()) <= SAME_PLACE;
        self.not_there.iter().any(near) || self.not_there.len() >= NOT_THERE_MOST
    }

    fn reset_conversation(&mut self) {
        self.last_conn = None;
        self.last_response_id = None;
        self.last_call_id = None;
        self.last_lane = None;
        self.last_activity_at = None;
        self.tokens_used = 0;
        self.cleared_warned = false;
    }

    fn reset_task_keep_conversation(&mut self) {
        self.pending_closer = None;
        self.last_tap_native = None;
        self.last_action_start = None;
        self.pre_action_frame = None;
        self.not_there.clear();
    }

    fn reset_task(&mut self) {
        self.reset_conversation();
        self.reset_task_keep_conversation();
    }
}

struct StreamQueueState {
    events: VecDeque<String>,
    closed: bool,
    emitted_step: bool,
}

struct StreamChannel {
    state: Mutex<StreamQueueState>,
    cv: Condvar,
}

impl StreamChannel {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(StreamQueueState {
                events: VecDeque::new(),
                closed: false,
                emitted_step: false,
            }),
            cv: Condvar::new(),
        })
    }

    fn push_event(&self, json_str: String, is_step: bool) {
        if let Ok(mut st) = self.state.lock() {
            if st.closed {
                return;
            }
            if is_step {
                st.emitted_step = true;
            }
            st.events.push_back(json_str);
            self.cv.notify_one();
        }
    }

    fn has_emitted_step(&self) -> bool {
        self.state.lock().map(|st| st.emitted_step).unwrap_or(false)
    }

    fn close(&self) {
        if let Ok(mut st) = self.state.lock() {
            st.closed = true;
            self.cv.notify_all();
        }
    }

    fn poll(&self, timeout: Duration) -> String {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ev) = st.events.pop_front() {
            return ev;
        }
        if st.closed {
            return r#"{"type":"closed"}"#.into();
        }
        let (mut st, _) = self
            .cv
            .wait_timeout_while(st, timeout, |s| s.events.is_empty() && !s.closed)
            .unwrap_or_else(|e| e.into_inner());
        if let Some(ev) = st.events.pop_front() {
            ev
        } else if st.closed {
            r#"{"type":"closed"}"#.into()
        } else {
            r#"{"type":"timeout"}"#.into()
        }
    }
}

static STEP_GEN: AtomicU64 = AtomicU64::new(0);
static ACTIVE_CANCEL: OnceLock<Mutex<Option<(u64, oneshot::Sender<()>)>>> = OnceLock::new();
static ACTIVE_STREAM: OnceLock<Mutex<Option<(u64, Arc<StreamChannel>)>>> = OnceLock::new();
static SHARED_HTTP: OnceLock<reqwest::Client> = OnceLock::new();
static SHARED_LEDGER: OnceLock<Mutex<(String, Ledger)>> = OnceLock::new();
static SESSION: OnceLock<Mutex<SessionState>> = OnceLock::new();

fn cancel_slot() -> &'static Mutex<Option<(u64, oneshot::Sender<()>)>> {
    ACTIVE_CANCEL.get_or_init(|| Mutex::new(None))
}

fn stream_slot() -> &'static Mutex<Option<(u64, Arc<StreamChannel>)>> {
    ACTIVE_STREAM.get_or_init(|| Mutex::new(None))
}

fn session_slot() -> &'static Mutex<SessionState> {
    SESSION.get_or_init(|| Mutex::new(SessionState::default()))
}

fn shared_http() -> Result<reqwest::Client> {
    if let Some(c) = SHARED_HTTP.get() {
        return Ok(c.clone());
    }
    let client = crate::proxy::client()
        .redirect(reqwest::redirect::Policy::none())
        .pool_max_idle_per_host(4)
        .pool_idle_timeout(Duration::from_secs(90))
        .tcp_keepalive(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(12))
        .timeout(STEP_TIMEOUT)
        .build()?;
    let _ = SHARED_HTTP.set(client.clone());
    Ok(client)
}

/// Cancels any in-flight model planning step immediately.
/// Reuses shared upstream `crate::phrases` rules for Android stop/confirm/turned_around detection.
pub fn check_phrases_json(utterance: &str, added_len: usize) -> String {
    let is_stop = crate::phrases::is_stop(utterance);
    let ends_in_stop = crate::phrases::ends_in_stop(utterance);
    let is_confirm = crate::phrases::is_confirm(utterance);
    let is_refuse = crate::phrases::is_refusal(utterance);
    let turned_around = added_len > 0 && crate::phrases::turned_around(utterance, added_len.min(utterance.len()));
    json!({
        "is_stop": is_stop,
        "ends_in_stop": ends_in_stop,
        "is_confirm": is_confirm,
        "is_refuse": is_refuse,
        "turned_around": turned_around,
    })
    .to_string()
}

/// Upstream `38e161b`: on a single-lane ChatGPT subscription WS, a request that needs deeper
/// thinking must be asked separately over HTTP so the WS conversation lane stays intact.
pub fn should_ask_off_lane(single_lane: bool, think: bool) -> bool {
    single_lane && think
}

fn is_deepseek(base_url: &str, model: &str) -> bool {
    let u = base_url.to_ascii_lowercase();
    let m = model.to_ascii_lowercase();
    u.contains("deepseek") || m.contains("deepseek")
}

pub fn is_service_tier_error(msg: &str) -> bool {
    msg.to_ascii_lowercase().contains("service_tier")
}

pub fn is_stream_id_error(msg: &str) -> bool {
    msg.to_ascii_lowercase().contains("stream_id")
}

fn has_complex_plan_keywords(task: &str) -> bool {
    let lower = task.to_ascii_lowercase();
    const KEYWORDS: &[&str] = &[
        "如果", "并且", "对比", "比较", "分别", "先", "再", "然后", "筛选", "挑选", "综合",
        "if ", "then ", "compare", "contrast",
    ];
    KEYWORDS.iter().any(|k| lower.contains(k))
}

fn is_repeated_stuck(history_json: &str) -> bool {
    history_json.contains("未变化×")
}

/// Tight think gate: keep normal steps fast (`effort: "none"`); escalate to `effort: "low"`
/// only for voice corrections, repeated stuckness, or long complex Step 1 planning tasks.
pub fn step_needs_think(
    task: &str,
    step: u32,
    _prev_unmoved: bool,
    repeated_stuck: bool,
    meanwhile_note: &str,
) -> bool {
    if !meanwhile_note.trim().is_empty() {
        return true;
    }
    if repeated_stuck {
        return true;
    }
    step == 1 && task.chars().count() >= 56 && has_complex_plan_keywords(task)
}

/// Clears cached ChatGPT OAuth handle and WebSocket connection after login/logout.
pub fn invalidate_auth_cache() {
    if let Ok(mut s) = session_slot().lock() {
        s.cached_plan = None;
        s.line = None;
        s.plain_tier = false;
        s.ws_single_lane = false;
        s.reset_conversation();
    }
}

/// Exact upload dimensions matching screenshot encoding so Kotlin's `dumpCompactUiTree`
/// scales node bounds using the identical aspect/size math.
/// Normal portrait mobile screenshots are capped to `512x1024` (fits in 2 OpenAI vision tiles).
pub fn compute_upload_dimensions(frame_w: u32, frame_h: u32, max_edge: u32) -> (u32, u32) {
    if frame_w == 0 || frame_h == 0 {
        return (0, 0);
    }
    if max_edge <= MAX_UPLOAD_HEIGHT && frame_h > frame_w {
        let k = (PORTRAIT_FAST_MAX_W as f64 / frame_w as f64)
            .min(PORTRAIT_FAST_MAX_H as f64 / frame_h as f64)
            .min(1.0);
        let w = (((frame_w as f64 * k).round() as u32) & !1).max(2);
        let h = (((frame_h as f64 * k).round() as u32) & !1).max(2);
        return (w, h);
    }
    let most = max_edge as f64 * max_edge as f64 * 16.0 / 9.0;
    let k = (most / (frame_w as f64 * frame_h as f64)).sqrt().min(1.0);
    (
        (frame_w as f64 * k).round().max(1.0) as u32,
        (frame_h as f64 * k).round().max(1.0) as u32,
    )
}

pub fn upload_max_height(is_hybrid: bool) -> u32 {
    if is_hybrid {
        HYBRID_UPLOAD_HEIGHT
    } else {
        MAX_UPLOAD_HEIGHT
    }
}

/// Converts a coordinate from display native pixel space to captured frame pixel space.
pub fn native_to_frame(nx: i32, ny: i32, native: (u32, u32), frame: (u32, u32)) -> (i32, i32) {
    let f = |v: i32, n: u32, fr: u32| -> i32 {
        if n == 0 || fr == 0 {
            return v.max(0);
        }
        ((v as f64 * fr as f64) / n as f64)
            .round()
            .clamp(0.0, fr.saturating_sub(1) as f64) as i32
    };
    (f(nx, native.0, frame.0), f(ny, native.1, frame.1))
}

/// Converts a coordinate from captured frame pixel space to display native pixel space.
pub fn frame_to_native(fx: i32, fy: i32, frame: (u32, u32), native: (u32, u32)) -> (i32, i32) {
    let f = |v: i32, fr: u32, n: u32| -> i32 {
        if fr == 0 || n == 0 {
            return v.max(0);
        }
        ((v as f64 * n as f64) / fr as f64)
            .round()
            .clamp(0.0, n.saturating_sub(1) as f64) as i32
    };
    (f(fx, frame.0, native.0), f(fy, frame.1, native.1))
}

/// Extracts the latest step outcome from a JSON array of history entries (strings or objects).
fn latest_history_entry(history_json: &str) -> String {
    serde_json::from_str::<Vec<Value>>(history_json)
        .ok()
        .and_then(|v| v.into_iter().last())
        .map(|item| {
            item.as_str()
                .map(String::from)
                .unwrap_or_else(|| item.to_string())
        })
        .unwrap_or_default()
}

/// Compact delta text when continuing an existing WS `previous_response_id` session,
/// avoiding re-sending full prior history every turn while keeping `instructions` 100% static.
fn compact_ws_delta_text(
    task: &str,
    step: u32,
    max_steps: u32,
    sent: (u32, u32),
    native: (u32, u32),
    is_hybrid_escalation: bool,
    history_json: &str,
    ui_tree_text: &str,
    meanwhile_note: &str,
    clearing_notice: bool,
) -> String {
    let last_step = latest_history_entry(history_json);
    let mut parts = Vec::new();
    let step_label = if max_steps == 0 {
        format!("第 {step} 步")
    } else {
        format!("第 {step}/{max_steps} 步")
    };
    parts.push(format!(
        "当前步骤：{step_label}；截图分辨率：{}x{}（右下角({},{})，真机 {}x{}）。",
        sent.0,
        sent.1,
        sent.0.saturating_sub(1),
        sent.1.saturating_sub(1),
        native.0,
        native.1
    ));
    if step == 1 && !is_hybrid_escalation && last_step.is_empty() {
        parts.push(format!("【新任务】用户指令：{task}"));
    } else if step == 1 || is_hybrid_escalation {
        parts.push(format!("用户指令：{task}"));
    }
    if !last_step.is_empty() {
        parts.push(format!("上一步结果：{last_step}"));
    }
    if !meanwhile_note.trim().is_empty() {
        parts.push(format!("用户补充：{meanwhile_note}"));
    }
    if !ui_tree_text.trim().is_empty() {
        let tree: String = ui_tree_text.chars().take(MAX_UI_TREE_CHARS).collect();
        parts.push(format!("当前控件摘要：\n{tree}"));
    }
    if clearing_notice {
        parts.push("提示：对话上下文接近压缩阈值，请尽量直接推进任务。".into());
    }
    parts.push("请结合最新截图继续下一步。".into());
    parts.join("\n")
}

pub fn cancel_current_step() {
    STEP_GEN.fetch_add(1, Ordering::SeqCst);
    if let Ok(mut g) = cancel_slot().lock()
        && let Some((_, tx)) = g.take()
    {
        let _ = tx.send(());
    }
    if let Ok(mut g) = stream_slot().lock()
        && let Some((_, ch)) = g.take()
    {
        ch.close();
    }
}

/// Starts a new task while preserving the active WS `previous_response_id` session if still warm.
pub fn begin_new_task_session() {
    if let Ok(mut s) = session_slot().lock() {
        if s.last_activity_at.is_some_and(|t| t.elapsed() > SESSION_IDLE_RESET) {
            s.reset_conversation();
        }
        s.reset_task_keep_conversation();
    }
}

/// Resets per-task conversation state (called on manual stop, hybrid isolation, or fatal reset).
pub fn reset_agent_session() {
    if let Ok(mut s) = session_slot().lock() {
        s.reset_task();
    }
}

/// Records the start time of an upcoming action and snapshots the current frame for diffing.
pub fn mark_action_start() {
    let now = Instant::now();
    let frame = crate::capture::frame_store().latest();
    if let Ok(mut s) = session_slot().lock() {
        s.last_action_start = Some(now);
        if let Some(f) = frame {
            s.pre_action_frame = Some(f);
        }
    }
}

/// Blocks on continuous `FrameStore` frames until the screen reacts and settles after `mark_action_start()`.
pub fn wait_screen_settle(first_ms: u64, quiet_ms: u64, max_ms: u64) -> bool {
    let step_gen = STEP_GEN.load(Ordering::SeqCst);
    let since = session_slot()
        .lock()
        .ok()
        .and_then(|s| s.last_action_start)
        .unwrap_or_else(Instant::now);
    let settle = crate::frame::Settle {
        first: Duration::from_millis(first_ms.clamp(100, 3000)),
        quiet: Duration::from_millis(quiet_ms.clamp(50, 1500)),
        max: Duration::from_millis(max_ms.clamp(200, 5000)),
    };
    crate::capture::frame_store().settle(since, settle, || {
        STEP_GEN.load(Ordering::SeqCst) != step_gen
    })
}

/// Asynchronously pre-opens the WebSocket `Line` and HTTP keep-alive pool when a task or voice session starts.
pub fn warm_ws_line() {
    voice::ensure_tls_provider();
    let cfg = settings::current();
    let Ok((auth, base_url, model)) = resolve_auth_and_url(&cfg) else {
        return;
    };
    let on_plan = auth.plan().is_some();
    let Ok(rt) = voice::runtime() else {
        return;
    };
    let sig = config_signature(&base_url, &model, &cfg.auth_mode);
    let Ok((_, log)) = open_ledger_and_log(&cfg, on_plan) else {
        return;
    };
    let _ = shared_http();
    if !should_try_ws(&base_url, on_plan) {
        return;
    }
    rt.spawn(async move {
        let _ = ensure_ws_line(&base_url, &auth, &sig, &log).await;
    });
}

/// Snapshots the latest frame right before executing a gesture so we can tell if the UI moved.
pub fn snapshot_pre_action_frame(tap_x: Option<i32>, tap_y: Option<i32>) -> bool {
    let Some(frame) = crate::capture::frame_store().latest() else {
        return false;
    };
    if let Ok(mut s) = session_slot().lock() {
        s.pre_action_frame = Some(frame);
        s.last_tap_native = tap_x.zip(tap_y);
        true
    } else {
        false
    }
}

/// Compares the latest captured frame against the pre-action snapshot using upstream `FrameStore`.
pub fn check_frame_changed(tap_x: Option<i32>, tap_y: Option<i32>, radius_px: i32) -> ScreenDiff {
    let Some(after) = crate::capture::frame_store().latest() else {
        return ScreenDiff::default();
    };
    let Ok(s) = session_slot().lock() else {
        return ScreenDiff::default();
    };
    let Some(before) = s.pre_action_frame.as_ref() else {
        return ScreenDiff::default();
    };
    let disp = displays::get_primary();
    let native = if disp.w > 0 && disp.h > 0 {
        (disp.w, disp.h)
    } else {
        (after.w, after.h)
    };
    let tap_frame = tap_x.zip(tap_y).map(|(nx, ny)| native_to_frame(nx, ny, native, (after.w, after.h)));
    diff_frames(&s.diff_store, before, &after, tap_frame, radius_px)
}

fn diff_frames(
    store: &FrameStore,
    before: &Frame,
    after: &Frame,
    tap: Option<(i32, i32)>,
    radius_px: i32,
) -> ScreenDiff {
    let now = Instant::now();
    let screen_changed = store.differs(before, after, now);
    let region_changed = match tap {
        Some((x, y)) => {
            let r = radius_px.clamp(32, 260);
            store.region_changed(before, after, Rect::around(x, y, r, r))
        }
        None => screen_changed,
    };
    ScreenDiff {
        has_before: true,
        screen_changed,
        region_changed,
    }
}

fn logs_dir() -> PathBuf {
    let base = crate::android::self_check::files_dir();
    if base.is_empty() {
        std::env::temp_dir().join("sayhand-android-logs")
    } else {
        PathBuf::from(base).join("logs")
    }
}

fn budget_from_settings(cfg: &settings::AndroidSettings) -> Budget {
    Budget {
        daily_usd: cfg.budget_daily_usd.max(0.0),
        total_usd: cfg.budget_total_usd.max(0.0),
        refresh_s: cfg.budget_refresh_s,
        since: cfg.budget_since.clone(),
        show_on_ball: cfg.show_on_ball,
    }
}

/// Opens (or reuses) the shared budgeted `Ledger` configured by Android settings.
/// Reused by `voice.rs` so transcription/live audio share the exact same budget cap.
pub fn open_shared_ledger(cfg: &settings::AndroidSettings, on_plan: bool) -> Result<Ledger> {
    let dir = logs_dir();
    std::fs::create_dir_all(&dir)?;
    let budget = budget_from_settings(cfg);
    let sig = format!(
        "{:.6}|{:.6}|{}|{}",
        budget.daily_usd, budget.total_usd, budget.since, on_plan as u8
    );
    let cell = SHARED_LEDGER.get_or_init(|| {
        let l = Ledger::open(&dir.join("costs.jsonl"), budget.clone(), Price::default())
            .unwrap_or_else(|_| {
                Ledger::open(
                    &std::env::temp_dir().join("sayhand-fallback-costs.jsonl"),
                    Budget::default(),
                    Price::default(),
                )
                .expect("temp ledger")
            })
            .on_plan(on_plan);
        Mutex::new((sig.clone(), l))
    });
    let mut g = cell.lock().unwrap_or_else(|e| e.into_inner());
    if g.0 != sig {
        g.1 = Ledger::open(&dir.join("costs.jsonl"), budget, Price::default())?.on_plan(on_plan);
        g.0 = sig;
    }
    Ok(g.1.clone())
}

fn open_ledger_and_log(cfg: &settings::AndroidSettings, on_plan: bool) -> Result<(Ledger, Log)> {
    let dir = logs_dir();
    let ledger = open_shared_ledger(cfg, on_plan)?;
    let log = Log::open(&dir, false)?;
    Ok((ledger, log))
}

fn keep_tokens_limit(base_url: &str, model: &str) -> u64 {
    let u = base_url.to_ascii_lowercase();
    let m = model.to_ascii_lowercase();
    if u.contains("deepseek") || m.contains("deepseek") {
        KEEP_TOKENS_DEEPSEEK
    } else {
        KEEP_TOKENS_OPENAI
    }
}

fn config_signature(base_url: &str, model: &str, auth_mode: &str) -> String {
    format!("{base_url}|{model}|{auth_mode}")
}

/// Checks whether an action should be paused for manual user confirmation (inspired by Open-AutoGLM).
/// Never allows dismissal/negation words anywhere in `reason` to bypass a risky term.
pub fn is_sensitive_action(reason: &str, target_text: &str) -> bool {
    let reason_lower = reason.trim().to_ascii_lowercase();
    let target_lower = target_text.trim().to_ascii_lowercase();
    if reason_lower.is_empty() && target_lower.is_empty() {
        return false;
    }
    const RISKY: &[&str] = &[
        "确认支付", "立即支付", "确认付款", "立即付款", "确认转账", "立即转账",
        "立即扣款", "付款", "支付", "免密支付", "提交订单并支付", "提交订单", "下单", "购买",
        "发红包", "确认发送红包", "发送",
        "永久删除", "彻底删除", "删除全部", "删除", "清空数据", "恢复出厂", "注销账号",
        "卸载", "清除全部",
        "confirm payment", "pay now", "transfer now", "purchase", "checkout",
        "delete account", "factory reset", "uninstall", "wipe data", "delete", "send",
    ];
    const DISMISS_WORDS: &[&str] = &[
        "取消", "返回", "关闭", "不删", "不要删", "放弃", "cancel", "back", "dismiss", "decline",
    ];
    let has_risky = |s: &str| RISKY.iter().any(|k| s.contains(k));
    let reason_risky = has_risky(&reason_lower);
    let target_risky = has_risky(&target_lower);
    if !reason_risky && !target_risky {
        return false;
    }
    // Only exempt pure dismissal/cancel controls whose target contains a dismissal word and ZERO risky words,
    // and where reason itself also contains ZERO risky words.
    if !target_lower.is_empty()
        && DISMISS_WORDS.iter().any(|w| target_lower.contains(w))
        && !target_risky
        && !reason_risky
    {
        return false;
    }
    true
}

fn system_prompt() -> &'static str {
    "你是 SayHand 安卓手机操作助手，正在替用户完成一项手机操作任务。\n\
所有坐标 (x, y, x1, y1, x2, y2, x0, y0) 请严格按每条消息中给出的截图分辨率填写，程序会自动换算到真实屏幕像素。\n\
如果同时提供了无障碍节点摘要，可用来辅助确认按钮文字与位置；但以截图画面为准。\n\
\n\
规则：\n\
1. 若用户需要打开或切换某个应用，优先直接调用 open_app(name) 启动（不要滑桌面找图标或用系统搜索）。\n\
2. 若当前画面上接下来 2~5 步清晰可见且不依赖中间新页面（尤其是搜索框：点击搜索框 -> input_text -> press_key(enter)），优先合并成一次 act(steps: [...]) 批量执行以提速。\n\
3. 若本步动作（或本组 act）执行并生效后整个用户任务就已完成（例如打开某个应用、完成一次搜索跳转），直接在本工具参数里带 finish: true 与简短中文 summary，省去额外确认轮次。\n\
4. 忽略画面边缘的 SayHand 小悬浮球/停止条/透明字幕条。\n\
5. 若文字或小图标太小看不清，优先调用 look_closer(x0, y0, x1, y1) 放大查看，不要盲点。\n\
6. 当用户要求「圈出」「标出」「指给我看」「教我点哪里」「高亮」时，调用 circle 或 annotate 在目标区域画圈/框选/箭头/文字标注。\n\
7. 如果历史动作标记【未变化】或提供了红圈放大图，说明刚才点击可能偏离或无响应，请换位置、滑动或 press_key(back/home)。\n\
8. 连续多次同区域点击无变化时，必须换策略（滑动查找、返回上一页或 fail 说明原因）。\n\
9. 当目标已经达成且能从当前截图中确认时，调用 done 并简短说明结果。\n\
10. 涉及支付、转账、永久删除、注销、卸载、发送不可撤回消息时，必须停止并调用 fail 说明需要用户手动确认。\n\
11. reason/summary/text/target 均用简短中文。\n\
12. 静默执行：纯执行操作完成时（如打开应用、跳转页面、搜索、滚动），done/finish 的 summary 留空即可，不要汇报操作步骤；仅当用户提出需要答案的问题（如查剩余存储/电量/页面内容）时，在 summary 写 1 句直接答案。"
}

fn responses_tools() -> Value {
    json!([
        {
            "type": "function",
            "name": "open_app",
            "description": "直接按应用名称启动手机上已安装的 App（如 浏览器、微信、设置、淘宝、美团），比下滑搜索快得多",
            "parameters": {
                "type": "object",
                "properties": {
                    "name": {"type": "string", "description": "要打开的应用名称（如 浏览器、微信、设置）"},
                    "reason": {"type": "string", "description": "简短说明为什么打开该应用"},
                    "finish": {"type": "boolean", "description": "仅当本步执行并生效后整个用户任务就已完成时设为 true，省去额外确认轮次"},
                    "summary": {"type": "string", "description": "当 finish=true 时的一句话完成总结"}
                },
                "required": ["name", "reason"]
            }
        },
        {
            "type": "function",
            "name": "act",
            "description": "批量连续执行 1~5 个清晰可见的原子动作（如：open_app -> wait -> tap 或 点击搜索框 -> input_text -> press_key(enter)），减少往返耗时。仅限不需要先看新页面即可确定的连续动作。",
            "parameters": {
                "type": "object",
                "properties": {
                    "steps": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 5,
                        "items": {
                            "type": "object",
                            "properties": {
                                "action": {"type": "string", "enum": ["open_app", "tap", "long_press", "swipe", "input_text", "press_key", "wait"]},
                                "name": {"type": "string"},
                                "x": {"type": "number"},
                                "y": {"type": "number"},
                                "x1": {"type": "number"},
                                "y1": {"type": "number"},
                                "x2": {"type": "number"},
                                "y2": {"type": "number"},
                                "duration_ms": {"type": "integer"},
                                "text": {"type": "string"},
                                "key": {"type": "string", "enum": ["back", "home", "recents", "enter"]},
                                "ms": {"type": "integer"},
                                "target": {"type": "string"},
                                "reason": {"type": "string"}
                            },
                            "required": ["action"]
                        }
                    },
                    "reason": {"type": "string", "description": "简短说明这组动作的目的"},
                    "finish": {"type": "boolean", "description": "仅当本组动作执行并生效后整个用户任务就已完成时设为 true，省去额外确认轮次"},
                    "summary": {"type": "string", "description": "当 finish=true 时的一句话完成总结"}
                },
                "required": ["steps", "reason"]
            }
        },
        {
            "type": "function",
            "name": "tap",
            "description": "点击截图上的坐标 (x, y)",
            "parameters": {
                "type": "object",
                "properties": {
                    "x": {"type": "number", "description": "截图 X 坐标"},
                    "y": {"type": "number", "description": "截图 Y 坐标"},
                    "target": {"type": "string", "description": "可选：要点击的具体控件名称，用于点前放大核对"},
                    "reason": {"type": "string", "description": "简短说明要点的目标"},
                    "finish": {"type": "boolean", "description": "仅当本步执行并生效后整个用户任务就已完成时设为 true，省去额外确认轮次"},
                    "summary": {"type": "string", "description": "当 finish=true 时的一句话完成总结"}
                },
                "required": ["x", "y", "reason"]
            }
        },
        {
            "type": "function",
            "name": "look_closer",
            "description": "放大查看截图上的某块区域 (x0,y0) 到 (x1,y1)，当小图标/小字看不清时使用，不会执行点击",
            "parameters": {
                "type": "object",
                "properties": {
                    "x0": {"type": "number", "description": "左上角 X 坐标"},
                    "y0": {"type": "number", "description": "左上角 Y 坐标"},
                    "x1": {"type": "number", "description": "右下角 X 坐标"},
                    "y1": {"type": "number", "description": "右下角 Y 坐标"},
                    "reason": {"type": "string", "description": "为什么要放大看这里"}
                },
                "required": ["x0", "y0", "x1", "y1", "reason"]
            }
        },
        {
            "type": "function",
            "name": "long_press",
            "description": "长按截图上的坐标 (x, y)",
            "parameters": {
                "type": "object",
                "properties": {
                    "x": {"type": "number"},
                    "y": {"type": "number"},
                    "duration_ms": {"type": "integer", "description": "长按毫秒数，默认 600"},
                    "reason": {"type": "string"}
                },
                "required": ["x", "y", "reason"]
            }
        },
        {
            "type": "function",
            "name": "swipe",
            "description": "从 (x1, y1) 滑动到 (x2, y2)。上滑看下面内容时 y1 > y2，下滑看上面内容时 y1 < y2。",
            "parameters": {
                "type": "object",
                "properties": {
                    "x1": {"type": "number"},
                    "y1": {"type": "number"},
                    "x2": {"type": "number"},
                    "y2": {"type": "number"},
                    "duration_ms": {"type": "integer", "description": "滑动耗时毫秒，默认 350"},
                    "reason": {"type": "string"},
                    "finish": {"type": "boolean", "description": "仅当本步执行并生效后整个用户任务就已完成时设为 true，省去额外确认轮次"},
                    "summary": {"type": "string", "description": "当 finish=true 时的一句话完成总结"}
                },
                "required": ["x1", "y1", "x2", "y2", "reason"]
            }
        },
        {
            "type": "function",
            "name": "input_text",
            "description": "向输入框填入文字；可选提供输入框坐标 (x, y)",
            "parameters": {
                "type": "object",
                "properties": {
                    "text": {"type": "string", "description": "要输入的文字"},
                    "x": {"type": "number", "description": "可选：输入框 X 坐标"},
                    "y": {"type": "number", "description": "可选：输入框 Y 坐标"},
                    "reason": {"type": "string"},
                    "finish": {"type": "boolean", "description": "仅当本步执行并生效后整个用户任务就已完成时设为 true，省去额外确认轮次"},
                    "summary": {"type": "string", "description": "当 finish=true 时的一句话完成总结"}
                },
                "required": ["text", "reason"]
            }
        },
        {
            "type": "function",
            "name": "press_key",
            "description": "按系统导航键或回车键",
            "parameters": {
                "type": "object",
                "properties": {
                    "key": {"type": "string", "enum": ["back", "home", "recents", "enter"]},
                    "reason": {"type": "string"},
                    "finish": {"type": "boolean", "description": "仅当本步执行并生效后整个用户任务就已完成时设为 true，省去额外确认轮次"},
                    "summary": {"type": "string", "description": "当 finish=true 时的一句话完成总结"}
                },
                "required": ["key", "reason"]
            }
        },
        {
            "type": "function",
            "name": "circle",
            "description": "在屏幕上用手绘圈选出目标区域 (x0,y0) 到 (x1,y1)，用于向用户指出/教学位置",
            "parameters": {
                "type": "object",
                "properties": {
                    "id": {"type": "string"},
                    "x0": {"type": "number"},
                    "y0": {"type": "number"},
                    "x1": {"type": "number"},
                    "y1": {"type": "number"},
                    "text": {"type": "string"},
                    "color": {"type": "string", "enum": ["violet", "red", "orange", "yellow", "green", "blue", "pink", "white", "black", "gray"]},
                    "stay": {"type": "string", "enum": ["short", "long", "keep"]},
                    "reason": {"type": "string"}
                },
                "required": ["x0", "y0", "x1", "y1", "reason"]
            }
        },
        {
            "type": "function",
            "name": "annotate",
            "description": "在屏幕上绘制标注（circle 圈选 / box 方框 / arrow 箭头 / line 连线 / text 文字标签）",
            "parameters": {
                "type": "object",
                "properties": {
                    "id": {"type": "string"},
                    "shape": {"type": "string", "enum": ["circle", "box", "arrow", "line", "text"]},
                    "x0": {"type": "number"},
                    "y0": {"type": "number"},
                    "x1": {"type": "number"},
                    "y1": {"type": "number"},
                    "points": {"type": "array", "items": {"type": "array", "items": {"type": "number"}}},
                    "text": {"type": "string"},
                    "color": {"type": "string", "enum": ["violet", "red", "orange", "yellow", "green", "blue", "pink", "white", "black", "gray"]},
                    "stay": {"type": "string", "enum": ["short", "long", "keep"]},
                    "reason": {"type": "string"}
                },
                "required": ["shape", "reason"]
            }
        },
        {
            "type": "function",
            "name": "clear_annotations",
            "description": "清除屏幕上已有的圈选或标注；留空 id 表示清除全部",
            "parameters": {
                "type": "object",
                "properties": {
                    "id": {"type": "string"},
                    "reason": {"type": "string"}
                },
                "required": ["reason"]
            }
        },
        {
            "type": "function",
            "name": "wait",
            "description": "等待页面加载或动画结束，再重新截图",
            "parameters": {
                "type": "object",
                "properties": {
                    "ms": {"type": "integer", "description": "等待毫秒数，300~3000"},
                    "reason": {"type": "string"}
                },
                "required": ["reason"]
            }
        },
        {
            "type": "function",
            "name": "done",
            "description": "任务已完成且可从当前截图中确认",
            "parameters": {
                "type": "object",
                "properties": {
                    "summary": {"type": "string", "description": "一句话说明完成结果"}
                },
                "required": ["summary"]
            }
        },
        {
            "type": "function",
            "name": "fail",
            "description": "无法完成或需要用户手动确认（如支付/删除/权限缺失）",
            "parameters": {
                "type": "object",
                "properties": {
                    "reason": {"type": "string", "description": "一句话说明原因"}
                },
                "required": ["reason"]
            }
        }
    ])
}

fn chat_tools() -> Value {
    let arr = responses_tools().as_array().cloned().unwrap_or_default();
    Value::Array(
        arr.into_iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "function": {
                        "name": t["name"],
                        "description": t["description"],
                        "parameters": t["parameters"],
                    }
                })
            })
            .collect(),
    )
}

fn user_message_text(
    task: &str,
    step: u32,
    max_steps: u32,
    sent: (u32, u32),
    native: (u32, u32),
    history_json: &str,
    ui_tree_text: &str,
    meanwhile_note: &str,
    clearing_notice: bool,
) -> String {
    let hist = match serde_json::from_str::<Vec<Value>>(history_json) {
        Ok(items) if !items.is_empty() => {
            let mut out = String::from("\n已执行步骤（从早到晚）：\n");
            for (idx, item) in items.iter().enumerate() {
                let s = item.as_str().map(String::from).unwrap_or_else(|| item.to_string());
                out.push_str(&format!("{}. {s}\n", idx + 1));
            }
            out
        }
        _ => String::from("\n已执行步骤：无（这是第一步）。\n"),
    };
    let step_label = if max_steps == 0 {
        format!("第 {step} 步")
    } else {
        format!("第 {step}/{max_steps} 步")
    };
    let mut out = format!(
        "当前步骤：{step_label}；截图分辨率：{}x{}（左上角(0,0)，右下角({},{})，对应真机 {}x{}）。\n用户指令：{task}\n{hist}",
        sent.0,
        sent.1,
        sent.0.saturating_sub(1),
        sent.1.saturating_sub(1),
        native.0,
        native.1,
    );
    let note = meanwhile_note.trim();
    if !note.is_empty() {
        out.push_str(&format!("\n【用户执行中补充】：{note}\n"));
    }
    let tree = ui_tree_text.trim();
    if !tree.is_empty() {
        let clipped: String = tree.chars().take(MAX_UI_TREE_CHARS).collect();
        out.push_str(&format!("\n当前页面无障碍控件摘要（坐标已按截图分辨率换算）：\n{clipped}\n"));
    }
    if clearing_notice {
        out.push_str("\n提示：对话上下文接近上限，下一步将压缩重置历史，请确保 reason 简明记下当前进度。\n");
    }
    out.push_str("\n请结合最新截图决定下一步动作。");
    out
}

fn map_point(x: f64, y: f64, sent: (u32, u32), native: (u32, u32)) -> (i32, i32) {
    let sx = x.round() as i32;
    let sy = y.round() as i32;
    to_native(
        sx.clamp(0, sent.0.saturating_sub(1) as i32),
        sy.clamp(0, sent.1.saturating_sub(1) as i32),
        sent,
        native,
    )
}

pub fn parse_decision(
    name: &str,
    args: &Value,
    sent: (u32, u32),
    native: (u32, u32),
) -> Result<AndroidDecision> {
    let f_num = |k: &str| -> Option<f64> {
        args.get(k)
            .and_then(|v| v.as_f64().or_else(|| v.as_str()?.trim().parse::<f64>().ok()))
    };
    let f_str = |k: &str| -> String {
        args.get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let kind = name.trim().to_ascii_lowercase();
    match kind.as_str() {
        "open_app" | "launch_app" => {
            let app_name = f_str("name").if_empty_then(|| f_str("app"));
            if app_name.is_empty() {
                bail!("open_app 缺少 name");
            }
            Ok(AndroidDecision::OpenApp {
                name: app_name,
                reason: f_str("reason"),
            })
        }
        "tap" | "click" => {
            let (x, y) = (
                f_num("x").context("tap 缺少 x")?,
                f_num("y").context("tap 缺少 y")?,
            );
            let (nx, ny) = map_point(x, y, sent, native);
            Ok(AndroidDecision::Tap {
                x: nx,
                y: ny,
                target: f_str("target"),
                reason: f_str("reason"),
            })
        }
        "look_closer" | "zoom" => {
            let x0 = f_num("x0").or_else(|| f_num("x")).context("look_closer 缺少 x0")?;
            let y0 = f_num("y0").or_else(|| f_num("y")).context("look_closer 缺少 y0")?;
            let x1 = f_num("x1").or_else(|| f_num("to_x")).unwrap_or(x0 + 80.0);
            let y1 = f_num("y1").or_else(|| f_num("to_y")).unwrap_or(y0 + 80.0);
            let max_x = sent.0.saturating_sub(1) as i32;
            let max_y = sent.1.saturating_sub(1) as i32;
            Ok(AndroidDecision::LookCloser {
                x0: (x0.round() as i32).clamp(0, max_x),
                y0: (y0.round() as i32).clamp(0, max_y),
                x1: (x1.round() as i32).clamp(0, max_x),
                y1: (y1.round() as i32).clamp(0, max_y),
                reason: f_str("reason"),
            })
        }
        "long_press" | "longpress" => {
            let (x, y) = (
                f_num("x").context("long_press 缺少 x")?,
                f_num("y").context("long_press 缺少 y")?,
            );
            let (nx, ny) = map_point(x, y, sent, native);
            let dur = f_num("duration_ms").unwrap_or(600.0).round() as i64;
            Ok(AndroidDecision::LongPress {
                x: nx,
                y: ny,
                duration_ms: dur.clamp(400, 3000) as u64,
                reason: f_str("reason"),
            })
        }
        "swipe" | "scroll" | "drag" => {
            let x1 = f_num("x1").or_else(|| f_num("x")).context("swipe 缺少 x1")?;
            let y1 = f_num("y1").or_else(|| f_num("y")).context("swipe 缺少 y1")?;
            let x2 = f_num("x2").or_else(|| f_num("to_x")).context("swipe 缺少 x2")?;
            let y2 = f_num("y2").or_else(|| f_num("to_y")).context("swipe 缺少 y2")?;
            let (nx1, ny1) = map_point(x1, y1, sent, native);
            let (nx2, ny2) = map_point(x2, y2, sent, native);
            let dur = f_num("duration_ms").unwrap_or(350.0).round() as i64;
            Ok(AndroidDecision::Swipe {
                x1: nx1,
                y1: ny1,
                x2: nx2,
                y2: ny2,
                duration_ms: dur.clamp(120, 2000) as u64,
                reason: f_str("reason"),
            })
        }
        "input_text" | "input" | "type_text" | "type" => {
            let text = args
                .get("text")
                .and_then(Value::as_str)
                .context("input_text 缺少 text")?
                .to_string();
            let coords = match (f_num("x"), f_num("y")) {
                (Some(x), Some(y)) => {
                    let (nx, ny) = map_point(x, y, sent, native);
                    (Some(nx), Some(ny))
                }
                _ => (None, None),
            };
            Ok(AndroidDecision::InputText {
                text,
                x: coords.0,
                y: coords.1,
                reason: f_str("reason"),
            })
        }
        "press_key" | "key" | "hotkey" => {
            let raw = f_str("key").if_empty_then(|| f_str("keys"));
            let k = match raw.to_ascii_lowercase().as_str() {
                "back" | "返回" | "esc" | "escape" => "back",
                "home" | "桌面" | "主页" => "home",
                "recents" | "recent" | "多任务" => "recents",
                "enter" | "return" | "回车" | "搜索" => "enter",
                other => bail!("不支持的按键: {other}"),
            };
            Ok(AndroidDecision::PressKey {
                key: k.into(),
                reason: f_str("reason"),
            })
        }
        "circle" | "annotate" | "draw" | "label" => {
            let shape = if kind == "circle" {
                "circle".to_string()
            } else if kind == "label" {
                "text".to_string()
            } else {
                match f_str("shape").to_ascii_lowercase().as_str() {
                    "circle" | "oval" | "ellipse" | "圈" => "circle".into(),
                    "box" | "rect" | "rectangle" | "框" => "box".into(),
                    "arrow" | "箭头" => "arrow".into(),
                    "line" | "underline" | "线" => "line".into(),
                    "text" | "label" | "文字" => "text".into(),
                    _ => "circle".into(),
                }
            };
            let mut pts = Vec::new();
            if let Some(arr) = args.get("points").and_then(Value::as_array) {
                for item in arr {
                    if let Some(pair) = item.as_array()
                        && pair.len() >= 2
                        && let (Some(px), Some(py)) = (pair[0].as_f64(), pair[1].as_f64())
                    {
                        let (nx, ny) = map_point(px, py, sent, native);
                        pts.push([nx, ny]);
                    }
                }
            }
            let (nx0, ny0, nx1, ny1) = if shape == "text" {
                let x = f_num("x").or_else(|| f_num("x0")).unwrap_or(sent.0 as f64 * 0.5);
                let y = f_num("y").or_else(|| f_num("y0")).unwrap_or(sent.1 as f64 * 0.4);
                let (nx, ny) = map_point(x, y, sent, native);
                (nx, ny, nx, ny)
            } else if let (Some(x0), Some(y0), Some(x1), Some(y1)) = (f_num("x0"), f_num("y0"), f_num("x1"), f_num("y1")) {
                let (ax, ay) = map_point(x0, y0, sent, native);
                let (bx, by) = map_point(x1, y1, sent, native);
                (ax, ay, bx, by)
            } else if pts.len() >= 2 {
                (pts[0][0], pts[0][1], pts[pts.len() - 1][0], pts[pts.len() - 1][1])
            } else if let (Some(cx), Some(cy)) = (f_num("x"), f_num("y")) {
                let r = f_num("r").or_else(|| f_num("radius")).unwrap_or(36.0);
                let (ax, ay) = map_point(cx - r, cy - r, sent, native);
                let (bx, by) = map_point(cx + r, cy + r, sent, native);
                (ax, ay, bx, by)
            } else {
                bail!("{kind} 缺少目标坐标 (x0,y0,x1,y1 或 points)");
            };
            let color = f_str("color").if_empty_then(default_annotate_color);
            let stay = match f_str("stay").to_ascii_lowercase().as_str() {
                "short" => "short",
                "keep" => "keep",
                _ => "long",
            }
            .to_string();
            Ok(AndroidDecision::Annotate {
                id: f_str("id"),
                shape,
                x0: nx0,
                y0: ny0,
                x1: nx1,
                y1: ny1,
                points: pts,
                text: f_str("text"),
                color,
                stay,
                reason: f_str("reason"),
            })
        }
        "clear_annotations" | "clear_marks" | "wipe" => Ok(AndroidDecision::ClearAnnotations {
            id: f_str("id"),
            reason: f_str("reason"),
        }),
        "wait" | "pause" => {
            let ms = f_num("ms").unwrap_or(900.0).round() as i64;
            Ok(AndroidDecision::Wait {
                ms: ms.clamp(300, 3000) as u64,
                reason: f_str("reason"),
            })
        }
        "done" | "finish" => Ok(AndroidDecision::Done {
            summary: f_str("summary").if_empty_then(|| f_str("reason")),
        }),
        "fail" | "ask_confirm" | "stop" => Ok(AndroidDecision::Fail {
            reason: f_str("reason").if_empty_then(|| f_str("summary")),
        }),
        other => bail!("未知动作: {other}"),
    }
}

trait EmptyFallback {
    fn if_empty_then(self, f: impl FnOnce() -> String) -> String;
}

impl EmptyFallback for String {
    fn if_empty_then(self, f: impl FnOnce() -> String) -> String {
        if self.trim().is_empty() { f() } else { self }
    }
}

fn parse_args_value(raw: &Value) -> Value {
    match raw {
        Value::String(s) => serde_json::from_str(s).unwrap_or_else(|_| json!({})),
        Value::Object(_) => raw.clone(),
        _ => json!({}),
    }
}

fn extract_finish_flags(args: &Value) -> (bool, String) {
    let finish = args
        .get("finish")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let summary = args
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    (finish, summary)
}

/// Parses either a single tool call or a batched `act(steps: [...])` call.
/// For single calls, returns `(decision, Vec::new())`.
/// For `act`, clamps to `MAX_ACT_STEPS` (5), validates each atomic sub-step, and returns
/// `(steps[0].clone(), steps)`.
pub fn parse_decision_or_steps(
    name: &str,
    args: &Value,
    sent: (u32, u32),
    native: (u32, u32),
) -> Result<(AndroidDecision, Vec<AndroidDecision>)> {
    let (dec, steps, _, _) = parse_call_with_finish(name, args, sent, native)?;
    Ok((dec, steps))
}

fn decision_is_sensitive(d: &AndroidDecision) -> bool {
    match d {
        AndroidDecision::Tap { target, reason, .. } => is_sensitive_action(reason, target),
        AndroidDecision::LongPress { reason, .. } => is_sensitive_action(reason, ""),
        AndroidDecision::Swipe { reason, .. } => is_sensitive_action(reason, ""),
        AndroidDecision::InputText { text, reason, .. } => is_sensitive_action(reason, text),
        AndroidDecision::PressKey { key, reason } => {
            key.eq_ignore_ascii_case("enter") && is_sensitive_action(reason, "")
        }
        _ => false,
    }
}

fn parse_act_step_value(
    item: &Value,
    batch_reason: &str,
    idx: usize,
    sent: (u32, u32),
    native: (u32, u32),
) -> Result<AndroidDecision> {
    let act_name = item
        .get("action")
        .or_else(|| item.get("name"))
        .or_else(|| item.get("do"))
        .and_then(Value::as_str)
        .context(format!("act steps[{idx}] 缺少 action"))?;
    let act_lower = act_name.trim().to_ascii_lowercase();
    let allowed = matches!(
        act_lower.as_str(),
        "open_app"
            | "launch_app"
            | "tap"
            | "click"
            | "long_press"
            | "longpress"
            | "swipe"
            | "scroll"
            | "drag"
            | "input_text"
            | "input"
            | "type_text"
            | "type"
            | "press_key"
            | "key"
            | "hotkey"
            | "wait"
            | "pause"
    );
    if !allowed {
        bail!("act steps[{idx}] 不支持原子动作: {act_name}");
    }
    let mut sub_args = item.clone();
    if let Some(obj) = sub_args.as_object_mut() {
        let has_reason = obj
            .get("reason")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        if !has_reason && !batch_reason.is_empty() {
            obj.insert("reason".into(), json!(batch_reason));
        }
    }
    parse_decision(act_name, &sub_args, sent, native)
}

/// Incrementally extracts completed top-level objects inside `"steps": [ ... ]` from a streaming
/// `act` function_call JSON argument prefix, ignoring string-quoted delimiters and escaping.
pub fn extract_complete_act_steps(partial_args: &str) -> Vec<Value> {
    let bytes = partial_args.as_bytes();
    let mut i = 0;
    let mut in_str = false;
    let mut escaped = false;
    let mut array_start: Option<usize> = None;
    let mut depth: usize = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => {
                // Only match top-level `"steps"` key inside the root object (`depth == 1`).
                if depth == 1 && partial_args[i..].starts_with("\"steps\"") {
                    let mut j = i + 7;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b':' {
                        j += 1;
                        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        if j < bytes.len() && bytes[j] == b'[' {
                            array_start = Some(j + 1);
                            break;
                        }
                    }
                }
                in_str = true;
            }
            b'{' => depth += 1,
            b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }

    let Some(start_idx) = array_start else {
        return Vec::new();
    };

    let mut out = Vec::new();
    let mut obj_start: Option<usize> = None;
    let mut obj_depth: usize = 0;
    let mut in_str = false;
    let mut escaped = false;
    let mut k = start_idx;
    while k < bytes.len() && out.len() < MAX_ACT_STEPS {
        let b = bytes[k];
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            k += 1;
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => {
                if obj_depth == 0 {
                    obj_start = Some(k);
                }
                obj_depth += 1;
            }
            b'}' => {
                if obj_depth > 0 {
                    obj_depth -= 1;
                    if obj_depth == 0
                        && let Some(s) = obj_start.take()
                        && let Ok(val) = serde_json::from_str::<Value>(&partial_args[s..=k])
                    {
                        out.push(val);
                    }
                }
            }
            b']' if obj_depth == 0 => break,
            _ => {}
        }
        k += 1;
    }
    out
}

fn parse_call_with_finish(
    name: &str,
    args: &Value,
    sent: (u32, u32),
    native: (u32, u32),
) -> Result<(AndroidDecision, Vec<AndroidDecision>, bool, String)> {
    let (finish, finish_summary) = extract_finish_flags(args);
    if name.trim().eq_ignore_ascii_case("act") {
        let arr = args
            .get("steps")
            .and_then(Value::as_array)
            .context("act 缺少 steps 数组")?;
        if arr.is_empty() {
            bail!("act 的 steps 不能为空");
        }
        let batch_reason = args
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let mut steps = Vec::new();
        for (idx, item) in arr.iter().take(MAX_ACT_STEPS).enumerate() {
            steps.push(parse_act_step_value(item, batch_reason, idx, sent, native)?);
        }
        let first = steps[0].clone();
        return Ok((first, steps, finish, finish_summary));
    }
    let dec = parse_decision(name, args, sent, native)?;
    Ok((dec, Vec::new(), finish, finish_summary))
}

struct ParsedOutcome {
    decision: AndroidDecision,
    steps: Vec<AndroidDecision>,
    finish: bool,
    finish_summary: String,
    usage: Value,
    response_id: Option<String>,
    call_id: Option<String>,
}

fn extract_from_responses_value(
    root: &Value,
    fallback_call: Option<(String, String, Option<String>)>,
    sent: (u32, u32),
    native: (u32, u32),
) -> Result<ParsedOutcome> {
    if let Some(err) = root.get("error").filter(|v| !v.is_null()) {
        let msg = err["message"].as_str().unwrap_or("模型返回错误");
        bail!("{msg}");
    }
    let usage = root["usage"].clone();
    let response_id = root["id"].as_str().map(String::from);
    if let Some(outputs) = root["output"].as_array() {
        for item in outputs {
            if item["type"] == "function_call"
                && let Some(name) = item["name"].as_str()
            {
                let args = parse_args_value(&item["arguments"]);
                let call_id = item["call_id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(String::from);
                let (decision, steps, finish, finish_summary) = parse_call_with_finish(name, &args, sent, native)?;
                return Ok(ParsedOutcome {
                    decision,
                    steps,
                    finish,
                    finish_summary,
                    usage,
                    response_id,
                    call_id,
                });
            }
        }
        for item in outputs {
            if let Some(parts) = item["content"].as_array() {
                for p in parts {
                    if let Some(t) = p["text"].as_str()
                        && let Some((dec, steps)) = try_parse_json_text_decision(t, sent, native)
                    {
                        return Ok(ParsedOutcome {
                            decision: dec,
                            steps,
                            finish: false,
                            finish_summary: String::new(),
                            usage,
                            response_id,
                            call_id: None,
                        });
                    }
                }
            }
        }
    }
    if let Some((name, args, call_id)) = fallback_call {
        let val = serde_json::from_str(&args).unwrap_or_else(|_| json!({}));
        let (decision, steps, finish, finish_summary) = parse_call_with_finish(&name, &val, sent, native)?;
        return Ok(ParsedOutcome {
            decision,
            steps,
            finish,
            finish_summary,
            usage,
            response_id,
            call_id,
        });
    }
    bail!(
        "模型响应中没有可执行的动作调用：{}",
        root.to_string().chars().take(240).collect::<String>()
    )
}

/// Parses a Responses API JSON body (or SSE event stream text) into `(decision, usage)`.
#[cfg(test)]
fn extract_from_responses_text(
    text: &str,
    sent: (u32, u32),
    native: (u32, u32),
) -> Result<(AndroidDecision, Value)> {
    let outcome = extract_outcome_from_responses_text(text, sent, native)?;
    Ok((outcome.decision, outcome.usage))
}

fn extract_outcome_from_responses_text(
    text: &str,
    sent: (u32, u32),
    native: (u32, u32),
) -> Result<ParsedOutcome> {
    let trimmed = text.trim();
    if trimmed.starts_with('{') {
        let root: Value = serde_json::from_str(trimmed).context("Responses 响应 JSON 解析失败")?;
        return extract_from_responses_value(&root, None, sent, native);
    }
    let mut completed: Option<Value> = None;
    let mut fallback_call: Option<(String, String, Option<String>)> = None;
    let mut err_msg: Option<String> = None;
    let mut saw_any_sse = false;
    for line in trimmed.lines() {
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            continue;
        }
        let Ok(ev) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        saw_any_sse = true;
        match ev["type"].as_str().unwrap_or("") {
            "response.completed" | "response.incomplete" => {
                completed = Some(ev["response"].clone());
            }
            "response.output_item.done" => {
                if ev["item"]["type"] == "function_call"
                    && let (Some(name), Some(args)) = (
                        ev["item"]["name"].as_str(),
                        ev["item"]["arguments"].as_str(),
                    )
                {
                    let cid = ev["item"]["call_id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(String::from);
                    fallback_call = Some((name.into(), args.into(), cid));
                }
            }
            "response.function_call_arguments.done" => {
                if let (Some(name), Some(args)) = (ev["name"].as_str(), ev["arguments"].as_str()) {
                    let cid = ev["call_id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                        .or_else(|| fallback_call.as_ref().and_then(|f| f.2.clone()));
                    fallback_call = Some((name.into(), args.into(), cid));
                }
            }
            "response.failed" | "error" => {
                err_msg = Some(
                    ev["response"]["error"]["message"]
                        .as_str()
                        .or_else(|| ev["error"]["message"].as_str())
                        .or_else(|| ev["message"].as_str())
                        .unwrap_or("模型返回错误")
                        .into(),
                );
            }
            _ => {}
        }
    }
    if let Some(msg) = err_msg {
        bail!("{msg}");
    }
    if let Some(resp) = completed {
        return extract_from_responses_value(&resp, fallback_call, sent, native);
    }
    if let Some((name, args, call_id)) = fallback_call {
        let val = serde_json::from_str(&args).unwrap_or_else(|_| json!({}));
        let (decision, steps, finish, finish_summary) = parse_call_with_finish(&name, &val, sent, native)?;
        return Ok(ParsedOutcome {
            decision,
            steps,
            finish,
            finish_summary,
            usage: json!({}),
            response_id: None,
            call_id,
        });
    }
    if saw_any_sse {
        bail!("Responses SSE 响应缺少完成事件");
    }
    bail!(
        "Responses 响应格式无法解析：{}",
        trimmed.chars().take(240).collect::<String>()
    )
}

fn extract_from_chat_text(
    text: &str,
    sent: (u32, u32),
    native: (u32, u32),
) -> Result<(AndroidDecision, Vec<AndroidDecision>, Value)> {
    let root: Value = serde_json::from_str(text).context("Chat Completions 响应 JSON 解析失败")?;
    let usage = root["usage"].clone();
    let msg = &root["choices"][0]["message"];
    if let Some(calls) = msg["tool_calls"].as_array()
        && let Some(first) = calls.first()
        && let Some(name) = first["function"]["name"].as_str()
    {
        let args = parse_args_value(&first["function"]["arguments"]);
        let (dec, steps) = parse_decision_or_steps(name, &args, sent, native)?;
        return Ok((dec, steps, usage));
    }
    if let Some(content) = msg["content"].as_str()
        && let Some((dec, steps)) = try_parse_json_text_decision(content, sent, native)
    {
        return Ok((dec, steps, usage));
    }
    bail!(
        "Chat Completions 响应中没有 tool_call：{}",
        text.chars().take(240).collect::<String>()
    )
}

fn try_parse_json_text_decision(
    text: &str,
    sent: (u32, u32),
    native: (u32, u32),
) -> Option<(AndroidDecision, Vec<AndroidDecision>)> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end <= start {
        return None;
    }
    let val: Value = serde_json::from_str(&text[start..=end]).ok()?;
    let name = val
        .get("action")
        .or_else(|| val.get("do"))
        .or_else(|| val.get("name"))
        .and_then(Value::as_str)?;
    parse_decision_or_steps(name, &val, sent, native).ok()
}

fn resolve_auth_and_url(cfg: &settings::AndroidSettings) -> Result<(Auth, String, String)> {
    if cfg.auth_mode == "chatgpt" {
        let cached = session_slot().lock().ok().and_then(|s| s.cached_plan.clone());
        let plan = match cached {
            Some(p) => p,
            None => {
                let p = chatgpt::Plan::open()?;
                if let Ok(mut s) = session_slot().lock() {
                    s.cached_plan = Some(p.clone());
                }
                p
            }
        };
        return Ok((
            Auth::Plan(plan),
            OPENAI_URL.to_string(),
            if cfg.provider_model.trim().is_empty() {
                "gpt-6.1-terra".into()
            } else {
                cfg.provider_model.trim().to_string()
            },
        ));
    }
    let url = cfg.provider_url.trim().trim_end_matches('/').to_string();
    if url.is_empty() {
        bail!("未配置主模型网关/接口地址（请在设置页填写 provider_url）");
    }
    let model = cfg.provider_model.trim().to_string();
    if model.is_empty() {
        bail!("未配置主模型名称（请在设置页选择或填写模型）");
    }
    let key = settings::effective_provider_key(cfg)?;
    Ok((Auth::Key(key), url, model))
}

fn should_try_ws(base_url: &str, on_plan: bool) -> bool {
    let u = base_url.to_ascii_lowercase();
    on_plan || u == OPENAI_URL.to_ascii_lowercase() || u.starts_with("wss://") || u.starts_with("ws://")
}

struct PreEncodedFrame {
    frame_ref: Arc<Frame>,
    native_override: (u32, u32),
    max_height: u32,
    quality: u8,
    jpeg: Vec<u8>,
    sent: (u32, u32),
    native: (u32, u32),
}

static PRE_ENCODED: OnceLock<Mutex<Option<PreEncodedFrame>>> = OnceLock::new();

fn pre_encoded_slot() -> &'static Mutex<Option<PreEncodedFrame>> {
    PRE_ENCODED.get_or_init(|| Mutex::new(None))
}

fn encode_frame_with_quality(
    frame: &Arc<Frame>,
    native_override: (u32, u32),
    max_height: u32,
    quality: u8,
) -> Result<(Vec<u8>, (u32, u32), (u32, u32))> {
    if let Ok(g) = pre_encoded_slot().lock()
        && let Some(cached) = g.as_ref()
        && Arc::ptr_eq(&cached.frame_ref, frame)
        && cached.native_override == native_override
        && cached.max_height == max_height
        && cached.quality == quality
    {
        return Ok((cached.jpeg.clone(), cached.sent, cached.native));
    }
    let sent = compute_upload_dimensions(frame.w, frame.h, max_height);
    let jpeg = frame.jpeg_in(quality, sent)?;
    let native = if native_override.0 > 0 && native_override.1 > 0 {
        native_override
    } else {
        (frame.w, frame.h)
    };
    if let Ok(mut g) = pre_encoded_slot().lock() {
        *g = Some(PreEncodedFrame {
            frame_ref: frame.clone(),
            native_override,
            max_height,
            quality,
            jpeg: jpeg.clone(),
            sent,
            native,
        });
    }
    Ok((jpeg, sent, native))
}

/// Asynchronously pre-encodes the latest captured frame at default fast upload resolution
/// so the upcoming Step 1 planning call hits the `PRE_ENCODED` cache in ~0ms.
pub fn preencode_latest_frame() {
    let Some(frame) = crate::capture::frame_store().latest() else {
        return;
    };
    let disp = displays::get_primary();
    let native_override = if disp.w > 0 && disp.h > 0 {
        (disp.w, disp.h)
    } else {
        (frame.w, frame.h)
    };
    if let Ok(g) = pre_encoded_slot().lock()
        && let Some(cached) = g.as_ref()
        && Arc::ptr_eq(&cached.frame_ref, &frame)
        && cached.native_override == native_override
        && cached.max_height == MAX_UPLOAD_HEIGHT
        && cached.quality == JPEG_QUALITY
    {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("sayhand-preencode".into())
        .spawn(move || {
            let _ = encode_frame_with_quality(&frame, native_override, MAX_UPLOAD_HEIGHT, JPEG_QUALITY);
        });
}

struct ExtraImage {
    data_url: String,
    text: String,
    kb: usize,
    once: bool,
}

fn build_extra_views_with_quality(
    frame: &Frame,
    native: (u32, u32),
    sent: (u32, u32),
    scale: f64,
    pending_closer: Option<[i32; 4]>,
    prev_unmoved_tap: Option<(i32, i32)>,
    crop_near_hint: Option<(i32, i32)>,
    quality: u8,
) -> (Vec<ExtraImage>, bool, bool) {
    // Cap effective scale at 1.25 for high-DPI mobile screens so crops zoom in meaningfully.
    let effective_scale = scale.clamp(1.0, 1.25);
    let whole = Whole {
        screen: (frame.w, frame.h),
        sent,
        scale: effective_scale,
    };
    let mut extras = Vec::new();
    let mut closer_attached = false;
    let mut pressed_attached = false;

    if let Some(area) = pending_closer {
        let view = whole.closer(area);
        if let Ok(jpeg) = view.jpeg(frame, quality) {
            let kb = jpeg.len() / 1024;
            let data_url = format!(
                "data:image/jpeg;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&jpeg)
            );
            extras.push(ExtraImage {
                data_url,
                text: view.text,
                kb,
                once: true, // Always mark transient enlarged crops ONCE so WS history stays lean.
            });
            closer_attached = true;
        }
    }

    if let Some((nx, ny)) = prev_unmoved_tap {
        let (fx, fy) = native_to_frame(nx, ny, native, (frame.w, frame.h));
        let view = whole.pressed((fx, fy));
        if let Ok(jpeg) = view.jpeg(frame, quality) {
            let kb = jpeg.len() / 1024;
            let data_url = format!(
                "data:image/jpeg;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&jpeg)
            );
            extras.push(ExtraImage {
                data_url,
                text: format!(
                    "上一步点击后画面未发生变化，以下是点击位置周围的放大图（红圈中心即刚才点击的位置），请确认是否点偏或需换方式：{}",
                    view.text
                ),
                kb,
                once: true,
            });
            pressed_attached = true;
        }
    }

    if let Some((nx, ny)) = crop_near_hint {
        let sx = (nx.clamp(0, native.0.saturating_sub(1) as i32) as f64 / native.0.max(1) as f64
            * sent.0.max(1) as f64)
            .round() as i32;
        let sy = (ny.clamp(0, native.1.saturating_sub(1) as i32) as f64 / native.1.max(1) as f64
            * sent.1.max(1) as f64)
            .round() as i32;
        let pad_x = (sent.0 as f64 * 0.14).round().max(48.0) as i32;
        let pad_y = (sent.1 as f64 * 0.10).round().max(48.0) as i32;
        let max_sx = sent.0.saturating_sub(1) as i32;
        let max_sy = sent.1.saturating_sub(1) as i32;
        let area = [
            (sx - pad_x).clamp(0, max_sx),
            (sy - pad_y).clamp(0, max_sy),
            (sx + pad_x).clamp(0, max_sx),
            (sy + pad_y).clamp(0, max_sy),
        ];
        // Use `whole.closer(...)` so the attached description contains the exact sent-space affine formula.
        let view = whole.closer(area);
        if let Ok(jpeg) = view.jpeg(frame, quality) {
            let kb = jpeg.len() / 1024;
            let data_url = format!(
                "data:image/jpeg;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&jpeg)
            );
            extras.push(ExtraImage {
                data_url,
                text: format!(
                    "疑似小目标/密集区域的局部高清放大图（请按公式换算回全图坐标）：{}",
                    view.text
                ),
                kb,
                once: true,
            });
            closer_attached = true;
        }
    }

    (extras, closer_attached, pressed_attached)
}

async fn read_responses_body(resp: reqwest::Response) -> Result<String> {
    let ct = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !ct.contains("text/event-stream") {
        return Ok(resp.text().await.unwrap_or_default());
    }
    use futures_util::StreamExt;
    let mut stream = resp.bytes_stream();
    let mut buf = Vec::new();
    let mut text = String::new();
    while let Some(chunk) = stream.next().await {
        let bytes = chunk.context("读取 Responses SSE 流失败")?;
        buf.extend_from_slice(&bytes);
        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let mut line = buf.drain(..=pos).collect::<Vec<u8>>();
            if line.last() == Some(&b'\n') {
                line.pop();
            }
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let s = String::from_utf8_lossy(&line);
            text.push_str(&s);
            text.push('\n');
            if let Some(data) = s.strip_prefix("data:") {
                let d = data.trim();
                if d == "[DONE]" {
                    return Ok(text);
                }
                if let Ok(ev) = serde_json::from_str::<Value>(d)
                    && matches!(
                        ev["type"].as_str(),
                        Some(
                            "response.completed"
                                | "response.failed"
                                | "response.incomplete"
                                | "error"
                        )
                    )
                {
                    return Ok(text);
                }
            }
        }
    }
    if !buf.is_empty() {
        text.push_str(&String::from_utf8_lossy(&buf));
    }
    Ok(text)
}

fn classify_http_error(status: reqwest::StatusCode, body: &str, api_label: &str) -> String {
    let code = status.as_u16();
    let lower = body.to_ascii_lowercase();
    let is_quota = lower.contains("usage_limit_reached")
        || lower.contains("rate_limit_exceeded")
        || lower.contains("insufficient_quota")
        || lower.contains("billing_hard_limit_reached")
        || lower.contains("quota exceeded");
    if code == 402 || (code == 429 && lower.contains("insufficient_quota")) {
        return format!("额度或余额不足（{api_label} HTTP {code}），请检查账号额度或切换渠道");
    }
    if code == 429 || is_quota {
        return format!("已达使用额度上限或触发限流（{api_label} HTTP {code}），请稍后重试或切换模型渠道");
    }
    if code == 401 {
        return format!("鉴权失败（{api_label} HTTP 401）：API Key 无效或 ChatGPT 登录已过期，请在设置中更新");
    }
    if code == 403 {
        return format!("无权限访问该模型或账号受限（{api_label} HTTP 403），请检查模型权限或切换账号");
    }
    if code == 404 {
        return format!("接口地址或模型不存在（{api_label} HTTP 404），请检查 Base URL 与模型名");
    }
    if (500..=599).contains(&code) {
        return format!("服务端临时异常（{api_label} HTTP {code}），请稍后重试");
    }
    if lower.contains("<html") {
        return format!("{api_label} HTTP {code}：网关返回网页错误页，请检查代理或接口地址");
    }
    let snippet: String = body.trim().chars().take(180).collect();
    if snippet.is_empty() {
        format!("{api_label} HTTP {code} 请求失败")
    } else {
        format!("{api_label} HTTP {code}: {snippet}")
    }
}

fn classify_transport_error(err: &reqwest::Error) -> String {
    let raw = err.to_string();
    let lower = raw.to_ascii_lowercase();
    if err.is_timeout() || lower.contains("timed out") {
        "连接模型超时，请检查网络/VPN/网关是否可达".into()
    } else if err.is_connect() || lower.contains("connection refused") || lower.contains("dns") {
        format!("连接模型失败（网络或网关不可达）：{raw}")
    } else if lower.contains("tls") || lower.contains("certificate") || lower.contains("ssl") {
        format!("TLS/证书握手失败，请检查代理或系统时间：{raw}")
    } else {
        format!("网络请求失败：{raw}")
    }
}

fn build_user_content(
    user_txt: &str,
    main_data_url: &str,
    extras: &[ExtraImage],
    keep_once_marker: bool,
) -> Vec<Value> {
    let mut parts = vec![
        json!({"type": "input_text", "text": user_txt}),
        json!({"type": "input_image", "image_url": main_data_url, "detail": "original"}),
    ];
    for ex in extras {
        let mut t = json!({"type": "input_text", "text": ex.text});
        let mut im = json!({"type": "input_image", "image_url": ex.data_url, "detail": "original"});
        if keep_once_marker && ex.once {
            t[ONCE] = json!(true);
            im[ONCE] = json!(true);
        }
        parts.push(t);
        parts.push(im);
    }
    parts
}

fn build_chat_content(user_txt: &str, main_data_url: &str, extras: &[ExtraImage]) -> Vec<Value> {
    let mut parts = vec![
        json!({"type": "text", "text": user_txt}),
        json!({"type": "image_url", "image_url": {"url": main_data_url}}),
    ];
    for ex in extras {
        parts.push(json!({"type": "text", "text": ex.text}));
        parts.push(json!({"type": "image_url", "image_url": {"url": ex.data_url}}));
    }
    parts
}

struct ModelCallResult {
    outcome: ParsedOutcome,
    api: String,
    transport: String,
    tier: String,
    conn: Option<u64>,
    lane: Option<String>,
    first_step_ms: Option<u64>,
}

async fn ensure_ws_line(
    base_url: &str,
    auth: &Auth,
    sig: &str,
    log: &Log,
) -> Option<(Line, u64, bool)> {
    let on_plan = auth.plan().is_some();
    if !should_try_ws(base_url, on_plan) {
        return None;
    }
    let (line, single_lane) = {
        let mut s = session_slot().lock().ok()?;
        if s.config_sig != sig || s.line.is_none() {
            let sig_changed = s.config_sig != sig;
            s.reset_conversation();
            s.config_sig = sig.to_string();
            if sig_changed {
                s.plain_tier = false;
                s.ws_single_lane = on_plan;
            }
            let single = s.ws_single_lane || on_plan;
            let l = Line::new(&at(base_url, "responses"), auth.clone(), log.clone())
                .on_one_lane(single);
            s.ws_single_lane = single;
            s.line = Some(l);
        }
        (s.line.clone()?, s.ws_single_lane)
    };
    line.open();
    if let Some(n) = line.number() {
        return Some((line, n, single_lane));
    }
    let deadline = Instant::now() + WS_CONNECT_WAIT;
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(40)).await;
        if let Some(n) = line.number() {
            return Some((line, n, single_lane));
        }
    }
    None
}

async fn recreate_ws_one_lane(
    base_url: &str,
    auth: &Auth,
    sig: &str,
    log: &Log,
) -> Option<(Line, u64)> {
    let line = {
        let mut s = session_slot().lock().ok()?;
        s.reset_conversation();
        s.config_sig = sig.to_string();
        s.ws_single_lane = true;
        let l = Line::new(&at(base_url, "responses"), auth.clone(), log.clone())
            .on_one_lane(true);
        s.line = Some(l.clone());
        l
    };
    line.open();
    if let Some(n) = line.number() {
        return Some((line, n));
    }
    let deadline = Instant::now() + WS_CONNECT_WAIT;
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(40)).await;
        if let Some(n) = line.number() {
            return Some((line, n));
        }
    }
    None
}

fn current_plain_tier() -> bool {
    session_slot().lock().map(|s| s.plain_tier).unwrap_or(false)
}

fn mark_plain_tier() {
    if let Ok(mut s) = session_slot().lock() {
        s.plain_tier = true;
    }
}

fn resolved_tier_label(body: &Value) -> String {
    body.get("service_tier")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("plain")
        .to_string()
}

#[allow(clippy::too_many_arguments)]
async fn call_via_ws(
    line: &Line,
    conn: u64,
    single_lane: bool,
    prev_resp_id: Option<&str>,
    prev_call_id: Option<&str>,
    prev_step_output: &str,
    prev_lane: Option<&str>,
    think: bool,
    auth: &Auth,
    base_url: &str,
    model: &str,
    sys: &str,
    user_txt: &str,
    main_data_url: &str,
    extras: &[ExtraImage],
    sent: (u32, u32),
    native: (u32, u32),
    use_fast_tier: bool,
    stream_tx: Option<Arc<StreamChannel>>,
    t_model: Instant,
) -> Result<ModelCallResult> {
    let effort = if think { "low" } else { "none" };
    let mut input = Vec::new();
    let use_prev = match (prev_resp_id, prev_call_id) {
        (Some(prev), Some(cid)) if !prev.is_empty() && !cid.is_empty() => {
            let out_text = if prev_step_output.trim().is_empty() {
                "previous task completed; starting new task".to_string()
            } else {
                prev_step_output.to_string()
            };
            input.push(json!({
                "type": "function_call_output",
                "call_id": cid,
                "output": out_text,
            }));
            Some(prev)
        }
        _ => None,
    };
    input.push(json!({
        "role": "user",
        "content": build_user_content(user_txt, main_data_url, extras, true)
    }));
    let mut body = json!({
        "model": model,
        "store": false,
        "reasoning": {"effort": effort},
        "tool_choice": "required",
        "instructions": sys,
        "tools": responses_tools(),
        "input": input,
    });
    if use_fast_tier && !is_deepseek(base_url, model) {
        body["service_tier"] = json!("fast");
    }
    if let Some(prev) = use_prev {
        body["previous_response_id"] = json!(prev);
    }
    if let Some(p) = auth.plan() {
        p.fit(&mut body)?;
    }
    let tier = resolved_tier_label(&body);
    let mut ans = line.ask(conn, body, use_prev.and(prev_lane))?;
    let mut completed: Option<Value> = None;
    let mut fallback_call: Option<(String, String, Option<String>)> = None;
    let mut active_item_id = String::new();
    let mut active_call_name = String::new();
    let mut args_buf = String::new();
    let mut emitted_count: usize = 0;
    let mut aborted_early = false;
    let mut first_step_ms: Option<u64> = None;
    while let Some(ev) = ans.events.recv().await {
        match ev["type"].as_str().unwrap_or("") {
            "response.output_item.added" => {
                if ev["item"]["type"] == "function_call" && active_item_id.is_empty() {
                    active_item_id = ev["item"]["id"].as_str().unwrap_or("").to_string();
                    active_call_name = ev["item"]["name"]
                        .as_str()
                        .unwrap_or("")
                        .trim()
                        .to_ascii_lowercase();
                    args_buf.clear();
                }
            }
            "response.function_call_arguments.delta" => {
                let item_id = ev["item_id"].as_str().unwrap_or("");
                if !active_item_id.is_empty() && item_id == active_item_id {
                    args_buf.push_str(ev["delta"].as_str().unwrap_or(""));
                    if active_call_name == "act"
                        && !aborted_early
                        && let Some(ref tx) = stream_tx
                    {
                        let objs = extract_complete_act_steps(&args_buf);
                        for (idx, item) in objs.iter().enumerate().skip(emitted_count) {
                            let Ok(dec) = parse_act_step_value(item, "", idx, sent, native) else {
                                aborted_early = true;
                                break;
                            };
                            if decision_is_sensitive(&dec) {
                                aborted_early = true;
                                break;
                            }
                            if first_step_ms.is_none() {
                                first_step_ms = Some(t_model.elapsed().as_millis() as u64);
                            }
                            tx.push_event(
                                json!({
                                    "type": "step",
                                    "index": idx,
                                    "decision": dec,
                                })
                                .to_string(),
                                true,
                            );
                            emitted_count = idx + 1;
                        }
                    }
                }
            }
            "response.completed" | "response.incomplete" => {
                completed = Some(ev["response"].clone());
                break;
            }
            "response.output_item.done" => {
                if ev["item"]["type"] == "function_call"
                    && let (Some(name), Some(args)) = (
                        ev["item"]["name"].as_str(),
                        ev["item"]["arguments"].as_str(),
                    )
                {
                    let cid = ev["item"]["call_id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(String::from);
                    fallback_call = Some((name.into(), args.into(), cid));
                    if emitted_count == 0
                        && !aborted_early
                        && let Some(ref tx) = stream_tx
                    {
                        let lower = name.trim().to_ascii_lowercase();
                        if matches!(
                            lower.as_str(),
                            "tap" | "long_press" | "swipe" | "input_text" | "press_key" | "open_app"
                        ) && let Ok(val) = serde_json::from_str::<Value>(args)
                            && let Ok(dec) = parse_decision(&lower, &val, sent, native)
                        {
                            if decision_is_sensitive(&dec) {
                                aborted_early = true;
                            } else {
                                first_step_ms = Some(t_model.elapsed().as_millis() as u64);
                                tx.push_event(
                                    json!({
                                        "type": "step",
                                        "index": 0,
                                        "decision": dec,
                                    })
                                    .to_string(),
                                    true,
                                );
                                emitted_count = 1;
                            }
                        }
                    }
                }
            }
            "response.function_call_arguments.done" => {
                if let (Some(name), Some(args)) = (ev["name"].as_str(), ev["arguments"].as_str()) {
                    let cid = ev["call_id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(String::from)
                        .or_else(|| fallback_call.as_ref().and_then(|f| f.2.clone()));
                    fallback_call = Some((name.into(), args.into(), cid));
                    if emitted_count == 0
                        && !aborted_early
                        && let Some(ref tx) = stream_tx
                    {
                        let lower = name.trim().to_ascii_lowercase();
                        if matches!(
                            lower.as_str(),
                            "tap" | "long_press" | "swipe" | "input_text" | "press_key" | "open_app"
                        ) && let Ok(val) = serde_json::from_str::<Value>(args)
                            && let Ok(dec) = parse_decision(&lower, &val, sent, native)
                        {
                            if decision_is_sensitive(&dec) {
                                aborted_early = true;
                            } else {
                                first_step_ms = Some(t_model.elapsed().as_millis() as u64);
                                tx.push_event(
                                    json!({
                                        "type": "step",
                                        "index": 0,
                                        "decision": dec,
                                    })
                                    .to_string(),
                                    true,
                                );
                                emitted_count = 1;
                            }
                        }
                    }
                }
            }
            "response.failed" | "error" => {
                let msg = ev["response"]["error"]["message"]
                    .as_str()
                    .or_else(|| ev["error"]["message"].as_str())
                    .or_else(|| ev["message"].as_str())
                    .unwrap_or("WebSocket 响应错误");
                bail!("{msg}");
            }
            _ => {}
        }
    }
    let resp = completed.context("WebSocket 长连接提前结束")?;
    let outcome = extract_from_responses_value(&resp, fallback_call, sent, native)?;
    Ok(ModelCallResult {
        outcome,
        api: "responses".into(),
        transport: if single_lane {
            "ws_one_lane".into()
        } else {
            "ws_multilane".into()
        },
        tier,
        conn: Some(conn),
        lane: Some(ans.lane),
        first_step_ms,
    })
}

async fn call_model_http(
    http: &reqwest::Client,
    auth: &Auth,
    base_url: &str,
    model: &str,
    sys: &str,
    user_txt: &str,
    main_data_url: &str,
    extras: &[ExtraImage],
    sent: (u32, u32),
    native: (u32, u32),
    think: bool,
) -> Result<ModelCallResult> {
    let auth_header = auth.header().await?;
    let effort = if think { "low" } else { "none" };
    let mut use_fast = !is_deepseek(base_url, model) && !current_plain_tier();
    let mut resp_body = json!({
        "model": model,
        "stream": true,
        "store": false,
        "reasoning": {"effort": effort},
        "tool_choice": "required",
        "instructions": sys,
        "tools": responses_tools(),
        "input": [{
            "role": "user",
            "content": build_user_content(user_txt, main_data_url, extras, false)
        }]
    });
    if use_fast {
        resp_body["service_tier"] = json!("fast");
    }
    if let Some(p) = auth.plan() {
        p.fit(&mut resp_body)?;
    }

    let is_official_ds = auth.plan().is_none() && settings::same_url(base_url, settings::DEEPSEEK_URL);
    let candidate_urls: Vec<String> = if is_official_ds {
        vec![
            "https://api.deepseek.com/beta/responses".to_string(),
            at(base_url, "responses"),
        ]
    } else {
        vec![at(base_url, "responses")]
    };

    let mut primary_err: Option<String> = None;
    let mut allow_chat_fallback = false;
    for (idx, responses_url) in candidate_urls.iter().enumerate() {
        let mut retried_tier = false;
        loop {
            let tier = resolved_tier_label(&resp_body);
            let r = http
                .post(responses_url)
                .header(AUTHORIZATION, auth_header.clone())
                .header(CONTENT_TYPE, "application/json")
                .body(resp_body.to_string())
                .send()
                .await;

            match r {
                Ok(resp) => {
                    let st = resp.status();
                    if st.is_success() {
                        let body_text = read_responses_body(resp).await?;
                        let outcome = extract_outcome_from_responses_text(&body_text, sent, native)?;
                        return Ok(ModelCallResult {
                            outcome,
                            api: "responses".into(),
                            transport: if is_official_ds && idx == 0 {
                                "http_deepseek_beta_responses".into()
                            } else {
                                "http_responses".into()
                            },
                            tier,
                            conn: None,
                            lane: None,
                            first_step_ms: None,
                        });
                    }
                    let body_text = resp.text().await.unwrap_or_default();
                    if st.as_u16() == 400
                        && use_fast
                        && !retried_tier
                        && is_service_tier_error(&body_text)
                    {
                        retried_tier = true;
                        use_fast = false;
                        mark_plain_tier();
                        if let Some(obj) = resp_body.as_object_mut() {
                            obj.remove("service_tier");
                        }
                        continue;
                    }
                    let err_msg = classify_http_error(st, &body_text, "Responses");
                    // Official DeepSeek: if `/beta/responses` strict endpoint rejected with 4xx, try `/responses`.
                    if is_official_ds && idx == 0 && matches!(st.as_u16(), 400 | 404 | 405 | 410 | 422 | 501) {
                        primary_err = Some(err_msg);
                        break;
                    }
                    if auth.plan().is_none() && matches!(st.as_u16(), 404 | 405 | 501) {
                        primary_err = Some(err_msg);
                        allow_chat_fallback = true;
                        break;
                    }
                    bail!("{err_msg}");
                }
                Err(e) => bail!("{}", classify_transport_error(&e)),
            }
        }
        if allow_chat_fallback {
            break;
        }
    }

    if !allow_chat_fallback {
        bail!("{}", primary_err.unwrap_or_else(|| "Responses 请求失败".into()));
    }

    let chat_url = at(base_url, "chat/completions");
    let chat_body = json!({
        "model": model,
        "stream": false,
        "tool_choice": "required",
        "tools": chat_tools(),
        "messages": [
            {"role": "system", "content": sys},
            {"role": "user", "content": build_chat_content(user_txt, main_data_url, extras)}
        ]
    });
    let r = match http
        .post(&chat_url)
        .header(AUTHORIZATION, auth_header)
        .header(CONTENT_TYPE, "application/json")
        .body(chat_body.to_string())
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(e) => {
            let chat_err = classify_transport_error(&e);
            if let Some(pe) = primary_err {
                bail!("{pe}（Chat Completions 回退亦失败：{chat_err}）");
            }
            bail!("{chat_err}");
        }
    };
    let st = r.status();
    let body_text = r.text().await.unwrap_or_default();
    if !st.is_success() {
        let chat_err = classify_http_error(st, &body_text, "Chat Completions");
        if let Some(pe) = primary_err {
            bail!("{pe}（Chat Completions 回退亦失败：{chat_err}）");
        }
        bail!("{chat_err}");
    }
    let (dec, steps, usage) = extract_from_chat_text(&body_text, sent, native)?;
    Ok(ModelCallResult {
        outcome: ParsedOutcome {
            decision: dec,
            steps,
            finish: false,
            finish_summary: String::new(),
            usage,
            response_id: None,
            call_id: None,
        },
        api: "chat_completions".into(),
        transport: "http_chat".into(),
        tier: "plain".into(),
        conn: None,
        lane: None,
        first_step_ms: None,
    })
}

/// Races two identical futures; returns the first `Ok`, or waits for the second if the first fails.
async fn race_twice<T, F1, F2>(f1: F1, f2: F2) -> Result<T>
where
    F1: std::future::Future<Output = Result<T>>,
    F2: std::future::Future<Output = Result<T>>,
{
    tokio::pin!(f1);
    tokio::pin!(f2);
    tokio::select! {
        r1 = &mut f1 => match r1 {
            Ok(v) => Ok(v),
            Err(_) => f2.await,
        },
        r2 = &mut f2 => match r2 {
            Ok(v) => Ok(v),
            Err(_) => f1.await,
        },
    }
}

enum SecondLookOutcome {
    At(i32, i32),
    NotHere,
    Unclear,
}

/// Opt-in pre-tap enlarged verification (`dab3b09`).
async fn refine_tap_before_press(
    http: &reqwest::Client,
    auth: &Auth,
    base_url: &str,
    model: &str,
    frame: &Frame,
    native: (u32, u32),
    sent: (u32, u32),
    scale: f64,
    tap_native: (i32, i32),
    target: &str,
    hold: Hold,
    quality: u8,
) -> SecondLookOutcome {
    let whole = Whole {
        screen: (frame.w, frame.h),
        sent,
        scale: scale.clamp(1.0, 1.25),
    };
    let tap_sent = (
        ((tap_native.0 as f64 * sent.0 as f64) / native.0.max(1) as f64).round() as i32,
        ((tap_native.1 as f64 * sent.1 as f64) / native.1.max(1) as f64).round() as i32,
    );
    let near: View = whole.near(tap_sent);
    let jpeg = match near.jpeg(frame, quality) {
        Ok(j) => j,
        Err(_) => {
            hold.settle(0.0, json!({"skipped": true, "reason": "encode_failed"}));
            return SecondLookOutcome::Unclear;
        }
    };
    let data_url = format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&jpeg)
    );
    let prompt = format!(
        "这是目标区域的高清放大图（尺寸 {}x{}）。请找出「{}」的精确点击中心 (x, y) 并调用 point；如果图里确实没有该目标，请调用 not_here。",
        near.size.0, near.size.1, target
    );
    let tools = json!([
        {
            "type": "function",
            "name": "point",
            "description": "目标中心在这张放大图中的像素坐标 (x, y)",
            "parameters": {
                "type": "object",
                "properties": {
                    "x": {"type": "number"},
                    "y": {"type": "number"}
                },
                "required": ["x", "y"]
            }
        },
        {
            "type": "function",
            "name": "not_here",
            "description": "这张放大图中没有要找的目标",
            "parameters": {"type": "object", "properties": {}}
        }
    ]);
    let auth_header = match auth.header().await {
        Ok(h) => h,
        Err(_) => {
            hold.settle(0.0, json!({"skipped": true, "reason": "auth_header_failed"}));
            return SecondLookOutcome::Unclear;
        }
    };
    let mut body = json!({
        "model": model,
        "stream": true,
        "store": false,
        "reasoning": {"effort": "none"},
        "tool_choice": "required",
        "tools": tools,
        "input": [{
            "role": "user",
            "content": [
                {"type": "input_text", "text": prompt},
                {"type": "input_image", "image_url": data_url, "detail": "original"}
            ]
        }]
    });
    if let Some(p) = auth.plan() {
        if p.fit(&mut body).is_err() {
            hold.settle(0.0, json!({"skipped": true, "reason": "plan_fit_failed"}));
            return SecondLookOutcome::Unclear;
        }
    }
    let endpoint = if auth.plan().is_none() && settings::same_url(base_url, settings::DEEPSEEK_URL) {
        "https://api.deepseek.com/beta/responses".to_string()
    } else {
        at(base_url, "responses")
    };
    let req = http
        .post(endpoint)
        .header(AUTHORIZATION, auth_header)
        .header(CONTENT_TYPE, "application/json")
        .body(body.to_string())
        .send();
    let Ok(Ok(resp)) = tokio::time::timeout(SECOND_LOOK_TIMEOUT, req).await else {
        hold.settle(0.0, json!({"skipped": true, "reason": "request_error_or_timeout"}));
        return SecondLookOutcome::Unclear;
    };
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        // Skip cleanly on 4xx (especially 404/405 when `/responses` is unsupported) without phantom charge.
        if (400..500).contains(&code) {
            hold.settle(0.0, json!({"skipped": true, "http_status": code}));
        }
        return SecondLookOutcome::Unclear;
    }
    let Ok(Ok(txt)) = tokio::time::timeout(SECOND_LOOK_TIMEOUT, read_responses_body(resp)).await else {
        return SecondLookOutcome::Unclear;
    };
    let trimmed = txt.trim();
    let mut call_name: Option<String> = None;
    let mut call_args = Value::Null;
    let mut usage = Value::Null;
    if trimmed.starts_with('{') {
        if let Ok(root) = serde_json::from_str::<Value>(trimmed) {
            usage = root["usage"].clone();
            if let Some(arr) = root["output"].as_array() {
                for item in arr {
                    if item["type"] == "function_call" {
                        call_name = item["name"].as_str().map(String::from);
                        call_args = parse_args_value(&item["arguments"]);
                        break;
                    }
                }
            }
        }
    } else {
        for line in trimmed.lines() {
            let Some(d) = line.strip_prefix("data:").map(str::trim) else {
                continue;
            };
            if let Ok(ev) = serde_json::from_str::<Value>(d) {
                match ev["type"].as_str().unwrap_or("") {
                    "response.output_item.done" if ev["item"]["type"] == "function_call" => {
                        call_name = ev["item"]["name"].as_str().map(String::from);
                        call_args = parse_args_value(&ev["item"]["arguments"]);
                    }
                    "response.completed" => {
                        usage = ev["response"]["usage"].clone();
                        if call_name.is_none()
                            && let Some(arr) = ev["response"]["output"].as_array()
                        {
                            for item in arr {
                                if item["type"] == "function_call" {
                                    call_name = item["name"].as_str().map(String::from);
                                    call_args = parse_args_value(&item["arguments"]);
                                    break;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    let worth = token_cost(model, &Price::default(), "", &usage);
    if auth.plan().is_none() {
        hold.settle(worth, json!({"model": model, "second_look": true, "usage": usage}));
    } else {
        hold.settle(0.0, json!({"model": model, "second_look": true, "plan": true, "worth": worth, "usage": usage}));
    }
    match call_name.as_deref() {
        Some("not_here") => SecondLookOutcome::NotHere,
        Some("point") => {
            let (Some(u), Some(v)) = (
                call_args["x"].as_f64().filter(|x| (0.0..=near.size.0 as f64).contains(x)),
                call_args["y"].as_f64().filter(|y| (0.0..=near.size.1 as f64).contains(y)),
            ) else {
                return SecondLookOutcome::Unclear;
            };
            let on_sent = whole.on_whole(&near, (u, v));
            let (nx, ny) = to_native(
                on_sent.0.clamp(0, sent.0.saturating_sub(1) as i32),
                on_sent.1.clamp(0, sent.1.saturating_sub(1) as i32),
                sent,
                native,
            );
            SecondLookOutcome::At(nx, ny)
        }
        _ => SecondLookOutcome::Unclear,
    }
}

/// Legacy signature preserved for callers without extended UI-tree / diff context.
pub fn plan_step_blocking(
    task: &str,
    step: u32,
    max_steps: u32,
    history_json: &str,
    screen_w: u32,
    screen_h: u32,
) -> StepResponse {
    plan_step_blocking_ext(
        task,
        step,
        max_steps,
        history_json,
        screen_w,
        screen_h,
        "",
        "",
        false,
    )
}

/// Full closed-loop planning entrypoint called from a background Kotlin thread (via JNI).
#[allow(clippy::too_many_arguments)]
pub fn plan_step_blocking_ext(
    task: &str,
    step: u32,
    max_steps: u32,
    history_json: &str,
    screen_w: u32,
    screen_h: u32,
    ui_tree_text: &str,
    meanwhile_note: &str,
    prev_unmoved: bool,
) -> StepResponse {
    plan_step_blocking_internal(
        task,
        step,
        max_steps,
        history_json,
        screen_w,
        screen_h,
        ui_tree_text,
        meanwhile_note,
        prev_unmoved,
        false,
        false,
        None,
        None,
        None,
        None,
    )
}

/// Starts a non-hybrid planning step asynchronously, streaming completed `act` sub-steps
/// (or immediate single actions) through `poll_step_event(step_gen, timeout_ms)` before
/// pushing the final `{"type":"final","response":...}` event and closing the channel.
#[allow(clippy::too_many_arguments)]
pub fn start_step_async_ext(
    task: &str,
    step: u32,
    max_steps: u32,
    history_json: &str,
    screen_w: u32,
    screen_h: u32,
    ui_tree_text: &str,
    meanwhile_note: &str,
    prev_unmoved: bool,
) -> u64 {
    let step_gen = STEP_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let ch = StreamChannel::new();
    if let Ok(mut g) = stream_slot().lock()
        && let Some((_, prev)) = g.replace((step_gen, ch.clone()))
    {
        prev.close();
    }
    let task_s = task.to_string();
    let hist_s = history_json.to_string();
    let tree_s = ui_tree_text.to_string();
    let note_s = meanwhile_note.to_string();
    let ch_bg = ch.clone();
    std::thread::Builder::new()
        .name(format!("sayhand-step-{step_gen}"))
        .spawn(move || {
            let resp = plan_step_blocking_internal(
                &task_s,
                step,
                max_steps,
                &hist_s,
                screen_w,
                screen_h,
                &tree_s,
                &note_s,
                prev_unmoved,
                false,
                false,
                None,
                None,
                Some(step_gen),
                Some(ch_bg.clone()),
            );
            let final_ev = json!({
                "type": "final",
                "response": resp,
            })
            .to_string();
            ch_bg.push_event(final_ev, false);
            ch_bg.close();
        })
        .ok();
    step_gen
}

/// Polls the next streaming event (`"step"`, `"final"`, `"timeout"`, or `"closed"`)
/// for an in-flight `start_step_async_ext` planning step.
pub fn poll_step_event(step_gen: u64, timeout_ms: u64) -> String {
    let ch_opt = stream_slot()
        .lock()
        .ok()
        .and_then(|g| g.as_ref().filter(|(id, _)| *id == step_gen).map(|(_, c)| c.clone()));
    match ch_opt {
        Some(ch) => {
            let ev = ch.poll(Duration::from_millis(timeout_ms.clamp(0, 5000)));
            if ev == r#"{"type":"closed"}"#
                && let Ok(mut g) = stream_slot().lock()
                && g.as_ref().is_some_and(|(id, _)| *id == step_gen)
            {
                g.take();
            }
            ev
        }
        None => r#"{"type":"closed"}"#.into(),
    }
}

/// Hybrid escalation entrypoint: encodes current screenshot at upstream default HD quality (`85`,
/// `crate::frame::FULL`), attaches `pressed` red-ring or `near` zoom crop when hint coordinates are
/// provided, and enables pre-tap enlarged verification (`dab3b09`) for small/dense/missed clicks.
#[allow(clippy::too_many_arguments)]
pub fn plan_hybrid_escalation_blocking(
    task: &str,
    step: u32,
    max_steps: u32,
    history_json: &str,
    screen_w: u32,
    screen_h: u32,
    ui_tree_text: &str,
    context_note: &str,
    reason: &str,
    hint_x: Option<i32>,
    hint_y: Option<i32>,
) -> StepResponse {
    let esc_reason = crate::minicpm_duplex::classify_escalation_reason(reason);
    let from_missed = matches!(
        esc_reason,
        crate::minicpm_duplex::EscalationReason::NoChange
            | crate::minicpm_duplex::EscalationReason::MissedClick
    );
    let force_precise = matches!(
        esc_reason,
        crate::minicpm_duplex::EscalationReason::SmallOrDense
            | crate::minicpm_duplex::EscalationReason::NoChange
            | crate::minicpm_duplex::EscalationReason::MissedClick
    );
    let hint_xy = hint_x.zip(hint_y);
    let (prev_unmoved, pressed_override, crop_near_hint) = if from_missed {
        (true, hint_xy, None)
    } else {
        (false, None, hint_xy)
    };
    let note = format!(
        "【混合模式升级·{} ({})】{}",
        esc_reason.label_zh(),
        esc_reason.as_str(),
        context_note.trim()
    );
    plan_step_blocking_internal(
        task,
        step,
        max_steps,
        history_json,
        screen_w,
        screen_h,
        ui_tree_text,
        &note,
        prev_unmoved,
        true,
        force_precise,
        pressed_override,
        crop_near_hint,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
fn plan_step_blocking_internal(
    task: &str,
    step: u32,
    max_steps: u32,
    history_json: &str,
    screen_w: u32,
    screen_h: u32,
    ui_tree_text: &str,
    meanwhile_note: &str,
    prev_unmoved: bool,
    hd_escalation: bool,
    force_precise: bool,
    pressed_override: Option<(i32, i32)>,
    crop_near_hint: Option<(i32, i32)>,
    preset_gen: Option<u64>,
    stream_tx: Option<Arc<StreamChannel>>,
) -> StepResponse {
    voice::ensure_tls_provider();
    let task_trimmed = task.trim();
    if task_trimmed.is_empty() {
        return StepResponse::err("指令为空，无法执行".into(), false);
    }
    let Some(frame) = crate::capture::frame_store().latest() else {
        return StepResponse::err("尚未获取到屏幕截图（请开启无障碍或录屏权限）".into(), false);
    };

    let disp = displays::get_primary();
    let native_override = if screen_w > 0 && screen_h > 0 {
        (screen_w, screen_h)
    } else if disp.w > 0 && disp.h > 0 {
        (disp.w, disp.h)
    } else {
        (frame.w, frame.h)
    };
    let dpi_scale = if disp.dpi > 0 {
        (disp.dpi as f64 / 160.0).clamp(1.0, 3.5)
    } else {
        2.5
    };

    let cfg = settings::current();
    let key_slot = settings::active_provider_slot(&cfg);
    let key_tail = settings::key_tail(cfg.key_slot(key_slot));
    let (auth, base_url, model) = match resolve_auth_and_url(&cfg) {
        Ok(v) => v,
        Err(e) => return StepResponse::err(format!("{e:#}"), false),
    };
    let on_plan = auth.plan().is_some();
    let rt = match voice::runtime() {
        Ok(r) => r,
        Err(e) => return StepResponse::err(format!("{e:#}"), false),
    };
    let http = match shared_http() {
        Ok(c) => c,
        Err(e) => return StepResponse::err(format!("HTTP 客户端初始化失败: {e:#}"), false),
    };
    let (ledger, log) = match open_ledger_and_log(&cfg, on_plan) {
        Ok(v) => v,
        Err(e) => return StepResponse::err(format!("初始化账本/日志失败: {e:#}"), false),
    };

    let step_gen = preset_gen.unwrap_or_else(|| STEP_GEN.fetch_add(1, Ordering::SeqCst) + 1);
    let (cancel_tx, cancel_rx) = oneshot::channel();
    if let Ok(mut g) = cancel_slot().lock() {
        if let Some((_, prev)) = g.replace((step_gen, cancel_tx)) {
            let _ = prev.send(());
        }
    }

    let t0 = Instant::now();
    let upload_height = upload_max_height(hd_escalation);
    let jpeg_q = if hd_escalation {
        UPSTREAM_HD_JPEG_QUALITY
    } else {
        JPEG_QUALITY
    };
    let (jpeg, sent, native) = match encode_frame_with_quality(&frame, native_override, upload_height, jpeg_q) {
        Ok(v) => v,
        Err(e) => return StepResponse::err(format!("截图编码失败: {e:#}"), false),
    };
    let main_data_url = format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(&jpeg)
    );
    let encode_ms = t0.elapsed().as_millis() as u64;

    // Pull pending `look_closer` crop and previous unmoved tap for red-ring zoom.
    let sig = config_signature(&base_url, &model, &cfg.auth_mode);
    let keep_limit = keep_tokens_limit(&base_url, &model);
    let (pending_closer, prev_tap, prev_resp_id, prev_call_id, prev_lane, clearing_notice) = {
        let mut s = session_slot().lock().unwrap_or_else(|e| e.into_inner());
        if hd_escalation && step == 1 {
            // Isolate fresh hybrid escalations from any prior desktop/agent conversation chain.
            s.reset_conversation();
            s.pending_closer = None;
            s.not_there.clear();
        }
        if s.last_activity_at.is_some_and(|t| t.elapsed() > SESSION_IDLE_RESET) {
            s.reset_conversation();
        }
        if s.config_sig != sig || s.tokens_used > keep_limit {
            let sig_changed = s.config_sig != sig;
            s.reset_conversation();
            s.config_sig = sig.clone();
            if sig_changed {
                s.plain_tier = false;
                s.ws_single_lane = on_plan;
            }
        }
        let warn_now = !s.cleared_warned
            && s.tokens_used as f64 >= keep_limit as f64 * CLEARING_SHARE;
        if warn_now {
            s.cleared_warned = true;
        }
        let tap = pressed_override.or_else(|| if prev_unmoved { s.last_tap_native } else { None });
        (
            s.pending_closer.take(),
            tap,
            s.last_response_id.clone(),
            s.last_call_id.clone(),
            s.last_lane.clone(),
            warn_now,
        )
    };

    let (extras, closer_attached, pressed_ring_attached) =
        build_extra_views_with_quality(
            &frame,
            native,
            sent,
            dpi_scale,
            pending_closer,
            prev_tap,
            crop_near_hint,
            jpeg_q,
        );
    let image_count = 1 + extras.len();
    let image_kb = jpeg.len() / 1024 + extras.iter().map(|e| e.kb).sum::<usize>();

    // Hard budget gate before sending request (upstream `Ledger::hold`).
    let Some(hold) = ledger.hold(&model, "", image_count) else {
        let msg = format!(
            "已达到费用上限（每日 ${:.2} / 累计 ${:.2}），已停止请求；请在设置中调整预算",
            cfg.budget_daily_usd, cfg.budget_total_usd
        );
        return StepResponse::budget_err(msg);
    };

    let sys = system_prompt();
    let user_txt = user_message_text(
        task_trimmed,
        step,
        max_steps,
        sent,
        native,
        history_json,
        ui_tree_text,
        meanwhile_note,
        clearing_notice,
    );
    let last_step_output = latest_history_entry(history_json);
    let think_step = step_needs_think(
        task_trimmed,
        step,
        prev_unmoved,
        is_repeated_stuck(history_json),
        meanwhile_note,
    );

    let want_twice = cfg.twice && !on_plan;
    let enable_stream_tx = if !hd_escalation && !cfg.precise_click && !force_precise {
        stream_tx
    } else {
        None
    };
    let mut hedged_twice = false;
    let mut ws_reused = false;
    let mut off_lane_think = false;
    let mut ws_wait_ms: u64 = 0;
    let mut model_ms: u64 = 0;
    let mut precise_moved: Option<[i32; 2]> = None;
    let mut refined_miss = false;

    let res = rt.block_on(async {
        let work = async {
            let mut active_hold = Some(hold);
            // 1. Try upstream `conversation::Line` WebSocket reuse first when endpoint supports it.
            // Upstream `38e161b`: when on single-lane ChatGPT subscription AND this step wants deeper
            // thinking, ask separately over HTTP so the WS conversation lane stays clean.
            let t_ws = Instant::now();
            let ws_opt = ensure_ws_line(&base_url, &auth, &sig, &log).await;
            ws_wait_ms = t_ws.elapsed().as_millis() as u64;
            let t_model = Instant::now();
            let (call_res, winning_hold) = if let Some((line, conn, single_lane)) = ws_opt {
                if should_ask_off_lane(single_lane, think_step) {
                    off_lane_think = true;
                    log.ev("android_think_off_lane", json!({"step": step, "single_lane": true}));
                    let h = active_hold.take().expect("hold present");
                    let r = call_model_http(
                        &http,
                        &auth,
                        &base_url,
                        &model,
                        &sys,
                        &user_txt,
                        &main_data_url,
                        &extras,
                        sent,
                        native,
                        think_step,
                    )
                    .await?;
                    (r, h)
                } else {
                    let conn_matches = session_slot()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .last_conn
                        == Some(conn);
                    let can_chain = conn_matches
                        && prev_resp_id.as_deref().is_some_and(|p| !p.is_empty())
                        && prev_call_id.as_deref().is_some_and(|c| !c.is_empty());
                    let prev_id = can_chain.then_some(prev_resp_id.as_deref()).flatten();
                    let prev_cid = can_chain.then_some(prev_call_id.as_deref()).flatten();
                    let ws_text = if can_chain {
                        ws_reused = true;
                        compact_ws_delta_text(
                            task_trimmed,
                            step,
                            max_steps,
                            sent,
                            native,
                            hd_escalation,
                            history_json,
                            ui_tree_text,
                            meanwhile_note,
                            clearing_notice,
                        )
                    } else {
                        user_txt.clone()
                    };
                    let use_fast = !is_deepseek(&base_url, &model) && !current_plain_tier();
                    let h1 = active_hold.take().expect("hold present");
                    let ws_try = if !single_lane && want_twice {
                        if let Some(h2) = h1.another(&model, "", image_count) {
                            hedged_twice = true;
                            let ws_fut = async {
                                let r = call_via_ws(
                                    &line,
                                    conn,
                                    single_lane,
                                    prev_id,
                                    prev_cid,
                                    &last_step_output,
                                    prev_lane.as_deref(),
                                    think_step,
                                    &auth,
                                    &base_url,
                                    &model,
                                    sys,
                                    &ws_text,
                                    &main_data_url,
                                    &extras,
                                    sent,
                                    native,
                                    use_fast,
                                    None,
                                    t_model,
                                )
                                .await;
                                match r {
                                    Ok(v) => Ok((v, h1)),
                                    Err(e) => {
                                        h1.settle(0.0, json!({"skipped": true, "reason": "ws_race_err"}));
                                        Err(e)
                                    }
                                }
                            };
                            let http_fut = async {
                                let r = call_model_http(
                                    &http,
                                    &auth,
                                    &base_url,
                                    &model,
                                    sys,
                                    &user_txt,
                                    &main_data_url,
                                    &extras,
                                    sent,
                                    native,
                                    think_step,
                                )
                                .await;
                                match r {
                                    Ok(v) => Ok((v, h2)),
                                    Err(e) => {
                                        h2.settle(0.0, json!({"skipped": true, "reason": "http_race_err"}));
                                        Err(e)
                                    }
                                }
                            };
                            race_twice(ws_fut, http_fut).await
                        } else {
                            call_via_ws(
                                &line,
                                conn,
                                single_lane,
                                prev_id,
                                prev_cid,
                                &last_step_output,
                                prev_lane.as_deref(),
                                think_step,
                                &auth,
                                &base_url,
                                &model,
                                sys,
                                &ws_text,
                                &main_data_url,
                                &extras,
                                sent,
                                native,
                                use_fast,
                                enable_stream_tx.clone(),
                                t_model,
                            )
                            .await
                            .map(|r| (r, h1))
                        }
                    } else {
                        let first_ws = call_via_ws(
                            &line,
                            conn,
                            single_lane,
                            prev_id,
                            prev_cid,
                            &last_step_output,
                            prev_lane.as_deref(),
                            think_step,
                            &auth,
                            &base_url,
                            &model,
                            sys,
                            &ws_text,
                            &main_data_url,
                            &extras,
                            sent,
                            native,
                            use_fast,
                            enable_stream_tx.clone(),
                            t_model,
                        )
                        .await;
                        match first_ws {
                            Ok(r) => Ok((r, h1)),
                            Err(e) => {
                                let err_str = format!("{e:#}");
                                let already_emitted = enable_stream_tx
                                    .as_ref()
                                    .is_some_and(|tx| tx.has_emitted_step());
                                if already_emitted {
                                    Err(e)
                                } else if use_fast && is_service_tier_error(&err_str) {
                                    mark_plain_tier();
                                    call_via_ws(
                                        &line,
                                        conn,
                                        single_lane,
                                        prev_id,
                                        prev_cid,
                                        &last_step_output,
                                        prev_lane.as_deref(),
                                        think_step,
                                        &auth,
                                        &base_url,
                                        &model,
                                        sys,
                                        &ws_text,
                                        &main_data_url,
                                        &extras,
                                        sent,
                                        native,
                                        false,
                                        enable_stream_tx.clone(),
                                        t_model,
                                    )
                                    .await
                                    .map(|r| (r, h1))
                                } else if !single_lane && !on_plan && is_stream_id_error(&err_str) {
                                    ws_reused = false;
                                    if let Some((one_lane, new_conn)) =
                                        recreate_ws_one_lane(&base_url, &auth, &sig, &log).await
                                    {
                                        call_via_ws(
                                            &one_lane,
                                            new_conn,
                                            true,
                                            None,
                                            None,
                                            &last_step_output,
                                            None,
                                            think_step,
                                            &auth,
                                            &base_url,
                                            &model,
                                            sys,
                                            &user_txt,
                                            &main_data_url,
                                            &extras,
                                            sent,
                                            native,
                                            !is_deepseek(&base_url, &model) && !current_plain_tier(),
                                            enable_stream_tx.clone(),
                                            t_model,
                                        )
                                        .await
                                        .map(|r| (r, h1))
                                    } else {
                                        Err(e)
                                    }
                                } else if prev_id.is_some() {
                                    // Stale `previous_response_id`: reset conversation and retry ONCE on same WS lane.
                                    ws_reused = false;
                                    if let Ok(mut s) = session_slot().lock() {
                                        s.reset_conversation();
                                    }
                                    log.ev(
                                        "android_ws_prev_id_retry",
                                        json!({"error": auth.redact(&err_str)}),
                                    );
                                    call_via_ws(
                                        &line,
                                        conn,
                                        single_lane,
                                        None,
                                        None,
                                        "",
                                        None,
                                        think_step,
                                        &auth,
                                        &base_url,
                                        &model,
                                        sys,
                                        &user_txt,
                                        &main_data_url,
                                        &extras,
                                        sent,
                                        native,
                                        !is_deepseek(&base_url, &model) && !current_plain_tier(),
                                        enable_stream_tx.clone(),
                                        t_model,
                                    )
                                    .await
                                    .map(|r| (r, h1))
                                } else {
                                    Err(e)
                                }
                            }
                        }
                    };
                    match ws_try {
                        Ok((v, h)) => {
                            if v.transport == "http_responses" || v.transport == "http_chat" {
                                ws_reused = false;
                            }
                            (v, h)
                        }
                        Err(e) => {
                            if enable_stream_tx
                                .as_ref()
                                .is_some_and(|tx| tx.has_emitted_step())
                            {
                                return Err(e);
                            }
                            ws_reused = false;
                            log.ev(
                                "android_ws_fallback",
                                json!({"error": auth.redact(&format!("{e:#}"))}),
                            );
                            if let Ok(mut s) = session_slot().lock() {
                                s.reset_conversation();
                            }
                            let h_fb = ledger
                                .hold(&model, "", image_count)
                                .ok_or_else(|| anyhow::anyhow!("已达到费用上限，无法执行 HTTP 回退"))?;
                            let r = call_model_http(
                                &http,
                                &auth,
                                &base_url,
                                &model,
                                &sys,
                                &user_txt,
                                &main_data_url,
                                &extras,
                                sent,
                                native,
                                think_step,
                            )
                            .await?;
                            (r, h_fb)
                        }
                    }
                }
            } else if want_twice {
                let h1 = active_hold.take().expect("hold present");
                if let Some(h2) = h1.another(&model, "", image_count) {
                    hedged_twice = true;
                    let f1 = async {
                        let r = call_model_http(
                            &http,
                            &auth,
                            &base_url,
                            &model,
                            &sys,
                            &user_txt,
                            &main_data_url,
                            &extras,
                            sent,
                            native,
                            think_step,
                        )
                        .await;
                        match r {
                            Ok(v) => Ok((v, h1)),
                            Err(e) => {
                                h1.settle(0.0, json!({"skipped": true, "reason": "race_branch1_err"}));
                                Err(e)
                            }
                        }
                    };
                    let f2 = async {
                        let r = call_model_http(
                            &http,
                            &auth,
                            &base_url,
                            &model,
                            &sys,
                            &user_txt,
                            &main_data_url,
                            &extras,
                            sent,
                            native,
                            think_step,
                        )
                        .await;
                        match r {
                            Ok(v) => Ok((v, h2)),
                            Err(e) => {
                                h2.settle(0.0, json!({"skipped": true, "reason": "race_branch2_err"}));
                                Err(e)
                            }
                        }
                    };
                    race_twice(f1, f2).await?
                } else {
                    let r = call_model_http(
                        &http,
                        &auth,
                        &base_url,
                        &model,
                        &sys,
                        &user_txt,
                        &main_data_url,
                        &extras,
                        sent,
                        native,
                        think_step,
                    )
                    .await?;
                    (r, h1)
                }
            } else {
                let h = active_hold.take().expect("hold present");
                let r = call_model_http(
                    &http,
                    &auth,
                    &base_url,
                    &model,
                    &sys,
                    &user_txt,
                    &main_data_url,
                    &extras,
                    sent,
                    native,
                    think_step,
                )
                .await?;
                (r, h)
            };

            model_ms = t_model.elapsed().as_millis() as u64;
            let mut final_dec = call_res.outcome.decision;
            let final_steps = call_res.outcome.steps;
            let final_finish = call_res.outcome.finish;
            let final_finish_summary = call_res.outcome.finish_summary;

            // 2. Opt-in pre-tap `precise_click` enlarged verification (upstream `dab3b09` + `9abd531`).
            // Covers both `Tap` and `LongPress`, rejects `not_here` instead of silently waiting,
            // and allows the model to insist after `NOT_THERE_MOST` or at the same coordinate.
            let press_target = match &final_dec {
                AndroidDecision::Tap { x, y, target, reason } => {
                    Some((false, *x, *y, 0u64, if target.is_empty() { reason.clone() } else { target.clone() }, target.clone(), reason.clone()))
                }
                AndroidDecision::LongPress { x, y, duration_ms, reason } => {
                    Some((true, *x, *y, *duration_ms, reason.clone(), String::new(), reason.clone()))
                }
                _ => None,
            };
            if (cfg.precise_click || force_precise)
                && let Some((is_long, x, y, dur_ms, label, target_s, reason_s)) = press_target
                && !label.is_empty()
            {
                let insists = session_slot()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insists((x, y));
                if !insists
                    && let Some(sl_hold) = winning_hold.another(&model, "", 1)
                {
                    match refine_tap_before_press(
                        &http,
                        &auth,
                        &base_url,
                        &model,
                        &frame,
                        native,
                        sent,
                        dpi_scale,
                        (x, y),
                        &label,
                        sl_hold,
                        jpeg_q,
                    )
                    .await
                    {
                        SecondLookOutcome::NotHere => {
                            refined_miss = true;
                            let mut s = session_slot().lock().unwrap_or_else(|e| e.into_inner());
                            s.not_there.push((x, y));
                            final_dec = AndroidDecision::Wait {
                                ms: 300,
                                reason: format!("not carried out: enlarged, that place does not show \"{label}\". Find it on the new screenshot; if certain it is this place, press it again"),
                            };
                        }
                        SecondLookOutcome::At(nx, ny) => {
                            let mut s = session_slot().lock().unwrap_or_else(|e| e.into_inner());
                            s.not_there.clear();
                            let dx = nx - x;
                            let dy = ny - y;
                            if dx.abs().max(dy.abs()) > PRECISE_HAIR_PX {
                                precise_moved = Some([dx, dy]);
                                final_dec = if is_long {
                                    AndroidDecision::LongPress {
                                        x: nx,
                                        y: ny,
                                        duration_ms: dur_ms,
                                        reason: reason_s,
                                    }
                                } else {
                                    AndroidDecision::Tap {
                                        x: nx,
                                        y: ny,
                                        target: target_s,
                                        reason: reason_s,
                                    }
                                };
                            }
                        }
                        SecondLookOutcome::Unclear => {}
                    }
                } else if insists {
                    let mut s = session_slot().lock().unwrap_or_else(|e| e.into_inner());
                    s.not_there.clear();
                }
            }

            Ok::<_, anyhow::Error>((
                final_dec,
                final_steps,
                final_finish,
                final_finish_summary,
                call_res.api,
                call_res.transport,
                call_res.tier,
                call_res.outcome.usage,
                call_res.outcome.response_id,
                call_res.outcome.call_id,
                call_res.conn,
                call_res.lane,
                call_res.first_step_ms,
                winning_hold,
            ))
        };

        tokio::select! {
            _ = cancel_rx => Ok(None),
            timed = tokio::time::timeout(STEP_TIMEOUT, work) => {
                match timed {
                    Ok(inner) => inner.map(Some),
                    Err(_) => Err(anyhow::anyhow!(
                        "主模型决策超时（{}s），请检查网关/网络后重试",
                        STEP_TIMEOUT.as_secs()
                    )),
                }
            }
        }
    });

    if let Ok(mut g) = cancel_slot().lock()
        && g.as_ref().is_some_and(|(id, _)| *id == step_gen)
    {
        g.take();
    }

    let ms = t0.elapsed().as_millis() as u64;
    match res {
        Ok(None) => StepResponse::err("已停止执行".into(), true),
        Ok(Some((mut decision, mut steps, mut finish, mut finish_summary, api, transport, tier, usage, response_id, call_id, conn, lane, first_step_ms_opt, winning_hold))) => {
            // Settle ledger cost.
            let step_tokens = usage["input_tokens"].as_u64()
                .or_else(|| usage["prompt_tokens"].as_u64())
                .unwrap_or(0)
                + usage["output_tokens"].as_u64()
                    .or_else(|| usage["completion_tokens"].as_u64())
                    .unwrap_or(0);
            let cached_tokens = usage["input_tokens_details"]["cached_tokens"]
                .as_u64()
                .unwrap_or(0);
            let first_step_ms = first_step_ms_opt.unwrap_or(model_ms);
            let worth = token_cost(&model, &Price::default(), "", &usage);
            let usd = if on_plan { 0.0 } else { worth };
            let mut settle_meta = json!({
                "model": model,
                "step": step,
                "api": api,
                "transport": transport,
                "tier": tier,
                "twice": hedged_twice,
                "usage": usage,
            });
            if on_plan {
                settle_meta["plan"] = json!(true);
                settle_meta["worth"] = json!(worth);
            }
            winning_hold.settle(usd, settle_meta);

            // Persist WS / context token state & store pending `look_closer` crop.
            // Upstream `38e161b`: an off-lane `think` call never replaces the WS `last_response_id`.
            let total_tokens = {
                let mut s = session_slot().lock().unwrap_or_else(|e| e.into_inner());
                if !off_lane_think {
                    s.last_conn = conn;
                    s.last_response_id = response_id;
                    s.last_call_id = call_id;
                    s.last_lane = lane;
                    s.last_activity_at = Some(Instant::now());
                }
                s.tokens_used = s.tokens_used.saturating_add(step_tokens);
                match &decision {
                    AndroidDecision::LookCloser { x0, y0, x1, y1, .. } => {
                        s.pending_closer = Some([*x0, *y0, *x1, *y1]);
                        s.not_there.clear();
                    }
                    AndroidDecision::Swipe { .. }
                    | AndroidDecision::PressKey { .. }
                    | AndroidDecision::InputText { .. }
                    | AndroidDecision::Tap { .. }
                    | AndroidDecision::LongPress { .. } => {
                        s.not_there.clear();
                    }
                    _ => {}
                }
                s.tokens_used
            };

            // Programmatic sensitive-action guard (Open-AutoGLM pattern) across single action and every sub-step of `act`.
            let mut needs_confirm = false;
            let sensitive_hit = if steps.is_empty() {
                decision_is_sensitive(&decision).then(|| match &decision {
                    AndroidDecision::Tap { reason, .. }
                    | AndroidDecision::LongPress { reason, .. }
                    | AndroidDecision::Swipe { reason, .. }
                    | AndroidDecision::InputText { reason, .. }
                    | AndroidDecision::PressKey { reason, .. } => reason.clone(),
                    _ => String::new(),
                })
            } else {
                steps.iter().find_map(|d| {
                    decision_is_sensitive(d).then(|| match d {
                        AndroidDecision::Tap { reason, .. }
                        | AndroidDecision::LongPress { reason, .. }
                        | AndroidDecision::Swipe { reason, .. }
                        | AndroidDecision::InputText { reason, .. }
                        | AndroidDecision::PressKey { reason, .. } => reason.clone(),
                        _ => String::new(),
                    })
                })
            };
            if let Some(hit_reason) = sensitive_hit {
                needs_confirm = true;
                finish = false;
                finish_summary.clear();
                steps.clear();
                decision = AndroidDecision::Fail {
                    reason: format!("高危操作需您手动确认：{hit_reason}"),
                };
            }
            if refined_miss {
                finish = false;
                finish_summary.clear();
            }
            let steps_count = if steps.is_empty() { 1 } else { steps.len() };

            log.ev(
                "android_agent_step",
                json!({
                    "step": step,
                    "max_steps": max_steps,
                    "model": model,
                    "key_slot": key_slot,
                    "key_tail": key_tail,
                    "api": api,
                    "transport": transport,
                    "tier": tier,
                    "twice": hedged_twice,
                    "precise_moved": precise_moved,
                    "refined_miss": refined_miss,
                    "needs_confirm": needs_confirm,
                    "closer_attached": closer_attached,
                    "pressed_ring_attached": pressed_ring_attached,
                    "tokens_used": total_tokens,
                    "cached_tokens": cached_tokens,
                    "ws_reused": ws_reused,
                    "ms": ms,
                    "encode_ms": encode_ms,
                    "ws_wait_ms": ws_wait_ms,
                    "model_ms": model_ms,
                    "first_step_ms": first_step_ms,
                    "kb": image_kb,
                    "steps_count": steps_count,
                    "sent": [sent.0, sent.1],
                    "native": [native.0, native.1],
                    "decision": decision,
                }),
            );

            StepResponse {
                ok: true,
                cancelled: false,
                decision: Some(decision),
                steps,
                steps_count,
                model,
                api,
                transport,
                tier,
                ms,
                encode_ms,
                ws_wait_ms,
                model_ms,
                first_step_ms,
                sent_w: sent.0,
                sent_h: sent.1,
                native_w: native.0,
                native_h: native.1,
                image_kb,
                kb: image_kb,
                hedged_twice,
                needs_confirm,
                refined_miss,
                budget_blocked: false,
                closer_attached,
                pressed_ring_attached,
                finish,
                finish_summary,
                ws_reused,
                off_lane_think,
                precise_moved,
                tokens_used: total_tokens,
                cached_tokens,
                error: String::new(),
            }
        }
        Err(e) => {
            let msg = auth.redact(&format!("{e:#}"));
            log.ev(
                "android_agent_step_err",
                json!({
                    "step": step,
                    "max_steps": max_steps,
                    "model": model,
                    "key_slot": key_slot,
                    "key_tail": key_tail,
                    "ms": ms,
                    "encode_ms": encode_ms,
                    "ws_wait_ms": ws_wait_ms,
                    "model_ms": model_ms,
                    "kb": image_kb,
                    "error": msg,
                }),
            );
            StepResponse {
                ok: false,
                cancelled: false,
                decision: None,
                steps: Vec::new(),
                steps_count: 0,
                model,
                api: String::new(),
                transport: String::new(),
                tier: String::new(),
                ms,
                encode_ms,
                ws_wait_ms,
                model_ms,
                first_step_ms: 0,
                sent_w: sent.0,
                sent_h: sent.1,
                native_w: native.0,
                native_h: native.1,
                image_kb,
                kb: image_kb,
                hedged_twice,
                needs_confirm: false,
                refined_miss,
                budget_blocked: false,
                closer_attached,
                pressed_ring_attached,
                finish: false,
                finish_summary: String::new(),
                ws_reused,
                off_lane_think,
                precise_moved,
                tokens_used: 0,
                cached_tokens: 0,
                error: settings::redact_text(&msg),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn classifies_http_errors_clearly() {
        let m401 = classify_http_error(reqwest::StatusCode::UNAUTHORIZED, r#"{"error":"bad key"}"#, "Responses");
        assert!(m401.contains("鉴权失败"), "{m401}");
        let m402 = classify_http_error(reqwest::StatusCode::PAYMENT_REQUIRED, "", "Responses");
        assert!(m402.contains("额度或余额不足"), "{m402}");
        let m429 = classify_http_error(
            reqwest::StatusCode::TOO_MANY_REQUESTS,
            r#"{"error":{"code":"usage_limit_reached"}}"#,
            "Responses",
        );
        assert!(m429.contains("额度上限") || m429.contains("限流"), "{m429}");
        let m_quota = classify_http_error(
            reqwest::StatusCode::TOO_MANY_REQUESTS,
            r#"{"error":{"code":"insufficient_quota"}}"#,
            "Chat Completions",
        );
        assert!(m_quota.contains("额度或余额不足"), "{m_quota}");
        let m_html = classify_http_error(reqwest::StatusCode::BAD_REQUEST, "<html>502</html>", "Responses");
        assert!(m_html.contains("网页错误页"), "{m_html}");
    }

    #[test]
    fn sensitive_action_guard_blocks_risky_and_allows_cancel() {
        assert!(is_sensitive_action("点击确认支付", ""));
        assert!(is_sensitive_action("点击", "立即付款 ¥99"));
        assert!(is_sensitive_action("永久删除全部聊天记录", ""));
        assert!(is_sensitive_action("注销账号", ""));
        // Bypass cases: dismissal words in reason must NEVER suppress risky terms.
        assert!(is_sensitive_action("关闭弹窗并确认支付", ""));
        assert!(is_sensitive_action("点击确认转账后返回", ""));
        assert!(is_sensitive_action("卸载并关闭", ""));
        assert!(is_sensitive_action("提交订单", ""));
        assert!(is_sensitive_action("下单购买", ""));
        assert!(is_sensitive_action("发送消息给老板", ""));
        assert!(is_sensitive_action("delete item", ""));
        assert!(is_sensitive_action("proceed to checkout", ""));
        // Pure dismissal/cancel controls with zero risky words are allowed.
        assert!(!is_sensitive_action("取消", ""));
        assert!(!is_sensitive_action("返回", ""));
        assert!(!is_sensitive_action("返回上一页", ""));
        assert!(!is_sensitive_action("关闭广告", "关闭"));
        assert!(!is_sensitive_action("搜索鲜花店", "搜索"));
    }

    #[test]
    fn parses_and_maps_coordinates_including_look_closer_and_tap_target() {
        let dec = parse_decision(
            "tap",
            &json!({"x": 200, "y": 400, "target": "设置按钮", "reason": "点设置"}),
            (400, 800),
            (1220, 2656),
        )
        .unwrap();
        match dec {
            AndroidDecision::Tap { x, y, target, reason } => {
                assert!((x - 611).abs() <= 2, "x={x}");
                assert!((y - 1329).abs() <= 2, "y={y}");
                assert_eq!(target, "设置按钮");
                assert_eq!(reason, "点设置");
            }
            other => panic!("unexpected {other:?}"),
        }

        let lc = parse_decision(
            "look_closer",
            &json!({"x0": 320, "y0": 50, "x1": 395, "y1": 120, "reason": "看清右上角叉号"}),
            (400, 800),
            (1220, 2656),
        )
        .unwrap();
        assert_eq!(
            lc,
            AndroidDecision::LookCloser {
                x0: 320,
                y0: 50,
                x1: 395,
                y1: 120,
                reason: "看清右上角叉号".into(),
            }
        );

        let circ = parse_decision(
            "circle",
            &json!({"x0": 100, "y0": 200, "x1": 300, "y1": 300, "text": "设置", "color": "red", "stay": "short", "reason": "圈出设置"}),
            (400, 800),
            (1200, 2400),
        )
        .unwrap();
        assert!(matches!(circ, AndroidDecision::Annotate { shape, .. } if shape == "circle"));
    }

    #[test]
    fn frame_diff_detects_static_vs_changed_region() {
        let store = FrameStore::default();
        let make = |bg: u8, patch: Option<u8>| Frame {
            w: 120,
            h: 200,
            bgra: {
                let mut v = vec![bg; 120 * 200 * 4];
                if let Some(p) = patch {
                    for y in 40..90 {
                        for x in 30..80 {
                            let i = (y * 120 + x) * 4;
                            v[i] = p;
                            v[i + 1] = p;
                            v[i + 2] = p;
                            v[i + 3] = 255;
                        }
                    }
                }
                v
            },
            x: 0,
            y: 0,
            display: 0,
            at: Instant::now(),
        };
        let f0 = make(20, None);
        let f_same = make(20, None);
        let f_changed = make(20, Some(220));
        let d0 = diff_frames(&store, &f0, &f_same, Some((55, 65)), 40);
        assert!(d0.has_before && !d0.screen_changed && !d0.region_changed);
        let d1 = diff_frames(&store, &f0, &f_changed, Some((55, 65)), 40);
        assert!(d1.has_before && d1.screen_changed && d1.region_changed);
    }

    #[test]
    fn once_marker_only_set_on_transient_extra_images() {
        let ex = vec![ExtraImage {
            data_url: "data:image/jpeg;base64,AAA".into(),
            text: "enlarged".into(),
            kb: 1,
            once: true,
        }];
        let ws_parts = build_user_content("hi", "data:image/jpeg;base64,BBB", &ex, true);
        assert!(ws_parts[0].get(ONCE).is_none());
        assert!(ws_parts[1].get(ONCE).is_none());
        assert_eq!(ws_parts[2][ONCE], json!(true));
        assert_eq!(ws_parts[3][ONCE], json!(true));

        let http_parts = build_user_content("hi", "data:image/jpeg;base64,BBB", &ex, false);
        assert!(http_parts[2].get(ONCE).is_none());
    }

    #[test]
    fn budget_ledger_hold_blocks_when_daily_limit_exceeded() {
        let p = std::env::temp_dir().join(format!("sayhand-budget-gate-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let budget = Budget {
            daily_usd: 0.01,
            total_usd: 0.0,
            ..Default::default()
        };
        let ledger = Ledger::open(&p, budget, Price::default()).unwrap();
        ledger.charge("model", 0.02, json!({"seed": true}));
        assert!(ledger.hold("gpt-6.1-terra", "", 1).is_none());
        let _ = std::fs::remove_file(&p);
    }

    #[tokio::test]
    async fn race_twice_returns_fast_ok_and_survives_single_error() {
        let winner = race_twice(
            async {
                tokio::time::sleep(Duration::from_millis(20)).await;
                Err::<&str, _>(anyhow::anyhow!("boom"))
            },
            async {
                tokio::time::sleep(Duration::from_millis(40)).await;
                Ok("fast-backup")
            },
        )
        .await
        .unwrap();
        assert_eq!(winner, "fast-backup");
    }

    #[test]
    fn parses_responses_and_sse_outputs() {
        let body = json!({
            "id": "resp_123",
            "output": [{
                "type": "function_call",
                "name": "tap",
                "arguments": "{\"x\":100,\"y\":200,\"reason\":\"打开\"}"
            }],
            "usage": {"input_tokens": 100, "output_tokens": 20}
        })
        .to_string();
        let (dec, _) = extract_from_responses_text(&body, (500, 1000), (1000, 2000)).unwrap();
        assert!(matches!(dec, AndroidDecision::Tap { x: 201, y: 401, .. }));

        let sse = "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"output\":[{\"type\":\"function_call\",\"name\":\"done\",\"arguments\":\"{\\\"summary\\\":\\\"好了\\\"}\"}]}}\n\n";
        let (dec2, _) = extract_from_responses_text(sse, (500, 1000), (1000, 2000)).unwrap();
        assert_eq!(dec2, AndroidDecision::Done { summary: "好了".into() });

        let sse_empty_completed = "data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"function_call\",\"name\":\"tap\",\"arguments\":\"{\\\"x\\\":50,\\\"y\\\":100,\\\"reason\\\":\\\"ok\\\"}\"}}\n\ndata: {\"type\":\"response.completed\",\"response\":{\"output\":[],\"usage\":{\"input_tokens\":10,\"output_tokens\":5}}}\n\n";
        let (dec3, usage3) = extract_from_responses_text(sse_empty_completed, (500, 1000), (1000, 2000)).unwrap();
        assert!(matches!(dec3, AndroidDecision::Tap { x: 101, y: 201, .. }));
        assert_eq!(usage3["input_tokens"], 10);

        let sse_args_done = "data: {\"type\":\"response.function_call_arguments.done\",\"name\":\"press_key\",\"arguments\":\"{\\\"key\\\":\\\"home\\\",\\\"reason\\\":\\\"回桌面\\\"}\"}\n\n";
        let (dec4, _) = extract_from_responses_text(sse_args_done, (500, 1000), (1000, 2000)).unwrap();
        assert_eq!(
            dec4,
            AndroidDecision::PressKey {
                key: "home".into(),
                reason: "回桌面".into(),
            }
        );
    }

    #[tokio::test]
    async fn responses_request_sets_stream_true_and_parses_sse() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}/v1");
        let saw_stream_true = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = saw_stream_true.clone();

        tokio::spawn(async move {
            let Ok((mut s, _)) = listener.accept().await else {
                return;
            };
            let mut buf = Vec::new();
            let mut tmp = [0u8; 8192];
            let body_start = loop {
                let n = s.read(&mut tmp).await.unwrap_or(0);
                if n == 0 {
                    return;
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..pos]).to_lowercase();
                    let len = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if buf.len() >= pos + 4 + len {
                        break pos + 4;
                    }
                }
            };
            let req_body = serde_json::from_slice::<Value>(&buf[body_start..]).unwrap_or(Value::Null);
            if req_body["stream"] == json!(true) {
                flag.store(true, Ordering::SeqCst);
            }
            let sse = if req_body["stream"] == json!(true) {
                concat!(
                    "event: response.output_item.done\n",
                    "data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"function_call\",\"name\":\"tap\",\"arguments\":\"{\\\"x\\\":200,\\\"y\\\":400,\\\"reason\\\":\\\"点\\\"}\"}}\n\n",
                    "event: response.completed\n",
                    "data: {\"type\":\"response.completed\",\"response\":{\"output\":[],\"usage\":{\"input_tokens\":12,\"output_tokens\":4}}}\n\n",
                )
                .to_string()
            } else {
                r#"{"detail":"Stream must be set to true"}"#.to_string()
            };
            let status = if req_body["stream"] == json!(true) { 200 } else { 400 };
            let ct = if status == 200 { "text/event-stream" } else { "application/json" };
            let resp = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{sse}",
                sse.len()
            );
            let _ = s.write_all(resp.as_bytes()).await;
        });

        let http = crate::proxy::client().build().unwrap();
        let auth = Auth::Key(Key::fake("k-test"));
        let res = call_model_http(
            &http,
            &auth,
            &base,
            "gpt-6.1-terra",
            "sys",
            "点一下",
            "data:image/jpeg;base64,AAA",
            &[],
            (400, 800),
            (1220, 2656),
            false,
        )
        .await
        .unwrap();
        assert!(saw_stream_true.load(Ordering::SeqCst), "Responses request must set stream=true");
        assert_eq!(res.api, "responses");
        assert_eq!(res.transport, "http_responses");
        assert!(matches!(res.outcome.decision, AndroidDecision::Tap { .. }));
        assert_eq!(res.outcome.usage["input_tokens"], 12);
    }

    #[tokio::test]
    async fn calls_responses_and_falls_back_to_chat_completions() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}/v1");

        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    loop {
                        let n = s.read(&mut tmp).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..pos]).to_lowercase();
                            let len = head
                                .lines()
                                .find_map(|l| l.strip_prefix("content-length:"))
                                .and_then(|v| v.trim().parse::<usize>().ok())
                                .unwrap_or(0);
                            if buf.len() >= pos + 4 + len {
                                break;
                            }
                        }
                    }
                    let req = String::from_utf8_lossy(&buf);
                    let first = req.lines().next().unwrap_or("");
                    let (status, body) = if first.contains("/v1/responses") {
                        (404, r#"{"error":"not found"}"#.to_string())
                    } else if first.contains("/v1/chat/completions") {
                        (
                            200,
                            json!({
                                "choices": [{
                                    "message": {
                                        "tool_calls": [{
                                            "type": "function",
                                            "function": {
                                                "name": "swipe",
                                                "arguments": "{\"x1\":200,\"y1\":600,\"x2\":200,\"y2\":200,\"reason\":\"翻页\"}"
                                            }
                                        }]
                                    }
                                }],
                                "usage": {"prompt_tokens": 50, "completion_tokens": 10}
                            })
                            .to_string(),
                        )
                    } else {
                        (400, "{}".into())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });

        let http = crate::proxy::client().build().unwrap();
        let auth = Auth::Key(Key::fake("k-test"));
        let res = call_model_http(
            &http,
            &auth,
            &base,
            "m-test",
            "sys",
            "向上翻页",
            "data:image/jpeg;base64,AAA",
            &[],
            (400, 800),
            (1220, 2656),
            false,
        )
        .await
        .unwrap();
        assert_eq!(res.api, "chat_completions");
        assert_eq!(res.transport, "http_chat");
        assert!(matches!(res.outcome.decision, AndroidDecision::Swipe { .. }));
    }

    #[tokio::test]
    async fn ws_one_lane_omits_stream_id_and_strips_once_marker() {
        let dir = std::env::temp_dir().join(format!("sayhand-android-ws-{}", std::process::id()));
        let (url, mut got) = conversation::tests::stand_in(|_| {
            Some(vec![
                (10, json!({"type": "response.created"})),
                (
                    10,
                    json!({
                        "type": "response.completed",
                        "response": {
                            "id": "ws_r1",
                            "output": [{
                                "type": "function_call",
                                "name": "done",
                                "arguments": "{\"summary\":\"ws-ok\"}"
                            }],
                            "usage": {"input_tokens": 15, "output_tokens": 5}
                        }
                    }),
                ),
            ])
        })
        .await;
        let log = Log::open(&dir, true).unwrap();
        let auth = Auth::Key(Key::fake("test"));
        let line = Line::new(&url, auth.clone(), log).on_one_lane(true);
        let conn = conversation::tests::connected(&line).await;
        let extras = vec![ExtraImage {
            data_url: "data:image/jpeg;base64,EX".into(),
            text: "crop".into(),
            kb: 1,
            once: true,
        }];
        let res = call_via_ws(
            &line,
            conn,
            true,
            None,
            None,
            "",
            None,
            false,
            &auth,
            &url,
            "gpt-6.1-terra",
            "sys",
            "hi",
            "data:image/jpeg;base64,MAIN",
            &extras,
            (400, 800),
            (1200, 2400),
            true,
            None,
            Instant::now(),
        )
        .await
        .unwrap();
        assert_eq!(res.transport, "ws_one_lane");
        assert_eq!(res.tier, "fast");
        assert_eq!(res.outcome.decision, AndroidDecision::Done { summary: "ws-ok".into() });
        let sent_msg = got.recv().await.unwrap();
        assert!(sent_msg.get("stream_id").is_none(), "single-lane must omit stream_id");
        assert_eq!(sent_msg["service_tier"], json!("fast"));
        let content = sent_msg["input"][0]["content"].as_array().unwrap();
        assert!(content.iter().all(|p| p.get(ONCE).is_none()), "ONCE marker must never leave client");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_act_batch_clamps_to_five_and_maps_coords() {
        let args = json!({
            "reason": "搜索并回车",
            "steps": [
                {"action": "tap", "x": 200, "y": 100},
                {"action": "input_text", "text": "玫瑰"},
                {"action": "press_key", "key": "enter"},
                {"action": "wait", "ms": 400},
                {"action": "swipe", "x1": 200, "y1": 600, "x2": 200, "y2": 200},
                {"action": "tap", "x": 10, "y": 10}
            ]
        });
        let (first, steps) = parse_decision_or_steps("act", &args, (400, 800), (1200, 2400)).unwrap();
        assert_eq!(steps.len(), MAX_ACT_STEPS, "act batch must clamp to 5");
        assert_eq!(first, steps[0]);
        assert!(matches!(steps[0], AndroidDecision::Tap { x, y, .. } if (x - 600).abs() <= 2 && (y - 300).abs() <= 2), "{:?}", steps[0]);
        assert!(matches!(steps[1], AndroidDecision::InputText { ref text, .. } if text == "玫瑰"));
        assert!(matches!(steps[2], AndroidDecision::PressKey { ref key, .. } if key == "enter"));

        // Reject invalid non-atomic sub-step inside act
        let bad = json!({"reason": "x", "steps": [{"action": "done", "summary": "ok"}]});
        assert!(parse_decision_or_steps("act", &bad, (400, 800), (1200, 2400)).is_err());
    }

    #[test]
    fn service_tier_and_stream_id_detection_and_upload_sizes_and_think_gate() {
        assert!(is_service_tier_error("Unknown parameter: 'service_tier'"));
        assert!(!is_service_tier_error("Rate limit reached"));
        assert!(is_stream_id_error("Invalid param: stream_id is not supported"));
        assert!(!is_stream_id_error("timeout"));

        assert_eq!(upload_max_height(false), 600);
        assert_eq!(upload_max_height(true), 1080);
        let (w_norm, h_norm) = compute_upload_dimensions(1080, 2400, upload_max_height(false));
        let (w_hyb, h_hyb) = compute_upload_dimensions(1080, 2400, upload_max_height(true));
        assert!(w_norm < w_hyb && h_norm < h_hyb, "600 upload must be smaller than 1080 hybrid");
        assert!(w_norm <= 512 && h_norm <= 1024, "portrait fast upload must fit 2 vision tiles: {w_norm}x{h_norm}");

        let (open_dec, open_steps, open_fin, open_sum) = parse_call_with_finish(
            "open_app",
            &json!({"name": "浏览器", "reason": "打开浏览器", "finish": true, "summary": "已打开浏览器"}),
            (460, 1022),
            (1080, 2400),
        )
        .unwrap();
        assert_eq!(open_dec, AndroidDecision::OpenApp { name: "浏览器".into(), reason: "打开浏览器".into() });
        assert!(open_steps.is_empty());
        assert!(open_fin);
        assert_eq!(open_sum, "已打开浏览器");

        let (act_first, act_steps, act_fin, act_sum) = parse_call_with_finish(
            "act",
            &json!({
                "reason": "搜索谷歌",
                "finish": true,
                "summary": "已搜索谷歌",
                "steps": [
                    {"action": "open_app", "name": "浏览器"},
                    {"action": "wait", "ms": 400},
                    {"action": "tap", "x": 200, "y": 100}
                ]
            }),
            (460, 1022),
            (1080, 2400),
        )
        .unwrap();
        assert_eq!(act_steps.len(), 3);
        assert!(matches!(act_first, AndroidDecision::OpenApp { ref name, .. } if name == "浏览器"));
        assert!(act_fin);
        assert_eq!(act_sum, "已搜索谷歌");

        // Tight think gate checks
        assert!(!step_needs_think("请帮我打开微信然后搜索一下张三的聊天记录发个表情包测试一下", 1, false, false, ""));
        assert!(!step_needs_think("打开微信", 2, true, false, ""));
        assert!(step_needs_think("打开微信", 2, false, false, "换成支付宝"));
        assert!(step_needs_think("打开微信", 3, true, true, ""));
        assert!(step_needs_think(
            "请先打开美团搜索鲜花，再进入店铺对比三家价格，并且筛选距离最近配送最快的花束给我看下具体商品和满减规则然后停在结算页之前",
            1,
            false,
            false,
            ""
        ));
        assert!(is_repeated_stuck(r#"["点击 (1,2) 【未变化×3，请换位置/滑动/返回】"]"#));
        assert!(!is_repeated_stuck(r#"["点击 (1,2) 【未变化】"]"#));

        let prompts = crate::prompts::Prompts::of(crate::config::Api::OpenAi);
        assert!(!prompts.live(false).trim().is_empty());
        assert!(!prompts.live(true).trim().is_empty());
    }

    #[test]
    fn should_ask_off_lane_and_phrases_and_ws_delta_match_upstream() {
        assert!(should_ask_off_lane(true, true));
        assert!(!should_ask_off_lane(true, false));
        assert!(!should_ask_off_lane(false, true));

        let stop: Value = serde_json::from_str(&check_phrases_json("停下来！", 0)).unwrap();
        assert_eq!(stop["is_stop"], true);
        let confirm: Value = serde_json::from_str(&check_phrases_json("确认", 0)).unwrap();
        assert_eq!(confirm["is_confirm"], true);
        let turn: Value = serde_json::from_str(&check_phrases_json("打开微信，哦不对打开浏览器", "不对打开浏览器".len())).unwrap();
        assert_eq!(turn["turned_around"], true);

        let full_hist = json!(["第1步打开首页", "第2步点搜索", "第3步输入关键词", "第4步点回车"]).to_string();
        let delta = compact_ws_delta_text("买苹果", 2, 12, (470, 1024), (1220, 2656), false, &full_hist, "", "改成搜苹果", false);
        assert!(delta.contains("第4步点回车"));
        assert!(!delta.contains("第1步打开首页"));
        assert!(delta.contains("改成搜苹果"));
        assert!(delta.contains("第 2/12 步"));
        assert!(delta.contains("470x1024"));
        assert!(!delta.contains("用户指令：买苹果"));

        let delta_esc = compact_ws_delta_text("买苹果", 2, 12, (470, 1024), (1220, 2656), true, &full_hist, "", "", false);
        assert!(delta_esc.contains("用户指令：买苹果"));

        let delta_new = compact_ws_delta_text("打开设置搜蓝牙", 1, 12, (470, 1024), (1220, 2656), false, "[]", "", "", false);
        assert!(delta_new.contains("【新任务】用户指令：打开设置搜蓝牙"));

        let obj_hist = json!([{"action": "tap", "reason": "点搜索"}]).to_string();
        let delta_obj = compact_ws_delta_text("买苹果", 1, 12, (470, 1024), (1220, 2656), false, &obj_hist, "", "", false);
        assert!(delta_obj.contains("用户指令：买苹果"));
        assert!(delta_obj.contains("点搜索"));

        let mut st = SessionState::default();
        assert!(!st.insists((100, 200)));
        st.not_there.push((100, 200));
        assert!(st.insists((108, 195)), "within SAME_PLACE=12 allows insist");
        assert!(!st.insists((300, 300)));
        st.not_there.push((500, 500));
        assert!(st.insists((300, 300)), "after NOT_THERE_MOST=2 allows insist");
    }

    #[test]
    fn static_system_prompt_and_extract_complete_act_steps() {
        let p1 = system_prompt();
        let p2 = system_prompt();
        assert_eq!(p1, p2);
        assert!(!p1.contains("第 1/"));
        assert!(!p1.contains("{step}"));
        assert!(!p1.contains("{sw}"));

        // Incremental JSON streaming extraction for `act`
        assert!(extract_complete_act_steps(r#"{"steps":[{"action":"tap","x":10"#).is_empty());
        let one = extract_complete_act_steps(
            r#"{"reason":"搜索","steps":[{"action":"tap","x":120,"y":80},{"action":"input_text","text":"a\"b"#,
        );
        assert_eq!(one.len(), 1);
        assert_eq!(one[0]["action"], "tap");
        assert_eq!(one[0]["x"], 120);

        let two = extract_complete_act_steps(
            r#"{"note":"\"steps\":[{\"action\":\"wait\"}]","steps":[{"action":"tap","x":1,"y":2},{"action":"input_text","text":"hello \"中文\" {x}","meta":{"k":1}},{"action":"press_key","key":"enter""#,
        );
        assert_eq!(two.len(), 2);
        assert_eq!(two[0]["action"], "tap");
        assert_eq!(two[1]["action"], "input_text");
        assert_eq!(two[1]["text"], "hello \"中文\" {x}");

        let three = extract_complete_act_steps(
            r#"{"steps":[{"action":"tap","x":1,"y":2},{"action":"input_text","text":"谷歌"},{"action":"press_key","key":"enter"}],"finish":true}"#,
        );
        assert_eq!(three.len(), 3);
        assert_eq!(three[2]["key"], "enter");

        // Session cross-task preservation
        let mut s = SessionState::default();
        s.last_response_id = Some("resp_1".into());
        s.last_call_id = Some("call_1".into());
        s.last_activity_at = Some(Instant::now());
        s.pending_closer = Some([1, 2, 3, 4]);
        s.not_there.push((50, 50));
        s.reset_task_keep_conversation();
        assert_eq!(s.last_response_id.as_deref(), Some("resp_1"));
        assert_eq!(s.last_call_id.as_deref(), Some("call_1"));
        assert!(s.pending_closer.is_none());
        assert!(s.not_there.is_empty());

        // StreamChannel must drain buffered final event even after close()
        let ch = StreamChannel::new();
        let test_gen = 999_999u64;
        if let Ok(mut g) = stream_slot().lock() {
            *g = Some((test_gen, ch.clone()));
        }
        ch.push_event(r#"{"type":"step","index":0}"#.into(), true);
        ch.push_event(r#"{"type":"final","response":{"ok":true}}"#.into(), false);
        ch.close();
        assert_eq!(poll_step_event(test_gen, 50), r#"{"type":"step","index":0}"#);
        assert_eq!(
            poll_step_event(test_gen, 50),
            r#"{"type":"final","response":{"ok":true}}"#
        );
        assert_eq!(poll_step_event(test_gen, 50), r#"{"type":"closed"}"#);
        assert!(stream_slot().lock().unwrap().is_none());
    }

    #[test]
    fn preencode_cache_reuses_same_frame_and_invalidates_new_frame() {
        let mk_frame = |fill: u8| {
            Arc::new(Frame {
                w: 160,
                h: 320,
                bgra: vec![fill; 160 * 320 * 4],
                x: 0,
                y: 0,
                display: 0,
                at: Instant::now(),
            })
        };
        let f1 = mk_frame(40);
        let (j1a, s1a, n1a) = encode_frame_with_quality(&f1, (1080, 2160), MAX_UPLOAD_HEIGHT, JPEG_QUALITY).unwrap();
        let (j1b, s1b, n1b) = encode_frame_with_quality(&f1, (1080, 2160), MAX_UPLOAD_HEIGHT, JPEG_QUALITY).unwrap();
        assert_eq!(j1a, j1b);
        assert_eq!(s1a, s1b);
        assert_eq!(n1a, n1b);
        {
            let g = pre_encoded_slot().lock().unwrap();
            assert!(g.as_ref().is_some_and(|c| Arc::ptr_eq(&c.frame_ref, &f1)));
        }

        // New Frame invalidates the cached Arc pointer and stores the new frame.
        let f2 = mk_frame(200);
        let (j2, _, _) = encode_frame_with_quality(&f2, (1080, 2160), MAX_UPLOAD_HEIGHT, JPEG_QUALITY).unwrap();
        assert_ne!(j1a, j2);
        {
            let g = pre_encoded_slot().lock().unwrap();
            assert!(g.as_ref().is_some_and(|c| Arc::ptr_eq(&c.frame_ref, &f2)));
        }
    }
}
