//! Android screenshot -> main model -> AccessibilityService closed-loop planner.
//!
//! Each step takes the latest frame from `crate::capture::frame_store()`, resizes & JPEG-encodes
//! it, calls the configured main model (OpenAI Responses API with automatic Chat Completions
//! fallback), maps screenshot coordinates back to real screen pixels, and returns one structured
//! action JSON for Kotlin `SayHandAccessibilityService` to execute.

use crate::android::{displays, settings, voice};
use crate::auth::Auth;
use crate::chatgpt;
use crate::config::{Budget, OPENAI_URL, Price, at};
use crate::frame::{Frame, to_native};
use crate::key::Key;
use crate::ledger::{Ledger, token_cost};
use crate::log::Log;
use anyhow::{Context, Result, bail};
use base64::Engine;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

/// Hard wall-clock timeout for a single planning call so a stalled model can never freeze the loop.
pub const STEP_TIMEOUT: Duration = Duration::from_secs(35);
const MAX_UPLOAD_HEIGHT: u32 = 960;
const JPEG_QUALITY: u8 = 72;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum AndroidDecision {
    Tap {
        x: i32,
        y: i32,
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
    pub ms: u64,
    pub sent_w: u32,
    pub sent_h: u32,
    pub native_w: u32,
    pub native_h: u32,
    pub image_kb: usize,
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
            ms: 0,
            sent_w: 0,
            sent_h: 0,
            native_w: 0,
            native_h: 0,
            image_kb: 0,
            error: settings::redact_text(&msg),
        }
    }
}

static STEP_GEN: AtomicU64 = AtomicU64::new(0);
static ACTIVE_CANCEL: OnceLock<Mutex<Option<(u64, oneshot::Sender<()>)>>> = OnceLock::new();

fn cancel_slot() -> &'static Mutex<Option<(u64, oneshot::Sender<()>)>> {
    ACTIVE_CANCEL.get_or_init(|| Mutex::new(None))
}

/// Cancels any in-flight model planning step immediately.
pub fn cancel_current_step() {
    STEP_GEN.fetch_add(1, Ordering::SeqCst);
    if let Ok(mut g) = cancel_slot().lock()
        && let Some((_, tx)) = g.take()
    {
        let _ = tx.send(());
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

fn open_ledger_and_log() -> Result<(Ledger, Log)> {
    let dir = logs_dir();
    std::fs::create_dir_all(&dir)?;
    let ledger = Ledger::open(&dir.join("costs.jsonl"), Budget::default(), Price::default())?;
    let log = Log::open(&dir, false)?;
    Ok((ledger, log))
}

fn system_prompt(sent: (u32, u32), native: (u32, u32), step: u32, max_steps: u32) -> String {
    format!(
        "你是 SayHand 安卓手机操作助手，正在替用户完成一项手机操作任务。\n\
当前步骤：第 {step}/{max_steps} 步。\n\
你看到的截图分辨率是 {sw}x{sh}（左上角为 (0,0)，右下角为 ({sw_m},{sh_m})），对应手机真实屏幕 {nw}x{nh}。\n\
所有坐标 (x, y, x1, y1, x2, y2) 请严格按截图分辨率 {sw}x{sh} 填写，程序会自动换算到真实屏幕像素。\n\
\n\
规则：\n\
1. 每步只调用一个最合适的动作工具，直接推进任务。\n\
2. 忽略画面边缘的 SayHand 小悬浮球/停止条/透明字幕条。\n\
3. 当用户要求「圈出」「标出」「指给我看」「教我点哪里」「高亮」时，请调用 circle 或 annotate 工具在目标区域画圈/框选/箭头/文字标注（可先圈选，再在下一步调用 done 简短说明）。\n\
4. 如果历史动作显示某处点击未生效，请尝试换个位置、滑动或使用 press_key(back/home)。\n\
5. 当目标已经达成且能从当前截图中确认时，调用 done 并简短说明结果。\n\
6. 涉及支付、转账、删除数据、发送不可撤回消息时，请停止并调用 fail 说明需要用户手动确认。\n\
7. 如果实在无法完成或缺少权限/前置条件，调用 fail 说明原因。\n\
8. reason/summary/text 均用简短中文。",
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
                    "reason": {"type": "string", "description": "简短说明要点的目标"}
                },
                "required": ["x", "y", "reason"]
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
                    "id": {"type": "string", "description": "可选标记 ID，相同 ID 会覆盖更新"},
                    "x0": {"type": "number", "description": "目标区域左上角 X 坐标"},
                    "y0": {"type": "number", "description": "目标区域左上角 Y 坐标"},
                    "x1": {"type": "number", "description": "目标区域右下角 X 坐标"},
                    "y1": {"type": "number", "description": "目标区域右下角 Y 坐标"},
                    "text": {"type": "string", "description": "可选：显示在圈旁的简短说明文字"},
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

fn user_message_text(task: &str, history_json: &str) -> String {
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
    format!("用户指令：{task}\n{hist}\n请结合最新截图决定下一步动作。")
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

/// Parses a Responses API JSON body (or SSE event stream text) into `(decision, usage)`.
fn extract_from_responses_text(
    text: &str,
    sent: (u32, u32),
    native: (u32, u32),
) -> Result<(AndroidDecision, Value)> {
    let trimmed = text.trim();
    let root: Value = if trimmed.starts_with('{') {
        serde_json::from_str(trimmed).context("Responses 响应 JSON 解析失败")?
    } else {
        // Parse SSE event stream from Responses API (required by ChatGPT subscription & many gateways).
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
                    if let (Some(name), Some(args)) = (
                        ev["name"].as_str(),
                        ev["arguments"].as_str(),
                    ) {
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
            let has_output = resp["output"].as_array().is_some_and(|a| !a.is_empty());
            if !has_output {
                if let Some((name, args)) = fallback_call {
                    let val = serde_json::from_str(&args).unwrap_or_else(|_| json!({}));
                    return Ok((parse_decision(&name, &val, sent, native)?, resp["usage"].clone()));
                }
            }
            resp
        } else if let Some((name, args)) = fallback_call {
            let val = serde_json::from_str(&args).unwrap_or_else(|_| json!({}));
            return Ok((parse_decision(&name, &val, sent, native)?, json!({})));
        } else if saw_any_sse {
            bail!("Responses SSE 响应缺少完成事件");
        } else {
            bail!(
                "Responses 响应格式无法解析：{}",
                trimmed.chars().take(240).collect::<String>()
            );
        }
    };

    if let Some(err) = root.get("error").filter(|v| !v.is_null()) {
        let msg = err["message"].as_str().unwrap_or("模型返回错误");
        bail!("{msg}");
    }

    let usage = root["usage"].clone();
    if let Some(outputs) = root["output"].as_array() {
        for item in outputs {
            if item["type"] == "function_call"
                && let Some(name) = item["name"].as_str()
            {
                let args = parse_args_value(&item["arguments"]);
                return Ok((parse_decision(name, &args, sent, native)?, usage));
            }
        }
        // Fallback: if model returned plain JSON text inside message output.
        for item in outputs {
            if let Some(parts) = item["content"].as_array() {
                for p in parts {
                    if let Some(t) = p["text"].as_str()
                        && let Some(dec) = try_parse_json_text_decision(t, sent, native)
                    {
                        return Ok((dec, usage));
                    }
                }
            }
        }
    }
    bail!(
        "模型响应中没有可执行的动作调用：{}",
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
    let key = settings::effective_provider_key(&cfg)?;
    Ok((Auth::Key(key), url, model))
}

fn encode_frame(frame: &Frame, native_override: (u32, u32)) -> Result<(Vec<u8>, (u32, u32), (u32, u32))> {
    let sent = frame.size_in(MAX_UPLOAD_HEIGHT);
    let jpeg = frame.jpeg_in(JPEG_QUALITY, sent)?;
    let native = if native_override.0 > 0 && native_override.1 > 0 {
        native_override
    } else {
        (frame.w, frame.h)
    };
    Ok((jpeg, sent, native))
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

async fn call_model_step(
    http: &reqwest::Client,
    auth: &Auth,
    base_url: &str,
    model: &str,
    task: &str,
    step: u32,
    max_steps: u32,
    history_json: &str,
    jpeg: &[u8],
    sent: (u32, u32),
    native: (u32, u32),
) -> Result<(AndroidDecision, String, Value)> {
    let sys = system_prompt(sent, native, step, max_steps);
    let user_txt = user_message_text(task, history_json);
    let data_url = format!(
        "data:image/jpeg;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(jpeg)
    );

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
            "content": [
                {"type": "input_text", "text": user_txt},
                {"type": "input_image", "image_url": data_url, "detail": "original"}
            ]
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
                let (dec, usage) = extract_from_responses_text(&body_text, sent, native)?;
                return Ok((dec, "responses".into(), usage));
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
            {
                "role": "user",
                "content": [
                    {"type": "text", "text": user_txt},
                    {"type": "image_url", "image_url": {"url": data_url}}
                ]
            }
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
    Ok((dec, "chat_completions".into(), usage))
}

/// Blocking entrypoint called from a background Kotlin thread (via JNI).
/// Reads the latest frame from `crate::capture::frame_store()`.
pub fn plan_step_blocking(
    task: &str,
    step: u32,
    max_steps: u32,
    history_json: &str,
    screen_w: u32,
    screen_h: u32,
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

    let cfg = settings::current();
    let key_slot = settings::active_provider_slot(&cfg);
    let key_tail = settings::key_tail(cfg.key_slot(key_slot));
    let (auth, base_url, model) = match resolve_auth_and_url(&cfg) {
        Ok(v) => v,
        Err(e) => return StepResponse::err(format!("{e:#}"), false),
    };
    let rt = match voice::runtime() {
        Ok(r) => r,
        Err(e) => return StepResponse::err(format!("{e:#}"), false),
    };

    let step_gen = STEP_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    let (cancel_tx, cancel_rx) = oneshot::channel();
    if let Ok(mut g) = cancel_slot().lock() {
        if let Some((_, prev)) = g.replace((step_gen, cancel_tx)) {
            let _ = prev.send(());
        }
    }

    let t0 = Instant::now();
    let (jpeg, sent, native) = match encode_frame(&frame, native_override) {
        Ok(v) => v,
        Err(e) => return StepResponse::err(format!("截图编码失败: {e:#}"), false),
    };
    let image_kb = jpeg.len() / 1024;

    let res = rt.block_on(async {
        let http = crate::proxy::client()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(12))
            .timeout(STEP_TIMEOUT)
            .build()?;

        let work = call_model_step(
            &http,
            &auth,
            &base_url,
            &model,
            task_trimmed,
            step,
            max_steps,
            history_json,
            &jpeg,
            sent,
            native,
        );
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
        Ok(Some((decision, api, usage))) => {
            if let Ok((ledger, log)) = open_ledger_and_log() {
                if auth.plan().is_none() {
                    let usd = token_cost(&model, &Price::default(), "", &usage);
                    if usd > 0.0 {
                        ledger.charge(
                            "agent_step",
                            usd,
                            json!({"model": model, "step": step, "api": api}),
                        );
                    }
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
                        "ms": ms,
                        "kb": image_kb,
                        "sent": [sent.0, sent.1],
                        "native": [native.0, native.1],
                        "decision": decision,
                    }),
                );
            }
            StepResponse {
                ok: true,
                cancelled: false,
                decision: Some(decision),
                model,
                api,
                ms,
                sent_w: sent.0,
                sent_h: sent.1,
                native_w: native.0,
                native_h: native.1,
                image_kb,
                error: String::new(),
            }
        }
        Err(e) => {
            let msg = auth.redact(&format!("{e:#}"));
            if let Ok((_, log)) = open_ledger_and_log() {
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
            }
            StepResponse {
                ok: false,
                cancelled: false,
                decision: None,
                model,
                api: String::new(),
                ms,
                sent_w: sent.0,
                sent_h: sent.1,
                native_w: native.0,
                native_h: native.1,
                image_kb,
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
    fn parses_and_maps_coordinates_from_screenshot_to_native() {
        let dec = parse_decision(
            "tap",
            &json!({"x": 200, "y": 400, "reason": "点设置"}),
            (400, 800),
            (1220, 2656),
        )
        .unwrap();
        match dec {
            AndroidDecision::Tap { x, y, reason } => {
                assert!((x - 611).abs() <= 2, "x={x}");
                assert!((y - 1329).abs() <= 2, "y={y}");
                assert_eq!(reason, "点设置");
            }
            other => panic!("unexpected {other:?}"),
        }

        let sw = parse_decision(
            "swipe",
            &json!({"x1": 200, "y1": 600, "x2": 200, "y2": 200, "reason": "上滑"}),
            (400, 800),
            (1220, 2656),
        )
        .unwrap();
        assert!(matches!(sw, AndroidDecision::Swipe { .. }));

        let inp = parse_decision(
            "input_text",
            &json!({"text": "hello", "reason": "输入"}),
            (400, 800),
            (1220, 2656),
        )
        .unwrap();
        assert!(matches!(inp, AndroidDecision::InputText { .. }));

        let circ = parse_decision(
            "circle",
            &json!({"x0": 100, "y0": 200, "x1": 300, "y1": 300, "text": "设置", "color": "red", "stay": "short", "reason": "圈出设置"}),
            (400, 800),
            (1200, 2400),
        )
        .unwrap();
        match circ {
            AndroidDecision::Annotate { shape, x0, y0, x1, y1, text, color, stay, .. } => {
                assert_eq!(shape, "circle");
                assert!((x0 - 301).abs() <= 2 && (y0 - 601).abs() <= 2);
                assert!((x1 - 902).abs() <= 2 && (y1 - 901).abs() <= 2);
                assert_eq!(text, "设置");
                assert_eq!(color, "red");
                assert_eq!(stay, "short");
            }
            other => panic!("unexpected {other:?}"),
        }

        let clr = parse_decision("clear_annotations", &json!({"reason": "清屏"}), (400, 800), (1200, 2400)).unwrap();
        assert!(matches!(clr, AndroidDecision::ClearAnnotations { .. }));
    }

    #[test]
    fn parses_responses_and_sse_outputs() {
        let body = json!({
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
        assert_eq!(
            dec2,
            AndroidDecision::Done {
                summary: "好了".into()
            }
        );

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
                reason: "回桌面".into()
            }
        );
    }

    #[tokio::test]
    async fn responses_request_sets_stream_true_and_parses_sse() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}/v1");
        let saw_stream_true = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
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
        let (dec, api, usage) = call_model_step(
            &http,
            &auth,
            &base,
            "gpt-6.1-terra",
            "点一下",
            1,
            12,
            "[]",
            b"fakejpeg",
            (400, 800),
            (1220, 2656),
        )
        .await
        .unwrap();
        assert!(saw_stream_true.load(Ordering::SeqCst), "Responses request must set stream=true");
        assert_eq!(api, "responses");
        assert!(matches!(dec, AndroidDecision::Tap { .. }));
        assert_eq!(usage["input_tokens"], 12);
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
        let (dec, api, _) = call_model_step(
            &http,
            &auth,
            &base,
            "m-test",
            "向上翻页",
            1,
            12,
            "[]",
            b"fakejpeg",
            (400, 800),
            (1220, 2656),
        )
        .await
        .unwrap();
        assert_eq!(api, "chat_completions");
        assert!(matches!(dec, AndroidDecision::Swipe { .. }));
    }
}
