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
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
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
const MAX_UPLOAD_HEIGHT: u32 = 960;
const JPEG_QUALITY: u8 = 72;
/// Aligned with upstream SayHand default `[screen].jpeg_quality` (85) for hybrid GPT escalation.
pub const UPSTREAM_HD_JPEG_QUALITY: u8 = crate::minicpm_duplex::UPSTREAM_DEFAULT_JPEG_QUALITY;
/// Upstream `CLEARING_SHARE`: warn the model before context compaction resets the session.
const CLEARING_SHARE: f64 = 0.85;
const KEEP_TOKENS_OPENAI: u64 = 32_000;
const KEEP_TOKENS_DEEPSEEK: u64 = 48_000;
const WS_CONNECT_WAIT: Duration = Duration::from_millis(1200);
const MAX_UI_TREE_CHARS: usize = 1800;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum AndroidDecision {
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
    pub model: String,
    pub api: String,
    /// Actual transport used: "ws_multilane" | "ws_one_lane" | "http_responses" | "http_chat"
    pub transport: String,
    pub ms: u64,
    pub sent_w: u32,
    pub sent_h: u32,
    pub native_w: u32,
    pub native_h: u32,
    pub image_kb: usize,
    pub hedged_twice: bool,
    pub needs_confirm: bool,
    pub refined_miss: bool,
    pub budget_blocked: bool,
    pub closer_attached: bool,
    pub pressed_ring_attached: bool,
    /// Whether the request continued an existing WS `previous_response_id` session without re-sending history.
    pub ws_reused: bool,
    /// Whether a complex `think` request bypassed single-lane WS (`38e161b`).
    pub off_lane_think: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub precise_moved: Option<[i32; 2]>,
    pub tokens_used: u64,
    pub error: String,
}

impl StepResponse {
    fn err(msg: String, cancelled: bool) -> Self {
        Self {
            ok: false,
            cancelled,
            decision: None,
            model: String::new(),
            api: String::new(),
            transport: String::new(),
            ms: 0,
            sent_w: 0,
            sent_h: 0,
            native_w: 0,
            native_h: 0,
            image_kb: 0,
            hedged_twice: false,
            needs_confirm: false,
            refined_miss: false,
            budget_blocked: false,
            closer_attached: false,
            pressed_ring_attached: false,
            ws_reused: false,
            off_lane_think: false,
            precise_moved: None,
            tokens_used: 0,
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
    line: Option<Line>,
    ws_single_lane: bool,
    last_conn: Option<u64>,
    last_response_id: Option<String>,
    last_lane: Option<String>,
    tokens_used: u64,
    cleared_warned: bool,
    /// Enlarged crop requested by the model via `look_closer` (in `sent` coordinates).
    pending_closer: Option<[i32; 4]>,
    /// Last tap coordinate in native screen coordinates for `pressed` red-ring zoom.
    last_tap_native: Option<(i32, i32)>,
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
            line: None,
            ws_single_lane: false,
            last_conn: None,
            last_response_id: None,
            last_lane: None,
            tokens_used: 0,
            cleared_warned: false,
            pending_closer: None,
            last_tap_native: None,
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
        self.last_lane = None;
        self.tokens_used = 0;
        self.cleared_warned = false;
    }

    fn reset_task(&mut self) {
        self.reset_conversation();
        self.pending_closer = None;
        self.last_tap_native = None;
        self.pre_action_frame = None;
        self.not_there.clear();
    }
}

static STEP_GEN: AtomicU64 = AtomicU64::new(0);
static ACTIVE_CANCEL: OnceLock<Mutex<Option<(u64, oneshot::Sender<()>)>>> = OnceLock::new();
static SHARED_HTTP: OnceLock<reqwest::Client> = OnceLock::new();
static SHARED_LEDGER: OnceLock<Mutex<(String, Ledger)>> = OnceLock::new();
static SESSION: OnceLock<Mutex<SessionState>> = OnceLock::new();

fn cancel_slot() -> &'static Mutex<Option<(u64, oneshot::Sender<()>)>> {
    ACTIVE_CANCEL.get_or_init(|| Mutex::new(None))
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

/// Lightweight check for whether a task/step benefits from deeper thinking effort.
fn step_needs_think(task: &str, step: u32, prev_unmoved: bool, meanwhile_note: &str) -> bool {
    if step == 1 && task.chars().count() >= 28 {
        return true;
    }
    if prev_unmoved {
        return true;
    }
    let m = meanwhile_note.to_lowercase();
    m.contains("不对") || m.contains("换个") || m.contains("重试") || m.contains("instead")
}

/// Compact delta text when continuing an existing WS `previous_response_id` session,
/// avoiding re-sending full prior history every turn.
fn compact_ws_delta_text(
    history_json: &str,
    ui_tree_text: &str,
    meanwhile_note: &str,
    clearing_notice: bool,
) -> String {
    let last_step = serde_json::from_str::<Vec<String>>(history_json)
        .ok()
        .and_then(|v| v.last().cloned())
        .unwrap_or_default();
    let mut parts = Vec::new();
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
}

/// Resets per-task conversation state (called when a new task begins or finishes).
pub fn reset_agent_session() {
    if let Ok(mut s) = session_slot().lock() {
        s.reset_task();
    }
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
    diff_frames(&s.diff_store, before, &after, tap_x.zip(tap_y), radius_px)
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

fn open_ledger_and_log(cfg: &settings::AndroidSettings, on_plan: bool) -> Result<(Ledger, Log)> {
    let dir = logs_dir();
    std::fs::create_dir_all(&dir)?;
    let budget = budget_from_settings(cfg);
    let sig = format!(
        "{:.6}|{:.6}|{}|{}",
        budget.daily_usd, budget.total_usd, budget.since, on_plan as u8
    );
    let ledger = {
        let cell = SHARED_LEDGER.get_or_init(|| {
            let l = Ledger::open(&dir.join("costs.jsonl"), budget.clone(), Price::default())
                .unwrap_or_else(|_| {
                    Ledger::open(&std::env::temp_dir().join("sayhand-fallback-costs.jsonl"), Budget::default(), Price::default())
                        .expect("temp ledger")
                })
                .on_plan(on_plan);
            Mutex::new((sig.clone(), l))
        });
        let mut g = cell.lock().unwrap();
        if g.0 != sig {
            g.1 = Ledger::open(&dir.join("costs.jsonl"), budget, Price::default())?.on_plan(on_plan);
            g.0 = sig;
        }
        g.1.clone()
    };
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
pub fn is_sensitive_action(reason: &str, target_text: &str) -> bool {
    let combined = format!("{} {}", reason.trim(), target_text.trim()).to_ascii_lowercase();
    if combined.is_empty() {
        return false;
    }
    let safe_negations = [
        "取消", "返回", "关闭", "不删", "不要删", "放弃", "cancel", "back", "dismiss", "decline",
    ];
    if safe_negations.iter().any(|neg| combined.contains(neg)) {
        return false;
    }
    let risky = [
        "确认支付", "立即支付", "确认付款", "立即付款", "确认转账", "立即转账",
        "立即扣款", "付款", "免密支付", "提交订单并支付", "发红包", "确认发送红包",
        "永久删除", "彻底删除", "删除全部", "清空数据", "恢复出厂", "注销账号",
        "卸载", "清除全部", "confirm payment", "pay now", "transfer now",
        "delete account", "factory reset", "uninstall", "wipe data",
    ];
    risky.iter().any(|k| combined.contains(k))
}

fn system_prompt(sent: (u32, u32), native: (u32, u32), step: u32, max_steps: u32) -> String {
    format!(
        "你是 SayHand 安卓手机操作助手，正在替用户完成一项手机操作任务。\n\
当前步骤：第 {step}/{max_steps} 步。\n\
你看到的截图分辨率是 {sw}x{sh}（左上角为 (0,0)，右下角为 ({sw_m},{sh_m})），对应手机真实屏幕 {nw}x{nh}。\n\
所有坐标 (x, y, x1, y1, x2, y2, x0, y0) 请严格按截图分辨率 {sw}x{sh} 填写，程序会自动换算到真实屏幕像素。\n\
如果同时提供了无障碍节点摘要，可用来辅助确认按钮文字与位置；但以截图画面为准。\n\
\n\
规则：\n\
1. 每步只调用一个最合适的动作工具，直接推进任务。\n\
2. 忽略画面边缘的 SayHand 小悬浮球/停止条/透明字幕条。\n\
3. 若文字或小图标太小看不清，优先调用 look_closer(x0, y0, x1, y1) 放大查看，不要盲点。\n\
4. 当用户要求「圈出」「标出」「指给我看」「教我点哪里」「高亮」时，调用 circle 或 annotate 在目标区域画圈/框选/箭头/文字标注。\n\
5. 如果历史动作标记【未变化】或提供了红圈放大图，说明刚才点击可能偏离或无响应，请换位置、滑动或 press_key(back/home)。\n\
6. 连续多次同区域点击无变化时，必须换策略（滑动查找、返回上一页或 fail 说明原因）。\n\
7. 当目标已经达成且能从当前截图中确认时，调用 done 并简短说明结果。\n\
8. 涉及支付、转账、永久删除、注销、卸载、发送不可撤回消息时，必须停止并调用 fail 说明需要用户手动确认。\n\
9. reason/summary/text/target 均用简短中文。",
        sw = sent.0,
        sh = sent.1,
        sw_m = sent.0.saturating_sub(1),
        sh_m = sent.1.saturating_sub(1),
        nw = native.0,
        nh = native.1,
    )
}

fn responses_tools() -> Value {
    json!([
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
                    "reason": {"type": "string", "description": "简短说明要点的目标"}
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
                    "reason": {"type": "string"}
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
                    "reason": {"type": "string"}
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
                    "reason": {"type": "string"}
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
    let mut out = format!("用户指令：{task}\n{hist}");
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

struct ParsedOutcome {
    decision: AndroidDecision,
    usage: Value,
    response_id: Option<String>,
}

fn extract_from_responses_value(
    root: &Value,
    fallback_call: Option<(String, String)>,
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
                return Ok(ParsedOutcome {
                    decision: parse_decision(name, &args, sent, native)?,
                    usage,
                    response_id,
                });
            }
        }
        for item in outputs {
            if let Some(parts) = item["content"].as_array() {
                for p in parts {
                    if let Some(t) = p["text"].as_str()
                        && let Some(dec) = try_parse_json_text_decision(t, sent, native)
                    {
                        return Ok(ParsedOutcome {
                            decision: dec,
                            usage,
                            response_id,
                        });
                    }
                }
            }
        }
    }
    if let Some((name, args)) = fallback_call {
        let val = serde_json::from_str(&args).unwrap_or_else(|_| json!({}));
        return Ok(ParsedOutcome {
            decision: parse_decision(&name, &val, sent, native)?,
            usage,
            response_id,
        });
    }
    bail!(
        "模型响应中没有可执行的动作调用：{}",
        root.to_string().chars().take(240).collect::<String>()
    )
}

/// Parses a Responses API JSON body (or SSE event stream text) into `(decision, usage)`.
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
    let mut fallback_call: Option<(String, String)> = None;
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
                    fallback_call = Some((name.into(), args.into()));
                }
            }
            "response.function_call_arguments.done" => {
                if let (Some(name), Some(args)) = (ev["name"].as_str(), ev["arguments"].as_str()) {
                    fallback_call = Some((name.into(), args.into()));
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
    if let Some((name, args)) = fallback_call {
        let val = serde_json::from_str(&args).unwrap_or_else(|_| json!({}));
        return Ok(ParsedOutcome {
            decision: parse_decision(&name, &val, sent, native)?,
            usage: json!({}),
            response_id: None,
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
) -> Result<(AndroidDecision, Value)> {
    let root: Value = serde_json::from_str(text).context("Chat Completions 响应 JSON 解析失败")?;
    let usage = root["usage"].clone();
    let msg = &root["choices"][0]["message"];
    if let Some(calls) = msg["tool_calls"].as_array()
        && let Some(first) = calls.first()
        && let Some(name) = first["function"]["name"].as_str()
    {
        let args = parse_args_value(&first["function"]["arguments"]);
        return Ok((parse_decision(name, &args, sent, native)?, usage));
    }
    if let Some(content) = msg["content"].as_str()
        && let Some(dec) = try_parse_json_text_decision(content, sent, native)
    {
        return Ok((dec, usage));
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
) -> Option<AndroidDecision> {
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
    parse_decision(name, &val, sent, native).ok()
}

fn resolve_auth_and_url(cfg: &settings::AndroidSettings) -> Result<(Auth, String, String)> {
    if cfg.auth_mode == "chatgpt" {
        let plan = chatgpt::Plan::open()?;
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

fn encode_frame(frame: &Frame, native_override: (u32, u32)) -> Result<(Vec<u8>, (u32, u32), (u32, u32))> {
    encode_frame_with_quality(frame, native_override, MAX_UPLOAD_HEIGHT, JPEG_QUALITY)
}

fn encode_frame_with_quality(
    frame: &Frame,
    native_override: (u32, u32),
    max_height: u32,
    quality: u8,
) -> Result<(Vec<u8>, (u32, u32), (u32, u32))> {
    let sent = frame.size_in(max_height);
    let jpeg = frame.jpeg_in(quality, sent)?;
    let native = if native_override.0 > 0 && native_override.1 > 0 {
        native_override
    } else {
        (frame.w, frame.h)
    };
    Ok((jpeg, sent, native))
}

struct ExtraImage {
    data_url: String,
    text: String,
    kb: usize,
    once: bool,
}

fn build_extra_views_with_quality(
    frame: &Frame,
    sent: (u32, u32),
    scale: f64,
    pending_closer: Option<[i32; 4]>,
    prev_unmoved_tap: Option<(i32, i32)>,
    crop_near_hint: Option<(i32, i32)>,
    quality: u8,
) -> (Vec<ExtraImage>, bool, bool) {
    let whole = Whole {
        screen: (frame.w, frame.h),
        sent,
        scale: scale.clamp(1.0, 3.5),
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
        let sx = nx.clamp(0, frame.w.saturating_sub(1) as i32);
        let sy = ny.clamp(0, frame.h.saturating_sub(1) as i32);
        let view = whole.pressed((sx, sy));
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
        let sx = (nx.clamp(0, frame.w.saturating_sub(1) as i32) as f64 / frame.w.max(1) as f64 * sent.0.max(1) as f64).round() as i32;
        let sy = (ny.clamp(0, frame.h.saturating_sub(1) as i32) as f64 / frame.h.max(1) as f64 * sent.1.max(1) as f64).round() as i32;
        let view = whole.near((sx, sy));
        if let Ok(jpeg) = view.jpeg(frame, quality) {
            let kb = jpeg.len() / 1024;
            let data_url = format!(
                "data:image/jpeg;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&jpeg)
            );
            extras.push(ExtraImage {
                data_url,
                text: format!(
                    "疑似小目标/密集区域的局部高清放大图（原屏 ({nx}, {ny}) 附近，尺寸 {}x{}），请据此精修精确点击坐标。",
                    view.size.0, view.size.1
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
    conn: Option<u64>,
    lane: Option<String>,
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
    let line = {
        let mut s = session_slot().lock().ok()?;
        if s.config_sig != sig || s.line.is_none() {
            s.reset_conversation();
            s.config_sig = sig.to_string();
            let l = Line::new(&at(base_url, "responses"), auth.clone(), log.clone())
                .on_one_lane(on_plan);
            s.ws_single_lane = on_plan;
            s.line = Some(l);
        }
        s.line.clone()?
    };
    line.open();
    if let Some(n) = line.number() {
        return Some((line, n, on_plan));
    }
    let deadline = Instant::now() + WS_CONNECT_WAIT;
    while Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(60)).await;
        if let Some(n) = line.number() {
            return Some((line, n, on_plan));
        }
    }
    None
}

async fn call_via_ws(
    line: &Line,
    conn: u64,
    single_lane: bool,
    prev_resp_id: Option<&str>,
    prev_lane: Option<&str>,
    auth: &Auth,
    model: &str,
    sys: &str,
    user_txt: &str,
    main_data_url: &str,
    extras: &[ExtraImage],
    sent: (u32, u32),
    native: (u32, u32),
) -> Result<ModelCallResult> {
    let mut body = json!({
        "model": model,
        "store": false,
        "reasoning": {"effort": "none"},
        "tool_choice": "required",
        "instructions": sys,
        "tools": responses_tools(),
        "input": [{
            "role": "user",
            "content": build_user_content(user_txt, main_data_url, extras, true)
        }]
    });
    if let Some(prev) = prev_resp_id {
        body["previous_response_id"] = json!(prev);
    }
    if let Some(p) = auth.plan() {
        p.fit(&mut body)?;
    }
    let mut ans = line.ask(conn, body, prev_lane)?;
    let mut completed: Option<Value> = None;
    let mut fallback_call: Option<(String, String)> = None;
    while let Some(ev) = ans.events.recv().await {
        match ev["type"].as_str().unwrap_or("") {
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
                    fallback_call = Some((name.into(), args.into()));
                }
            }
            "response.function_call_arguments.done" => {
                if let (Some(name), Some(args)) = (ev["name"].as_str(), ev["arguments"].as_str()) {
                    fallback_call = Some((name.into(), args.into()));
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
        conn: Some(conn),
        lane: Some(ans.lane),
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
) -> Result<ModelCallResult> {
    let auth_header = auth.header().await?;
    let mut resp_body = json!({
        "model": model,
        "stream": true,
        "store": false,
        "reasoning": {"effort": "none"},
        "tool_choice": "required",
        "instructions": sys,
        "tools": responses_tools(),
        "input": [{
            "role": "user",
            "content": build_user_content(user_txt, main_data_url, extras, false)
        }]
    });
    if let Some(p) = auth.plan() {
        p.fit(&mut resp_body)?;
    }

    let responses_url = at(base_url, "responses");
    let r = http
        .post(&responses_url)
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
                    transport: "http_responses".into(),
                    conn: None,
                    lane: None,
                });
            }
            let body_text = resp.text().await.unwrap_or_default();
            if auth.plan().is_some() || !matches!(st.as_u16(), 400 | 404 | 405 | 410 | 422 | 501) {
                bail!("{}", classify_http_error(st, &body_text, "Responses"));
            }
        }
        Err(e) => bail!("{}", classify_transport_error(&e)),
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
    let r = http
        .post(&chat_url)
        .header(AUTHORIZATION, auth_header)
        .header(CONTENT_TYPE, "application/json")
        .body(chat_body.to_string())
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("{}", classify_transport_error(&e)))?;
    let st = r.status();
    let body_text = r.text().await.unwrap_or_default();
    if !st.is_success() {
        bail!("{}", classify_http_error(st, &body_text, "Chat Completions"));
    }
    let (dec, usage) = extract_from_chat_text(&body_text, sent, native)?;
    Ok(ModelCallResult {
        outcome: ParsedOutcome {
            decision: dec,
            usage,
            response_id: None,
        },
        api: "chat_completions".into(),
        transport: "http_chat".into(),
        conn: None,
        lane: None,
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
        scale: scale.clamp(1.0, 3.5),
    };
    let tap_sent = (
        ((tap_native.0 as f64 * sent.0 as f64) / frame.w.max(1) as f64).round() as i32,
        ((tap_native.1 as f64 * sent.1 as f64) / frame.h.max(1) as f64).round() as i32,
    );
    let near: View = whole.near(tap_sent);
    let jpeg = match near.jpeg(frame, quality) {
        Ok(j) => j,
        Err(_) => return SecondLookOutcome::Unclear,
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
        Err(_) => return SecondLookOutcome::Unclear,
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
            return SecondLookOutcome::Unclear;
        }
    }
    let req = http
        .post(at(base_url, "responses"))
        .header(AUTHORIZATION, auth_header)
        .header(CONTENT_TYPE, "application/json")
        .body(body.to_string())
        .send();
    let Ok(Ok(resp)) = tokio::time::timeout(SECOND_LOOK_TIMEOUT, req).await else {
        return SecondLookOutcome::Unclear;
    };
    if !resp.status().is_success() {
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
    if auth.plan().is_none() {
        let usd = token_cost(model, &Price::default(), "", &usage);
        hold.settle(usd, json!({"model": model, "second_look": true, "usage": usage}));
    } else {
        hold.settle(0.0, json!({"model": model, "second_look": true, "plan": true}));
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
                (frame.w, frame.h),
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
    )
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

    let step_gen = STEP_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let (cancel_tx, cancel_rx) = oneshot::channel();
    if let Ok(mut g) = cancel_slot().lock() {
        if let Some((_, prev)) = g.replace((step_gen, cancel_tx)) {
            let _ = prev.send(());
        }
    }

    let t0 = Instant::now();
    let upload_height = if hd_escalation {
        crate::frame::FULL
    } else {
        MAX_UPLOAD_HEIGHT
    };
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

    // Pull pending `look_closer` crop and previous unmoved tap for red-ring zoom.
    let sig = config_signature(&base_url, &model, &cfg.auth_mode);
    let keep_limit = keep_tokens_limit(&base_url, &model);
    let (pending_closer, prev_tap, prev_resp_id, prev_lane, clearing_notice) = {
        let mut s = session_slot().lock().unwrap();
        if s.config_sig != sig || s.tokens_used > keep_limit {
            s.reset_conversation();
            s.config_sig = sig.clone();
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
            s.last_lane.clone(),
            warn_now,
        )
    };

    let (extras, closer_attached, pressed_ring_attached) =
        build_extra_views_with_quality(
            &frame,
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

    let sys = system_prompt(sent, native, step, max_steps);
    let user_txt = user_message_text(task_trimmed, history_json, ui_tree_text, meanwhile_note, clearing_notice);
    let think_step = step_needs_think(task_trimmed, step, prev_unmoved, meanwhile_note);

    let want_twice = cfg.twice && !on_plan;
    let mut hedged_twice = false;
    let mut ws_reused = false;
    let mut off_lane_think = false;
    let mut precise_moved: Option<[i32; 2]> = None;
    let mut refined_miss = false;

    let res = rt.block_on(async {
        let work = async {
            // 1. Try upstream `conversation::Line` WebSocket reuse first when endpoint supports it.
            // Upstream `38e161b`: when on single-lane ChatGPT subscription AND this step wants deeper
            // thinking, ask separately over HTTP so the WS conversation lane stays clean.
            let ws_opt = ensure_ws_line(&base_url, &auth, &sig, &log).await;
            let call_res = if let Some((line, conn, single_lane)) = ws_opt {
                if should_ask_off_lane(single_lane, think_step) {
                    off_lane_think = true;
                    log.ev("android_think_off_lane", json!({"step": step, "single_lane": true}));
                    call_model_http(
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
                    )
                    .await?
                } else {
                    let prev_id = prev_resp_id
                        .as_deref()
                        .filter(|_| {
                            session_slot()
                                .lock()
                                .ok()
                                .and_then(|s| s.last_conn)
                                == Some(conn)
                        });
                    let ws_text = if prev_id.is_some() {
                        ws_reused = true;
                        compact_ws_delta_text(history_json, ui_tree_text, meanwhile_note, clearing_notice)
                    } else {
                        user_txt.clone()
                    };
                    let ws_try = call_via_ws(
                        &line,
                        conn,
                        single_lane,
                        prev_id,
                        prev_lane.as_deref(),
                        &auth,
                        &model,
                        &sys,
                        &ws_text,
                        &main_data_url,
                        &extras,
                        sent,
                        native,
                    )
                    .await;
                    match ws_try {
                        Ok(v) => v,
                        Err(e) => {
                            ws_reused = false;
                            log.ev(
                                "android_ws_fallback",
                                json!({"error": auth.redact(&format!("{e:#}"))}),
                            );
                            if let Ok(mut s) = session_slot().lock() {
                                s.reset_conversation();
                            }
                            call_model_http(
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
                            )
                            .await?
                        }
                    }
                }
            } else if want_twice {
                if let Some(hold2) = hold.another(&model, "", image_count) {
                    hedged_twice = true;
                    let f1 = call_model_http(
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
                    );
                    let f2 = call_model_http(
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
                    );
                    let r = race_twice(f1, f2).await;
                    // Dropping hold2 settles conservative estimate if cancelled/lost.
                    if r.is_err() {
                        drop(hold2);
                    }
                    r?
                } else {
                    call_model_http(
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
                    )
                    .await?
                }
            } else {
                call_model_http(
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
                )
                .await?
            };

            let mut final_dec = call_res.outcome.decision;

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
                let insists = session_slot().lock().ok().is_some_and(|s| s.insists((x, y)));
                if !insists
                    && let Some(sl_hold) = hold.another(&model, "", 1)
                {
                    match refine_tap_before_press(
                        &http,
                        &auth,
                        &base_url,
                        &model,
                        &frame,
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
                            if let Ok(mut s) = session_slot().lock() {
                                s.not_there.push((x, y));
                            }
                            final_dec = AndroidDecision::Wait {
                                ms: 300,
                                reason: format!("not carried out: enlarged, that place does not show \"{label}\". Find it on the new screenshot; if certain it is this place, press it again"),
                            };
                        }
                        SecondLookOutcome::At(nx, ny) => {
                            if let Ok(mut s) = session_slot().lock() {
                                s.not_there.clear();
                            }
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
                    if let Ok(mut s) = session_slot().lock() {
                        s.not_there.clear();
                    }
                }
            }

            Ok::<_, anyhow::Error>((
                final_dec,
                call_res.api,
                call_res.transport,
                call_res.outcome.usage,
                call_res.outcome.response_id,
                call_res.conn,
                call_res.lane,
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
        Ok(None) => {
            drop(hold);
            StepResponse::err("已停止执行".into(), true)
        }
        Ok(Some((mut decision, api, transport, usage, response_id, conn, lane))) => {
            // Settle ledger cost.
            let step_tokens = usage["input_tokens"].as_u64()
                .or_else(|| usage["prompt_tokens"].as_u64())
                .unwrap_or(0)
                + usage["output_tokens"].as_u64()
                    .or_else(|| usage["completion_tokens"].as_u64())
                    .unwrap_or(0);
            let usd = if on_plan {
                0.0
            } else {
                token_cost(&model, &Price::default(), "", &usage)
            };
            hold.settle(
                usd,
                json!({"model": model, "step": step, "api": api, "transport": transport, "twice": hedged_twice, "usage": usage}),
            );

            // Persist WS / context token state & store pending `look_closer` crop.
            // Upstream `38e161b`: an off-lane `think` call never replaces the WS `last_response_id`.
            let total_tokens = {
                let mut s = session_slot().lock().unwrap();
                if !off_lane_think {
                    s.last_conn = conn;
                    s.last_response_id = response_id;
                    s.last_lane = lane;
                }
                s.tokens_used = s.tokens_used.saturating_add(step_tokens);
                if let AndroidDecision::LookCloser { x0, y0, x1, y1, .. } = decision {
                    s.pending_closer = Some([x0, y0, x1, y1]);
                }
                s.tokens_used
            };

            // Programmatic sensitive-action guard (Open-AutoGLM pattern).
            let mut needs_confirm = false;
            match &decision {
                AndroidDecision::Tap { target, reason, .. } => {
                    if is_sensitive_action(reason, target) {
                        needs_confirm = true;
                        decision = AndroidDecision::Fail {
                            reason: format!("高危操作需您手动确认：{reason}"),
                        };
                    }
                }
                AndroidDecision::LongPress { reason, .. } => {
                    if is_sensitive_action(reason, "") {
                        needs_confirm = true;
                        decision = AndroidDecision::Fail {
                            reason: format!("高危操作需您手动确认：{reason}"),
                        };
                    }
                }
                AndroidDecision::Fail { reason } => {
                    let r = reason.as_str();
                    if r.contains("确认") || r.contains("手动") || r.contains("支付") || r.contains("删除") {
                        needs_confirm = true;
                    }
                }
                _ => {}
            }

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
                    "twice": hedged_twice,
                    "precise_moved": precise_moved,
                    "refined_miss": refined_miss,
                    "needs_confirm": needs_confirm,
                    "closer_attached": closer_attached,
                    "pressed_ring_attached": pressed_ring_attached,
                    "tokens_used": total_tokens,
                    "ms": ms,
                    "kb": image_kb,
                    "sent": [sent.0, sent.1],
                    "native": [native.0, native.1],
                    "decision": decision,
                }),
            );

            StepResponse {
                ok: true,
                cancelled: false,
                decision: Some(decision),
                model,
                api,
                transport,
                ms,
                sent_w: sent.0,
                sent_h: sent.1,
                native_w: native.0,
                native_h: native.1,
                image_kb,
                hedged_twice,
                needs_confirm,
                refined_miss,
                budget_blocked: false,
                closer_attached,
                pressed_ring_attached,
                ws_reused,
                off_lane_think,
                precise_moved,
                tokens_used: total_tokens,
                error: String::new(),
            }
        }
        Err(e) => {
            drop(hold);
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
                    "kb": image_kb,
                    "error": msg,
                }),
            );
            StepResponse {
                ok: false,
                cancelled: false,
                decision: None,
                model,
                api: String::new(),
                transport: String::new(),
                ms,
                sent_w: sent.0,
                sent_h: sent.1,
                native_w: native.0,
                native_h: native.1,
                image_kb,
                hedged_twice,
                needs_confirm: false,
                refined_miss,
                budget_blocked: false,
                closer_attached,
                pressed_ring_attached,
                ws_reused,
                off_lane_think,
                precise_moved,
                tokens_used: 0,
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
        assert!(!is_sensitive_action("点击取消支付", ""));
        assert!(!is_sensitive_action("返回上一页", ""));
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
            &auth,
            "gpt-6.1-terra",
            "sys",
            "hi",
            "data:image/jpeg;base64,MAIN",
            &extras,
            (400, 800),
            (1200, 2400),
        )
        .await
        .unwrap();
        assert_eq!(res.transport, "ws_one_lane");
        assert_eq!(res.outcome.decision, AndroidDecision::Done { summary: "ws-ok".into() });
        let sent_msg = got.recv().await.unwrap();
        assert!(sent_msg.get("stream_id").is_none(), "single-lane must omit stream_id");
        let content = sent_msg["input"][0]["content"].as_array().unwrap();
        assert!(content.iter().all(|p| p.get(ONCE).is_none()), "ONCE marker must never leave client");
        let _ = std::fs::remove_dir_all(&dir);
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
        let delta = compact_ws_delta_text(&full_hist, "", "改成搜苹果", false);
        assert!(delta.contains("第4步点回车"));
        assert!(!delta.contains("第1步打开首页"));
        assert!(delta.contains("改成搜苹果"));

        let mut st = SessionState::default();
        assert!(!st.insists((100, 200)));
        st.not_there.push((100, 200));
        assert!(st.insists((108, 195)), "within SAME_PLACE=12 allows insist");
        assert!(!st.insists((300, 300)));
        st.not_there.push((500, 500));
        assert!(st.insists((300, 300)), "after NOT_THERE_MOST=2 allows insist");
    }
}
