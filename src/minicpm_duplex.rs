//! ModelBest MiniCPM-o 5.5 full-duplex realtime WebSocket client and protocol layer.
//!
//! Protocol verified against official documentation (updated 2026-12-29):
//! `https://platform.modelbest.cn/console/docs/api/o5_5`
//!
//! Key protocol facts:
//! - Endpoint: `wss://api.modelbest.cn/v1/realtime?model=MiniCPM-o-5.5&mode=audio` (or `mode=omni`).
//!   Optional `ref_audio_lang=zh|en`. Note: task prompt mentioned `api.modelbest.ai`, while the
//!   official documentation specifies `api.modelbest.cn`; the endpoint remains configurable.
//! - Native auth: WebSocket handshake header `Authorization: Bearer <API_KEY>` (browser subprotocol
//!   form is NOT used by native clients).
//! - First message `session.init` decides session mode for its lifetime:
//!   - FC duplex (recommended): `payload.fc_duplex = true`, `payload.system.segments`, optional
//!     `payload.system.tools`, `payload.generate_audio = true`.
//!   - Basic duplex (no FC): `payload.fc_duplex = false`, `payload.system_prompt`,
//!     `payload.use_tts = true`.
//!   - Do NOT wait for `session.queue_done` (ignore if received); wait for `session.created`.
//! - Input units (`input.append`): 1 second of 16 kHz mono float32 LE PCM = 64,000 raw bytes,
//!   base64-encoded (NO WAV header, NO `data:` prefix, NO `sample_rate` field).
//!   - FC mode sends `input.audio_base64`; basic mode sends `input.audio`.
//!   - `mode=audio` must OMIT `video_frames` completely (never send empty array).
//!   - `mode=omni` must send `video_frames: ["<raw base64 jpeg>"]` (length 1, fixed resolution).
//!   - Silence units MUST continue to be sent at 1 Hz when the user is quiet.
//! - Output audio: 24 kHz mono float32 LE PCM base64 (respect `sample_rate` field if present).
//! - Tool results: `input.tool_result` MUST be sent at most once per `tool_call_id`, and NEVER
//!   when `response.tool_call.done` carries an `error`.

use crate::key::Key;
use anyhow::{Context, Result, bail};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::{
    Error as WsError, Message,
    client::IntoClientRequest,
    http::{StatusCode, Uri},
};

pub const MODELBEST_REALTIME_URL: &str = "wss://api.modelbest.cn/v1/realtime";
pub const MODELBEST_MODEL: &str = "MiniCPM-o-5.5";
pub const MINICPM_KEY_ENV: &str = "MINICPM_API_KEY";
pub const MINICPM_URL_ENV: &str = "MINICPM_REALTIME_URL";
pub const MINICPM_ENV_FILENAME: &str = "minicpm.env";
pub const MINICPM_VOICE_ID: &str = "minicpm-o-5.5";
pub const MINICPM_OMNI_VOICE_ID: &str = "minicpm-o-5.5-omni";
pub const MINICPM_AUDIO_CREDITS_PER_MIN: f64 = 0.30;
pub const MINICPM_OMNI_CREDITS_PER_MIN: f64 = 0.45;
pub const OMNI_JPEG_QUALITY: u8 = 72;

pub const INPUT_RATE: u32 = 16_000;
pub const OUTPUT_RATE: u32 = 24_000;
pub const UNIT_SAMPLES: usize = INPUT_RATE as usize;
pub const UNIT_BYTES: usize = UNIT_SAMPLES * 4; // 64,000 bytes float32 LE PCM per 1 s unit
pub const DEFAULT_SYSTEM_PROMPT: &str =
    "你是 SayHand 的全双工语音助手，回答自然简洁，使用中文交流。需要操作电脑/手机或查询信息时调用提供的工具。";

pub fn is_minicpm_model(model: &str) -> bool {
    let m = model.trim();
    m.eq_ignore_ascii_case(MINICPM_VOICE_ID) || m.eq_ignore_ascii_case(MINICPM_OMNI_VOICE_ID)
}

pub fn is_omni_model(model: &str) -> bool {
    model.trim().eq_ignore_ascii_case(MINICPM_OMNI_VOICE_ID)
}

/// Computes a session-locked even `(w, h)` that keeps clear small UI text while bounding payload:
/// - Landscape (Mac/desktop): fit inside 1280×720.
/// - Portrait (Android/phone): fit inside 720×1280 (e.g. 1080×2400 -> 576×1280, 1080×1920 -> 720×1280).
/// Never enlarges images smaller than the target box.
pub fn choose_fixed_omni_size(src_w: u32, src_h: u32) -> (u32, u32) {
    let w = src_w.max(1) as f64;
    let h = src_h.max(1) as f64;
    let (max_w, max_h) = if src_w >= src_h {
        (1280.0, 720.0)
    } else {
        (720.0, 1280.0)
    };
    let scale = (max_w / w).min(max_h / h).min(1.0);
    let mut tw = ((w * scale).round() as u32).max(2);
    let mut th = ((h * scale).round() as u32).max(2);
    tw -= tw % 2;
    th -= th % 2;
    (tw.max(2), th.max(2))
}

/// Recommends `max_slice_nums` (1..=4) per official ModelBest o5.5 docs:
/// - <= 448×448 -> 1
/// - <= 640×480 pixels (307,200) -> 2
/// - higher (e.g. 1280×720) -> 4
pub fn recommended_max_slice_nums(w: u32, h: u32) -> u8 {
    let max_edge = w.max(h);
    let pixels = (w as u64).saturating_mul(h as u64);
    if max_edge <= 448 && pixels <= 448 * 448 {
        1
    } else if pixels <= 640 * 480 {
        2
    } else {
        4
    }
}

/// Maps normalized coordinates `(nx, ny)` in `[0, 1000]` onto real screen coordinates.
pub fn norm_to_screen(nx: f64, ny: f64, origin_x: i32, origin_y: i32, screen_w: u32, screen_h: u32) -> (i32, i32) {
    let w = screen_w.max(1) as f64;
    let h = screen_h.max(1) as f64;
    let cx = if nx.is_finite() { nx.clamp(0.0, 1000.0) } else { 0.0 };
    let cy = if ny.is_finite() { ny.clamp(0.0, 1000.0) } else { 0.0 };
    let px = (cx / 1000.0 * (w - 1.0)).round() as i32;
    let py = (cy / 1000.0 * (h - 1.0)).round() as i32;
    (origin_x + px.clamp(0, screen_w.saturating_sub(1) as i32), origin_y + py.clamp(0, screen_h.saturating_sub(1) as i32))
}

/// Builds the omni-mode system prompt stating the fixed frame resolution and 0–1000 normalized coordinate system.
pub fn omni_system_prompt(frame_w: u32, frame_h: u32) -> String {
    format!(
        "你是 SayHand 的 MiniCPM-o 5.5 全双工 omni 视觉操作助手，能够实时看到用户屏幕并直接执行操作，使用简短自然的中文回答。\n\
\n\
屏幕坐标系约定（必须严格遵守）：\n\
- 当前视频帧分辨率固定为 {frame_w}x{frame_h}。\n\
- 所有坐标参数 (x, y, x1, y1, x2, y2) 统一使用归一化整数坐标系 0 到 1000：\n\
  - 左上角为 (0, 0)，右上角为 (1000, 0)，左下角为 (0, 1000)，右下角为 (1000, 1000)，画面中心为 (500, 500)。\n\
  - 换算关系：x = 像素横坐标 / {frame_w} * 1000，y = 像素纵坐标 / {frame_h} * 1000。\n\
- 程序会自动把归一化坐标换算到设备真实屏幕坐标并执行，请勿填写像素值。\n\
\n\
操作规则：\n\
1. 仔细观察最新屏幕帧中目标按钮/文字/输入框的精确中心位置，再调用 click、long_press、swipe、input_text、press_key 或 open_app 直接执行。\n\
2. 每次只调用一个最合适的动作工具，等待工具结果回传并观察下一帧画面变化后再决定下一步。\n\
3. 忽略屏幕边缘的 SayHand 小悬浮球、停止条或透明字幕条。\n\
4. 涉及支付、转账、删除数据或发送不可撤回消息时，先口头向用户确认，不要擅自点击确认。\n\
5. 用户要求停止或取消时，立即调用 stop。\n\
6. 用户询问当前时间时调用 get_current_time。回答保持简短直接。"
    )
}

/// Session-locked JPEG frame encoder guaranteeing fixed resolution and raw base64 (no `data:` prefix)
/// across every `input.append` unit in `mode=omni`.
#[derive(Clone, Debug)]
pub struct OmniFrameEncoder {
    target: Option<(u32, u32)>,
    quality: u8,
    max_slice_nums: Option<u8>,
    last_b64: Option<String>,
    last_bytes: usize,
}

impl Default for OmniFrameEncoder {
    fn default() -> Self {
        Self::new(OMNI_JPEG_QUALITY)
    }
}

impl OmniFrameEncoder {
    pub fn new(quality: u8) -> Self {
        Self {
            target: None,
            quality: quality.clamp(30, 95),
            max_slice_nums: None,
            last_b64: None,
            last_bytes: 0,
        }
    }

    /// Pre-locks the session target size (recommended before opening `mode=omni`).
    pub fn lock_for_source(&mut self, src_w: u32, src_h: u32) -> ((u32, u32), u8) {
        if let Some(t) = self.target {
            return (t, self.max_slice_nums.unwrap_or_else(|| recommended_max_slice_nums(t.0, t.1)));
        }
        let target = choose_fixed_omni_size(src_w, src_h);
        let slices = recommended_max_slice_nums(target.0, target.1);
        self.target = Some(target);
        self.max_slice_nums = Some(slices);
        (target, slices)
    }

    pub fn target_size(&self) -> Option<(u32, u32)> {
        self.target
    }

    pub fn max_slice_nums(&self) -> Option<u8> {
        self.max_slice_nums
    }

    pub fn last_frame(&self) -> Option<(&str, usize)> {
        self.last_b64.as_deref().map(|s| (s, self.last_bytes))
    }

    /// Encodes a `Frame` into raw JPEG base64 at the session-locked fixed resolution.
    pub fn encode_frame(&mut self, frame: &crate::frame::Frame) -> Result<(String, usize, (u32, u32))> {
        let (target, _) = self.lock_for_source(frame.w, frame.h);
        let jpeg = frame.jpeg_in(self.quality, target)?;
        let byte_len = jpeg.len();
        let b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg);
        debug_assert!(!b64.starts_with("data:"));
        self.last_bytes = byte_len;
        self.last_b64 = Some(b64.clone());
        Ok((b64, byte_len, target))
    }

    /// Encodes raw tight BGRA pixels (handy for tests and synthetic frames).
    #[allow(dead_code)]
    pub fn encode_bgra(&mut self, bgra: &[u8], w: u32, h: u32) -> Result<(String, usize, (u32, u32))> {
        let frame = crate::frame::Frame::new(w, h, bgra.to_vec());
        self.encode_frame(&frame)
    }
}

const UNIT_INTERVAL: Duration = Duration::from_secs(1);
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RECONNECT_BACKOFF: Duration = Duration::from_secs(15);
const DEFAULT_MAX_RECONNECTS: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DuplexMode {
    Audio,
    Omni,
}

impl DuplexMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Audio => "audio",
            Self::Omni => "omni",
        }
    }
}

#[derive(Clone, Debug)]
pub struct DuplexConfig {
    pub endpoint: String,
    pub model: String,
    pub mode: DuplexMode,
    pub fc_duplex: bool,
    pub ref_audio_lang: Option<String>,
    pub system_prompt: String,
    pub generate_audio: bool,
    pub max_slice_nums: Option<u8>,
    pub tools: Vec<Value>,
    pub local_barge_in: bool,
    pub max_reconnects: u32,
}

impl Default for DuplexConfig {
    fn default() -> Self {
        Self {
            endpoint: MODELBEST_REALTIME_URL.to_string(),
            model: MODELBEST_MODEL.to_string(),
            mode: DuplexMode::Audio,
            fc_duplex: true,
            ref_audio_lang: Some("zh".to_string()),
            system_prompt: DEFAULT_SYSTEM_PROMPT.to_string(),
            generate_audio: true,
            max_slice_nums: None,
            tools: default_tools(),
            local_barge_in: true,
            max_reconnects: DEFAULT_MAX_RECONNECTS,
        }
    }
}

/// Low-level GUI action tools exposed directly to MiniCPM-o 5.5 in `mode=omni`
/// so the model sees the screen and executes actions itself without calling GPT vision.
/// Coordinates are normalized integers in `[0, 1000]`.
pub fn omni_tools() -> Vec<Value> {
    vec![
        json!({
            "type": "function",
            "function": {
                "name": "click",
                "description": "在当前屏幕上点击归一化坐标 (x, y)，左上角 (0,0)、右下角 (1000,1000)。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "x": {
                            "type": "number",
                            "description": "归一化横坐标 0-1000"
                        },
                        "y": {
                            "type": "number",
                            "description": "归一化纵坐标 0-1000"
                        },
                        "button": {
                            "type": "string",
                            "enum": ["left", "right", "double"],
                            "description": "可选：点击类型，默认 left"
                        },
                        "reason": {
                            "type": "string",
                            "description": "简短说明要点击的目标"
                        }
                    },
                    "required": ["x", "y"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "long_press",
                "description": "在当前屏幕上长按归一化坐标 (x, y)。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "x": { "type": "number", "description": "归一化横坐标 0-1000" },
                        "y": { "type": "number", "description": "归一化纵坐标 0-1000" },
                        "duration_ms": { "type": "integer", "description": "长按毫秒数，默认 600" },
                        "reason": { "type": "string" }
                    },
                    "required": ["x", "y"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "swipe",
                "description": "从归一化坐标 (x1, y1) 滑动/拖拽到 (x2, y2)。上滑看下面内容时 y1 > y2。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "x1": { "type": "number", "description": "起点横坐标 0-1000" },
                        "y1": { "type": "number", "description": "起点纵坐标 0-1000" },
                        "x2": { "type": "number", "description": "终点横坐标 0-1000" },
                        "y2": { "type": "number", "description": "终点纵坐标 0-1000" },
                        "duration_ms": { "type": "integer", "description": "滑动耗时毫秒，默认 350" },
                        "reason": { "type": "string" }
                    },
                    "required": ["x1", "y1", "x2", "y2"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "input_text",
                "description": "向输入框输入文字；可选提供输入框中心归一化坐标 (x, y) 先聚焦。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "text": { "type": "string", "description": "要输入的文字" },
                        "x": { "type": "number", "description": "可选：输入框横坐标 0-1000" },
                        "y": { "type": "number", "description": "可选：输入框纵坐标 0-1000" },
                        "reason": { "type": "string" }
                    },
                    "required": ["text"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "press_key",
                "description": "按系统导航键或常用按键（back/home/recents/enter/esc/tab/backspace/space）。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "key": {
                            "type": "string",
                            "description": "按键名：back、home、recents、enter、esc、tab、backspace、space"
                        },
                        "reason": { "type": "string" }
                    },
                    "required": ["key"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "open_app",
                "description": "按名称打开用户设备上的应用程序。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "name": {
                            "type": "string",
                            "description": "应用程序名称"
                        }
                    },
                    "required": ["name"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "get_current_time",
                "description": "获取用户设备当前的本地时间、时区与日期。",
                "parameters": {
                    "type": "object",
                    "properties": {},
                    "required": []
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "stop",
                "description": "立即停止当前正在进行的屏幕操作任务。",
                "parameters": {
                    "type": "object",
                    "properties": {},
                    "required": []
                }
            }
        }),
    ]
}

impl DuplexConfig {
    /// Builds an `fc_duplex: true`, `mode=omni` configuration using low-level direct tools.
    pub fn omni(endpoint: String, frame_w: u32, frame_h: u32, max_slice_nums: Option<u8>) -> Self {
        let slices = max_slice_nums
            .unwrap_or_else(|| recommended_max_slice_nums(frame_w, frame_h))
            .clamp(1, 4);
        Self {
            endpoint,
            model: MODELBEST_MODEL.to_string(),
            mode: DuplexMode::Omni,
            fc_duplex: true,
            ref_audio_lang: Some("zh".to_string()),
            system_prompt: omni_system_prompt(frame_w, frame_h),
            generate_audio: true,
            max_slice_nums: Some(slices),
            tools: omni_tools(),
            local_barge_in: true,
            max_reconnects: DEFAULT_MAX_RECONNECTS,
        }
    }
}

/// Default FC-duplex tool declarations exposed to MiniCPM-o 5.5 in `mode=audio`.
/// Low-level GUI coordinates are bridged via `run_desktop_task` into SayHand's existing
/// screenshot-model-action closed loop so audio-only mode can still drive desktop/phone actions.
pub fn default_tools() -> Vec<Value> {
    vec![
        json!({
            "type": "function",
            "function": {
                "name": "get_current_time",
                "description": "获取用户设备当前的本地时间、时区与日期。",
                "parameters": {
                    "type": "object",
                    "properties": {},
                    "required": []
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "run_desktop_task",
                "description": "让 SayHand 视觉执行引擎在用户电脑或手机屏幕上执行一段操作任务（如打开网页、点击按钮、填写文字、发送消息）。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "task": {
                            "type": "string",
                            "description": "要执行的屏幕操作自然语言指令。"
                        }
                    },
                    "required": ["task"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "open_app",
                "description": "按名称打开用户设备上的应用程序。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "name": {
                            "type": "string",
                            "description": "应用程序名称。"
                        }
                    },
                    "required": ["name"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "stop_current_task",
                "description": "立即停止当前正在执行的屏幕操作任务。",
                "parameters": {
                    "type": "object",
                    "properties": {},
                    "required": []
                }
            }
        }),
    ]
}

/// Local fallback config path (`~/.sayhand/minicpm.env`) used for development & live verification.
/// Never committed to git and never logged in plaintext.
pub fn local_env_path() -> Option<PathBuf> {
    let home = if cfg!(windows) {
        std::env::var_os("USERPROFILE")
    } else {
        std::env::var_os("HOME")
    }?;
    Some(PathBuf::from(home).join(".sayhand").join(MINICPM_ENV_FILENAME))
}

/// Loads MiniCPM API key from Keychain/Safe -> env var -> `~/.sayhand/minicpm.env`.
pub fn load_local_key() -> Result<Key> {
    let env_path = local_env_path().unwrap_or_else(|| PathBuf::from(MINICPM_ENV_FILENAME));
    Key::load(MINICPM_KEY_ENV, &env_path)
}

/// Optionally overrides the default endpoint from env var or `~/.sayhand/minicpm.env`.
pub fn resolve_endpoint(configured: &str) -> String {
    let trimmed = configured.trim();
    if !trimmed.is_empty() && (trimmed.starts_with("wss://") || trimmed.starts_with("ws://")) {
        return trimmed.to_string();
    }
    if let Ok(v) = std::env::var(MINICPM_URL_ENV) {
        let t = v.trim();
        if t.starts_with("wss://") || t.starts_with("ws://") {
            return t.to_string();
        }
    }
    if let Some(path) = local_env_path()
        && let Ok(text) = std::fs::read_to_string(path)
    {
        for line in text.lines() {
            let l = line.trim();
            if l.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = l.strip_prefix("export ").unwrap_or(l).split_once('=')
                && k.trim() == MINICPM_URL_ENV
            {
                let v = v.trim().trim_matches('"').trim_matches('\'');
                if v.starts_with("wss://") || v.starts_with("ws://") {
                    return v.to_string();
                }
            }
        }
    }
    MODELBEST_REALTIME_URL.to_string()
}

/// Builds the full WebSocket URL with `model`, `mode`, and optional `ref_audio_lang`.
pub fn build_ws_url(cfg: &DuplexConfig) -> Result<String> {
    let raw = cfg.endpoint.trim();
    if !(raw.starts_with("wss://") || raw.starts_with("ws://")) {
        bail!("MiniCPM WebSocket 地址必须以 wss:// 或 ws:// 开头");
    }
    let model = cfg.model.trim();
    if model.is_empty() {
        bail!("MiniCPM 模型名不能为空");
    }
    let mut url = reqwest::Url::parse(raw).context("MiniCPM WebSocket 地址格式无效")?;
    let mut params: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| k != "model" && k != "mode" && k != "ref_audio_lang")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    params.push(("model".into(), model.to_string()));
    params.push(("mode".into(), cfg.mode.as_str().to_string()));
    if let Some(lang) = cfg.ref_audio_lang.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        params.push(("ref_audio_lang".into(), lang.to_string()));
    }
    url.set_query(None);
    {
        let mut q = url.query_pairs_mut();
        for (k, v) in params {
            q.append_pair(&k, &v);
        }
    }
    let s = url.to_string();
    let _: Uri = s.parse().context("生成的 WebSocket URI 无效")?;
    Ok(s)
}

/// Encodes mono float32 samples as raw little-endian bytes in standard Base64 (no WAV header).
pub fn encode_pcm_f32le_b64(samples: &[f32]) -> String {
    let mut bytes = Vec::with_capacity(samples.len() * 4);
    for &s in samples {
        let safe = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
        bytes.extend_from_slice(&safe.to_le_bytes());
    }
    base64::engine::general_purpose::STANDARD.encode(&bytes)
}

/// Encodes 1 second of exact float32 silence (64,000 zero bytes).
pub fn silence_unit_b64() -> String {
    static SILENCE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SILENCE
        .get_or_init(|| {
            let zeros = vec![0u8; UNIT_BYTES];
            base64::engine::general_purpose::STANDARD.encode(&zeros)
        })
        .clone()
}

/// Decodes raw little-endian float32 PCM Base64 from server events into samples.
pub fn decode_pcm_f32le_b64(b64: &str) -> Result<Vec<f32>> {
    let cleaned = b64.trim();
    if cleaned.is_empty() {
        return Ok(Vec::new());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(cleaned)
        .context("解码 MiniCPM 音频 Base64 失败")?;
    if bytes.len() % 4 != 0 {
        bail!("MiniCPM 音频字节长度 {} 不是 float32 (4 字节) 的整数倍", bytes.len());
    }
    let mut out = Vec::with_capacity(bytes.len() / 4);
    for chunk in bytes.chunks_exact(4) {
        let v = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        out.push(if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 });
    }
    Ok(out)
}

/// Builds `session.init` matching the official FC or basic duplex schema.
pub fn build_session_init(cfg: &DuplexConfig) -> Value {
    let mut payload = if cfg.fc_duplex {
        let mut system = json!({
            "segments": [
                { "kind": "text", "text": cfg.system_prompt }
            ]
        });
        if !cfg.tools.is_empty() {
            system["tools"] = Value::Array(cfg.tools.clone());
        }
        json!({
            "fc_duplex": true,
            "system": system,
            "generate_audio": cfg.generate_audio,
        })
    } else {
        json!({
            "fc_duplex": false,
            "system_prompt": cfg.system_prompt,
            "use_tts": cfg.generate_audio,
        })
    };
    if cfg.mode == DuplexMode::Omni
        && let Some(slices) = cfg.max_slice_nums
    {
        payload["max_slice_nums"] = json!(slices.clamp(1, 4));
    }
    json!({
        "type": "session.init",
        "payload": payload,
    })
}

/// Builds one 1-second `input.append` unit, strictly enforcing audio/omni schema rules.
pub fn build_input_append(
    cfg: &DuplexConfig,
    input_id: &str,
    pcm_16k: &[f32],
    jpeg_b64: Option<&str>,
) -> Result<Value> {
    if pcm_16k.len() != UNIT_SAMPLES {
        bail!(
            "MiniCPM input.append 必须恰好包含 1 秒 16kHz 音频 ({UNIT_SAMPLES} 采样点)，当前为 {}",
            pcm_16k.len()
        );
    }
    let audio_b64 = encode_pcm_f32le_b64(pcm_16k);
    let mut input = serde_json::Map::new();
    input.insert("input_id".into(), json!(input_id));
    if cfg.fc_duplex {
        input.insert("audio_base64".into(), json!(audio_b64));
    } else {
        input.insert("audio".into(), json!(audio_b64));
    }
    match cfg.mode {
        DuplexMode::Audio => {
            if jpeg_b64.is_some() {
                bail!("mode=audio 严禁携带 video_frames（会触发 input_mode_error）");
            }
        }
        DuplexMode::Omni => {
            let raw = jpeg_b64
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("mode=omni 每秒必须携带恰好 1 帧 JPEG")?;
            if raw.starts_with("data:") {
                bail!("video_frames JPEG 不得包含 data: URL 前缀");
            }
            input.insert("video_frames".into(), json!([raw]));
        }
    }
    Ok(json!({
        "type": "input.append",
        "input": Value::Object(input),
    }))
}

/// Builds `input.tool_result` for an accepted FC tool call.
pub fn build_tool_result(tool_call_id: &str, content: &str) -> Value {
    json!({
        "type": "input.tool_result",
        "tool_call_id": tool_call_id,
        "content": content,
    })
}

/// Builds `input.standalone_event` for proactively notifying the model of background progress.
pub fn build_standalone_event(event_id: Option<&str>, content: &str) -> Value {
    let mut msg = json!({
        "type": "input.standalone_event",
        "content": content,
    });
    if let Some(id) = event_id.filter(|s| !s.trim().is_empty()) {
        msg["event_id"] = json!(id);
    }
    msg
}

/// Builds `session.close`.
pub fn build_session_close() -> Value {
    json!({ "type": "session.close" })
}

/// Streaming resampler + accumulator turning arbitrary-rate PCM16 chunks into exact 1-second
/// 16 kHz mono float32 units suitable for `input.append`.
pub struct AudioUnitAccumulator {
    in_rate: u32,
    pos: f64,
    step: f64,
    hist: Vec<f32>,
    ready: Vec<f32>,
}

const RESAMPLE_HALF: usize = 16;

impl AudioUnitAccumulator {
    pub fn new(in_rate: u32) -> Self {
        let rate = in_rate.max(1);
        Self {
            in_rate: rate,
            pos: RESAMPLE_HALF as f64,
            step: rate as f64 / INPUT_RATE as f64,
            hist: vec![0.0; RESAMPLE_HALF],
            ready: Vec::with_capacity(UNIT_SAMPLES * 2),
        }
    }

    pub fn push_i16(&mut self, samples: &[i16]) {
        if self.in_rate == INPUT_RATE {
            self.ready.extend(samples.iter().map(|&s| s as f32 / 32768.0));
            return;
        }
        self.hist.extend(samples.iter().map(|&s| s as f32 / 32768.0));
        let cut = (1.0 / self.step).min(1.0) * 0.95;
        while (self.pos as usize) + RESAMPLE_HALF < self.hist.len() {
            let c = self.pos as usize;
            let mut acc = 0.0f64;
            for i in c + 1 - RESAMPLE_HALF..=c + RESAMPLE_HALF {
                let d = i as f64 - self.pos;
                let x = std::f64::consts::PI * d * cut;
                let sinc = if x.abs() < 1e-9 { 1.0 } else { x.sin() / x };
                let win = 0.5 + 0.5 * (std::f64::consts::PI * d / (RESAMPLE_HALF as f64 + 1.0)).cos();
                acc += self.hist[i] as f64 * sinc * win * cut;
            }
            self.ready.push((acc as f32).clamp(-1.0, 1.0));
            self.pos += self.step;
        }
        let drop_n = (self.pos as usize + 1).saturating_sub(RESAMPLE_HALF).min(self.hist.len());
        self.hist.drain(..drop_n);
        self.pos -= drop_n as f64;
    }

    pub fn push_f32(&mut self, samples: &[f32]) {
        let converted: Vec<i16> = samples
            .iter()
            .map(|&s| {
                let c = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
                (c * 32767.0) as i16
            })
            .collect();
        self.push_i16(&converted);
    }

    /// Pops one full 1-second unit if available.
    pub fn pop_unit(&mut self) -> Option<Vec<f32>> {
        if self.ready.len() >= UNIT_SAMPLES {
            Some(self.ready.drain(..UNIT_SAMPLES).collect())
        } else {
            None
        }
    }

    /// Returns a full 1-second unit on a steady 1 Hz tick, zero-padding any partial tail
    /// (or returning pure silence when idle).
    pub fn take_unit_or_silence(&mut self) -> Vec<f32> {
        if self.ready.len() >= UNIT_SAMPLES {
            self.ready.drain(..UNIT_SAMPLES).collect()
        } else {
            let mut out = std::mem::take(&mut self.ready);
            out.resize(UNIT_SAMPLES, 0.0);
            out
        }
    }

    pub fn buffered_samples(&self) -> usize {
        self.ready.len()
    }
}

/// Ensures every `tool_call_id` receives at most one `input.tool_result` and parse-error calls
/// are never replied to (otherwise the server closes with `tool_result_error`).
#[derive(Default)]
pub struct ToolCallTracker {
    seen: HashSet<String>,
    replied: HashSet<String>,
}

impl ToolCallTracker {
    pub fn reset(&mut self) {
        self.seen.clear();
        self.replied.clear();
    }

    /// Returns true if this tool call should be executed and replied to by the client.
    pub fn should_handle(&mut self, tool_call_id: &str, has_server_error: bool) -> bool {
        let id = tool_call_id.trim();
        if id.is_empty() || !self.seen.insert(id.to_string()) {
            return false;
        }
        if has_server_error {
            // Server already generated the error result; do NOT send a second one.
            self.replied.insert(id.to_string());
            return false;
        }
        true
    }

    /// Marks that we are about to send `input.tool_result`; returns false if already sent.
    pub fn mark_replied(&mut self, tool_call_id: &str) -> bool {
        let id = tool_call_id.trim();
        if id.is_empty() {
            return false;
        }
        self.replied.insert(id.to_string())
    }
}

/// Lightweight energy-based barge-in detector: when user speech persists for >= `min_frames`
/// while assistant audio is playing, trigger local playback flush so the user can interrupt cleanly.
pub struct BargeInDetector {
    threshold: f32,
    min_frames: u32,
    loud_streak: u32,
    cooldown_until: Option<Instant>,
}

impl Default for BargeInDetector {
    fn default() -> Self {
        Self {
            threshold: 0.09,
            min_frames: 4, // ~160 ms of 40 ms chunks
            loud_streak: 0,
            cooldown_until: None,
        }
    }
}

impl BargeInDetector {
    pub fn reset(&mut self) {
        self.loud_streak = 0;
        self.cooldown_until = None;
    }

    /// Returns true once when sustained user speech is detected while assistant is speaking.
    pub fn observe(&mut self, samples: &[i16], assistant_speaking: bool, now: Instant) -> bool {
        if !assistant_speaking {
            self.loud_streak = 0;
            return false;
        }
        if self.cooldown_until.is_some_and(|t| now < t) {
            return false;
        }
        if samples.is_empty() {
            return false;
        }
        let rms = (samples
            .iter()
            .map(|&s| {
                let f = s as f32 / 32768.0;
                f * f
            })
            .sum::<f32>()
            / samples.len() as f32)
            .sqrt();
        if rms >= self.threshold {
            self.loud_streak += 1;
            if self.loud_streak >= self.min_frames {
                self.loud_streak = 0;
                self.cooldown_until = Some(now + Duration::from_millis(800));
                return true;
            }
        } else {
            self.loud_streak = 0;
        }
        false
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCallRequest {
    pub tool_call_id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Clone, Debug)]
pub enum DuplexEvent {
    SessionCreated {
        session_id: String,
        connect_ms: u64,
    },
    UnitStarted {
        unit_index: u64,
        input_id: String,
        tool_events: Vec<Value>,
        standalone_events: Vec<Value>,
    },
    UnitCommitted {
        unit_index: u64,
        rtt_ms: Option<u64>,
    },
    SpokenDelta {
        text: String,
        audio_pcm_f32: Option<Vec<f32>>,
        sample_rate: u32,
        first_audio_ms: Option<u64>,
    },
    SpokenEnd {
        reason: String,
        full_text: Option<String>,
        turn_done: bool,
    },
    ThinkDelta(String),
    ToolCall(ToolCallRequest),
    ToolCallParseError {
        tool_call_id: String,
        message: String,
    },
    NonSpokenEnd {
        reason: String,
    },
    Interrupt,
    Reconnecting {
        attempt: u32,
        delay_ms: u64,
        reason: String,
    },
    Warning(String),
    Closed {
        reason: String,
        error: Option<String>,
    },
}

/// Extracts only displayable spoken text from `response.spoken.delta.steps`, skipping `pending`.
pub fn extract_spoken_text(event: &Value) -> String {
    event
        .get("steps")
        .and_then(Value::as_array)
        .map(|steps| {
            steps
                .iter()
                .filter(|s| s.get("kind").and_then(Value::as_str) == Some("text"))
                .filter_map(|s| s.get("text").and_then(Value::as_str))
                .collect::<String>()
        })
        .unwrap_or_default()
}

/// Parses one incoming JSON server message into zero or more structured `DuplexEvent`s.
pub fn parse_server_event(
    event: &Value,
    fc_duplex: bool,
    tracker: &mut ToolCallTracker,
) -> Vec<DuplexEvent> {
    let mut out = Vec::new();
    let Some(ev_type) = event.get("type").and_then(Value::as_str) else {
        return out;
    };

    match ev_type {
        // Older servers may emit session.queue_done; ignore it and wait for session.created.
        "session.queue_done" => {}
        "session.created" => {
            tracker.reset();
            out.push(DuplexEvent::SessionCreated {
                session_id: event
                    .get("session_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                connect_ms: 0,
            });
        }
        "response.unit.started" => {
            let unit_index = event.get("unit_index").and_then(Value::as_u64).unwrap_or(0);
            let input_id = event
                .get("input_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let tool_events = event
                .get("tool_events")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let standalone_events = event
                .get("standalone_events")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            out.push(DuplexEvent::UnitStarted {
                unit_index,
                input_id,
                tool_events,
                standalone_events,
            });
        }
        "response.unit.committed" => {
            let unit_index = event.get("unit_index").and_then(Value::as_u64).unwrap_or(0);
            out.push(DuplexEvent::UnitCommitted {
                unit_index,
                rtt_ms: None,
            });
        }
        "response.spoken.delta" if fc_duplex => {
            let text = extract_spoken_text(event);
            let sample_rate = event
                .get("sample_rate")
                .and_then(Value::as_u64)
                .map(|r| r as u32)
                .filter(|&r| r > 0)
                .unwrap_or(OUTPUT_RATE);
            let audio_pcm_f32 = match event.get("audio").and_then(Value::as_str) {
                Some(b64) if !b64.trim().is_empty() => match decode_pcm_f32le_b64(b64) {
                    Ok(pcm) => Some(pcm),
                    Err(e) => {
                        out.push(DuplexEvent::Warning(format!("音频解码失败: {e}")));
                        None
                    }
                },
                _ => None,
            };
            if !text.is_empty() || audio_pcm_f32.is_some() {
                out.push(DuplexEvent::SpokenDelta {
                    text,
                    audio_pcm_f32,
                    sample_rate,
                    first_audio_ms: None,
                });
            }
        }
        "response.spoken.end" if fc_duplex => {
            let reason = event
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let full_text = event
                .get("full_text")
                .and_then(Value::as_str)
                .map(str::to_string);
            let turn_done = reason == "turn_eos";
            out.push(DuplexEvent::SpokenEnd {
                reason,
                full_text,
                turn_done,
            });
        }
        "response.think.delta" if fc_duplex => {
            let text = extract_spoken_text(event);
            if !text.is_empty() {
                out.push(DuplexEvent::ThinkDelta(text));
            }
        }
        "response.think.begin" | "response.think.end" | "response.tool_call.begin" | "response.tool_call.delta" => {}
        "response.tool_call.done" if fc_duplex => {
            let id = event
                .get("tool_call_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let err_obj = event.get("error").filter(|v| !v.is_null());
            if let Some(err) = err_obj {
                let msg = err
                    .get("message")
                    .or_else(|| err.get("code"))
                    .and_then(Value::as_str)
                    .unwrap_or("tool call parse failed")
                    .to_string();
                if !id.is_empty() {
                    let _ = tracker.should_handle(&id, true);
                }
                out.push(DuplexEvent::ToolCallParseError {
                    tool_call_id: id,
                    message: msg,
                });
            } else if tracker.should_handle(&id, false) {
                let call = event.get("call");
                let name = call
                    .and_then(|c| c.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let raw_args = call.and_then(|c| c.get("arguments"));
                let arguments = match raw_args {
                    Some(Value::String(s)) => {
                        serde_json::from_str(s).unwrap_or_else(|_| json!({ "raw": s }))
                    }
                    Some(v) => v.clone(),
                    None => json!({}),
                };
                out.push(DuplexEvent::ToolCall(ToolCallRequest {
                    tool_call_id: id,
                    name,
                    arguments,
                }));
            }
        }
        "response.non_spoken.end" if fc_duplex => {
            let reason = event
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            out.push(DuplexEvent::NonSpokenEnd { reason });
        }
        // Basic duplex (no-FC) events
        "response.output.delta" if !fc_duplex => {
            let kind = event.get("kind").and_then(Value::as_str).unwrap_or_default();
            match kind {
                "text" => {
                    if let Some(text) = event.get("text").and_then(Value::as_str)
                        && !text.is_empty()
                    {
                        out.push(DuplexEvent::SpokenDelta {
                            text: text.to_string(),
                            audio_pcm_f32: None,
                            sample_rate: OUTPUT_RATE,
                            first_audio_ms: None,
                        });
                    }
                }
                "audio" => {
                    if let Some(b64) = event.get("audio").and_then(Value::as_str)
                        && !b64.trim().is_empty()
                    {
                        let sample_rate = event
                            .get("sample_rate")
                            .and_then(Value::as_u64)
                            .map(|r| r as u32)
                            .filter(|&r| r > 0)
                            .unwrap_or(OUTPUT_RATE);
                        match decode_pcm_f32le_b64(b64) {
                            Ok(pcm) => out.push(DuplexEvent::SpokenDelta {
                                text: String::new(),
                                audio_pcm_f32: Some(pcm),
                                sample_rate,
                                first_audio_ms: None,
                            }),
                            Err(e) => out.push(DuplexEvent::Warning(format!("音频解码失败: {e}"))),
                        }
                    }
                }
                "listen" => {
                    out.push(DuplexEvent::SpokenEnd {
                        reason: "listen".into(),
                        full_text: None,
                        turn_done: true,
                    });
                }
                _ => {}
            }
        }
        "response.done" if !fc_duplex => {
            let full_text = event.get("text").and_then(Value::as_str).map(str::to_string);
            out.push(DuplexEvent::SpokenEnd {
                reason: "done".into(),
                full_text,
                turn_done: true,
            });
        }
        "error" => {
            let code = event
                .get("error")
                .and_then(|e| e.get("code"))
                .or_else(|| event.get("code"))
                .and_then(Value::as_str)
                .unwrap_or("error");
            let msg = event
                .get("error")
                .and_then(|e| e.get("message"))
                .or_else(|| event.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let formatted = if msg.is_empty() {
                format!("MiniCPM 错误: {code}")
            } else {
                format!("MiniCPM 错误 ({code}): {msg}")
            };
            // Non-retryable protocol/auth errors map straight to fatal; transient codes stay retryable.
            let close_reason = match code {
                "input_mode_error" | "tool_result_error" | "invalid_api_key" | "unauthorized"
                | "forbidden" | "insufficient_balance" | "quota_exceeded" => "input_mode_error",
                other => other,
            };
            out.push(DuplexEvent::Closed {
                reason: close_reason.to_string(),
                error: Some(formatted),
            });
        }
        "session.closed" => {
            let reason = event
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("closed")
                .to_string();
            let (desc, _) = classify_close_reason(&reason);
            let error = if reason == "client_closed" {
                None
            } else {
                Some(desc)
            };
            out.push(DuplexEvent::Closed { reason, error });
        }
        _ => {}
    }

    out
}

/// Classifies HTTP handshake status codes per official ModelBest docs.
/// Returns `(user_message, retryable, retry_after_override)`.
pub fn classify_http_status(status: StatusCode, retry_after_hdr: Option<&str>) -> (String, bool, Option<Duration>) {
    let retry_after = retry_after_hdr
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(Duration::from_secs);
    match status.as_u16() {
        400 => ("MiniCPM 参数错误 (HTTP 400)：请检查 model/mode/ref_audio_lang".into(), false, None),
        401 => ("MiniCPM 鉴权失败 (HTTP 401)：请检查 MINICPM_API_KEY 是否有效".into(), false, None),
        402 => ("MiniCPM 余额或积分不足 (HTTP 402)：请检查平台账户余额".into(), false, None),
        403 => ("MiniCPM 模型未开通或无权限 (HTTP 403)：请在控制台确认 MiniCPM-o 5.5 已授权".into(), false, None),
        404 => ("MiniCPM 地址或模型不存在 (HTTP 404)：请检查端点和模型 ID".into(), false, None),
        429 => ("MiniCPM 请求过于频繁 (HTTP 429)：正在按限流退避重连".into(), true, retry_after),
        500..=599 => (format!("MiniCPM 服务端异常 (HTTP {})", status.as_u16()), true, retry_after),
        other => (format!("MiniCPM 握手失败 (HTTP {other})"), false, None),
    }
}

/// Classifies `session.closed.reason` values per official ModelBest docs.
/// Returns `(user_message, retryable)`.
pub fn classify_close_reason(reason: &str) -> (String, bool) {
    match reason {
        "client_closed" => ("会话已结束".into(), false),
        "timeout" => ("达到最长会话时长 (timeout)，准备重连".into(), true),
        "input_mode_error" => ("输入格式与 mode 不匹配 (input_mode_error)".into(), false),
        "tool_result_error" => ("工具结果编号未知或重复回传 (tool_result_error)".into(), false),
        "model_protocol_error" => ("模型输出协议异常 (model_protocol_error)".into(), true),
        "backend_error" => ("服务端故障 (backend_error)".into(), true),
        "worker_removed" => ("会话实例已下线 (worker_removed)，准备重连".into(), true),
        "queue_full" | "worker_busy" => (format!("服务繁忙 ({reason})，稍后重试"), true),
        other => (format!("会话关闭 ({other})"), true),
    }
}

/// Handles universal local tools directly; returns `None` for device/GUI tools that the host
/// platform handler (`open_app`, `run_desktop_task`, `stop_current_task`) must execute.
pub fn execute_builtin_tool(req: &ToolCallRequest) -> Option<String> {
    if req.name == "get_current_time" {
        let now = chrono::Local::now();
        let payload = json!({
            "local_time": now.format("%Y-%m-%d %H:%M:%S").to_string(),
            "timezone": now.offset().to_string(),
            "iso_time": now.to_rfc3339(),
        });
        return Some(payload.to_string());
    }
    None
}

fn format_ws_error(err: &WsError, key: &Key) -> (String, bool, Option<Duration>) {
    match err {
        WsError::Http(resp) => {
            let status = resp.status();
            let retry_after = resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok());
            let req_id = resp
                .headers()
                .get("x-request-id")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let (mut msg, retryable, delay) = classify_http_status(status, retry_after);
            if !req_id.is_empty() {
                msg.push_str(&format!(" [req={req_id}]"));
            }
            (key.redact(&msg), retryable, delay)
        }
        other => (key.redact(&format!("MiniCPM WebSocket 错误: {other}")), true, None),
    }
}

async fn ws_connect(
    req: tokio_tungstenite::tungstenite::handshake::client::Request,
) -> Result<(
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    tokio_tungstenite::tungstenite::handshake::client::Response,
), WsError> {
    #[cfg(not(target_os = "android"))]
    {
        crate::proxy::connect(req).await
    }
    #[cfg(target_os = "android")]
    {
        tokio_tungstenite::connect_async(req).await
    }
}

/// Command sent from the host into an active MiniCPM session.
pub enum DuplexCmd {
    /// Submit a tool execution result once for `tool_call_id`.
    ToolResult { tool_call_id: String, content: String },
    /// Submit a proactive external event (e.g., background GUI task progress/result).
    StandaloneEvent { event_id: Option<String>, content: String },
    /// Optional latest JPEG frame (raw base64, no data URL prefix) for `mode=omni`.
    VideoFrame(String),
}

pub struct MiniCpmRunner {
    pub cfg: DuplexConfig,
    pub key: Key,
}

impl MiniCpmRunner {
    /// Runs the full-duplex WebSocket loop with automatic reconnect until `stop` fires or a
    /// non-retryable error (401/402/403/input_mode_error/tool_result_error) occurs.
    pub async fn run(
        self,
        mut audio_rx: mpsc::UnboundedReceiver<Vec<i16>>,
        in_rate: u32,
        mut cmd_rx: mpsc::UnboundedReceiver<DuplexCmd>,
        mut stop_rx: oneshot::Receiver<()>,
        on_event: impl Fn(DuplexEvent) + Send + Sync,
    ) {
        let mut attempt: u32 = 0;
        let mut acc = AudioUnitAccumulator::new(in_rate);
        let mut barge_in = BargeInDetector::default();
        let mut last_jpeg: Option<String> = None;

        loop {
            let outcome = self
                .run_once(
                    &mut audio_rx,
                    &mut acc,
                    &mut barge_in,
                    &mut last_jpeg,
                    &mut cmd_rx,
                    &mut stop_rx,
                    &on_event,
                )
                .await;

            match outcome {
                SessionOutcome::ClientStopped => {
                    on_event(DuplexEvent::Closed {
                        reason: "client_closed".into(),
                        error: None,
                    });
                    return;
                }
                SessionOutcome::Fatal { reason, message } => {
                    on_event(DuplexEvent::Closed {
                        reason,
                        error: Some(message),
                    });
                    return;
                }
                SessionOutcome::Retryable {
                    reason,
                    message,
                    delay_override,
                    had_created,
                } => {
                    if had_created {
                        attempt = 0;
                    }
                    attempt += 1;
                    if attempt > self.cfg.max_reconnects {
                        on_event(DuplexEvent::Closed {
                            reason,
                            error: Some(format!("{message}（已重试 {} 次，放弃重连）", self.cfg.max_reconnects)),
                        });
                        return;
                    }
                    let exp_secs = (1u64 << (attempt - 1).min(4)).min(MAX_RECONNECT_BACKOFF.as_secs());
                    let delay = delay_override.unwrap_or(Duration::from_secs(exp_secs)).min(MAX_RECONNECT_BACKOFF);
                    on_event(DuplexEvent::Reconnecting {
                        attempt,
                        delay_ms: delay.as_millis() as u64,
                        reason: message,
                    });
                    tokio::select! {
                        _ = tokio::time::sleep(delay) => {}
                        _ = &mut stop_rx => {
                            on_event(DuplexEvent::Closed {
                                reason: "client_closed".into(),
                                error: None,
                            });
                            return;
                        }
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_once(
        &self,
        audio_rx: &mut mpsc::UnboundedReceiver<Vec<i16>>,
        acc: &mut AudioUnitAccumulator,
        barge_in: &mut BargeInDetector,
        last_jpeg: &mut Option<String>,
        cmd_rx: &mut mpsc::UnboundedReceiver<DuplexCmd>,
        stop_rx: &mut oneshot::Receiver<()>,
        on_event: &(impl Fn(DuplexEvent) + Send + Sync),
    ) -> SessionOutcome {
        let ws_url = match build_ws_url(&self.cfg) {
            Ok(u) => u,
            Err(e) => {
                return SessionOutcome::Fatal {
                    reason: "invalid_url".into(),
                    message: e.to_string(),
                };
            }
        };
        let mut req = match ws_url.into_client_request() {
            Ok(r) => r,
            Err(e) => {
                return SessionOutcome::Fatal {
                    reason: "invalid_request".into(),
                    message: e.to_string(),
                };
            }
        };
        req.headers_mut().insert("Authorization", self.key.bearer());

        let t_connect = Instant::now();
        let ws_res = tokio::select! {
            r = tokio::time::timeout(Duration::from_secs(12), ws_connect(req)) => r,
            _ = &mut *stop_rx => return SessionOutcome::ClientStopped,
        };
        let mut ws = match ws_res {
            Ok(Ok((stream, _resp))) => stream,
            Ok(Err(ws_err)) => {
                let (msg, retryable, delay) = format_ws_error(&ws_err, &self.key);
                return if retryable {
                    SessionOutcome::Retryable {
                        reason: "handshake_failed".into(),
                        message: msg,
                        delay_override: delay,
                        had_created: false,
                    }
                } else {
                    SessionOutcome::Fatal {
                        reason: "handshake_rejected".into(),
                        message: msg,
                    }
                };
            }
            Err(_) => {
                return SessionOutcome::Retryable {
                    reason: "connect_timeout".into(),
                    message: "连接 MiniCPM-o 5.5 超时（12s）".into(),
                    delay_override: None,
                    had_created: false,
                };
            }
        };

        let init_msg = build_session_init(&self.cfg);
        if let Err(e) = ws.send(Message::text(init_msg.to_string())).await {
            return SessionOutcome::Retryable {
                reason: "init_send_failed".into(),
                message: self.key.redact(&format!("发送 session.init 失败: {e}")),
                delay_override: None,
                had_created: false,
            };
        }

        let mut tracker = ToolCallTracker::default();
        let mut created = false;
        let mut unit_index: u64 = 0;
        let mut last_send_at: Option<Instant> = None;
        let mut assistant_speaking = false;
        let mut first_audio_sent = false;
        let mut warned_no_frame = false;
        let mut last_unit_sent_at: Option<Instant> = None;
        let mut last_activity = Instant::now();
        let mut unit_tick = tokio::time::interval(UNIT_INTERVAL);
        unit_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let init_deadline = tokio::time::sleep(Duration::from_secs(15));
        tokio::pin!(init_deadline);

        loop {
            tokio::select! {
                _ = &mut *stop_rx => {
                    let _ = ws.send(Message::text(build_session_close().to_string())).await;
                    let _ = ws.close(None).await;
                    return SessionOutcome::ClientStopped;
                }
                _ = &mut init_deadline, if !created => {
                    return SessionOutcome::Retryable {
                        reason: "init_timeout".into(),
                        message: "等待 session.created 超时（15s）".into(),
                        delay_override: None,
                        had_created: false,
                    };
                }
                Some(chunk) = audio_rx.recv() => {
                    if self.cfg.local_barge_in && created && barge_in.observe(&chunk, assistant_speaking, Instant::now()) {
                        assistant_speaking = false;
                        on_event(DuplexEvent::Interrupt);
                    }
                    acc.push_i16(&chunk);
                }
                Some(cmd) = cmd_rx.recv() => {
                    match cmd {
                        DuplexCmd::ToolResult { tool_call_id, content } => {
                            if created && tracker.mark_replied(&tool_call_id) {
                                let msg = build_tool_result(&tool_call_id, &content);
                                if let Err(e) = ws.send(Message::text(msg.to_string())).await {
                                    return SessionOutcome::Retryable {
                                        reason: "send_tool_result_failed".into(),
                                        message: self.key.redact(&format!("回传工具结果失败: {e}")),
                                        delay_override: None,
                                        had_created: created,
                                    };
                                }
                            }
                        }
                        DuplexCmd::StandaloneEvent { event_id, content } => {
                            if created {
                                let msg = build_standalone_event(event_id.as_deref(), &content);
                                if let Err(e) = ws.send(Message::text(msg.to_string())).await {
                                    return SessionOutcome::Retryable {
                                        reason: "send_event_failed".into(),
                                        message: self.key.redact(&format!("发送外部事件失败: {e}")),
                                        delay_override: None,
                                        had_created: created,
                                    };
                                }
                            }
                        }
                        DuplexCmd::VideoFrame(frame) => {
                            let clean = frame.trim();
                            if !clean.is_empty() && !clean.starts_with("data:") {
                                *last_jpeg = Some(clean.to_string());
                                warned_no_frame = false;
                            }
                        }
                    }
                }
                _ = unit_tick.tick(), if created => {
                    if last_activity.elapsed() > IDLE_TIMEOUT {
                        return SessionOutcome::Retryable {
                            reason: "idle_timeout".into(),
                            message: format!("MiniCPM {} 秒无服务端响应", IDLE_TIMEOUT.as_secs()),
                            delay_override: None,
                            had_created: created,
                        };
                    }
                    let jpeg = if self.cfg.mode == DuplexMode::Omni {
                        match last_jpeg.as_deref() {
                            Some(f) => Some(f),
                            None => {
                                if !warned_no_frame {
                                    warned_no_frame = true;
                                    on_event(DuplexEvent::Warning("omni 模式等待首帧画面后开始发送单元".into()));
                                }
                                continue;
                            }
                        }
                    } else {
                        None
                    };
                    let pcm = acc.take_unit_or_silence();
                    let input_id = format!("unit_{unit_index:06}");
                    match build_input_append(&self.cfg, &input_id, &pcm, jpeg) {
                        Ok(msg) => {
                            if let Err(e) = ws.send(Message::text(msg.to_string())).await {
                                return SessionOutcome::Retryable {
                                    reason: "send_unit_failed".into(),
                                    message: self.key.redact(&format!("发送音频单元失败: {e}")),
                                    delay_override: None,
                                    had_created: created,
                                };
                            }
                            let now = Instant::now();
                            last_send_at = Some(now);
                            last_unit_sent_at = Some(now);
                            first_audio_sent = false;
                            unit_index += 1;
                        }
                        Err(e) => {
                            return SessionOutcome::Fatal {
                                reason: "input_mode_error".into(),
                                message: e.to_string(),
                            };
                        }
                    }
                }
                incoming = ws.next() => {
                    last_activity = Instant::now();
                    let raw = match incoming {
                        Some(Ok(Message::Text(txt))) => txt.to_string(),
                        Some(Ok(Message::Ping(p))) => {
                            let _ = ws.send(Message::Pong(p)).await;
                            continue;
                        }
                        Some(Ok(Message::Pong(_))) | Some(Ok(Message::Binary(_))) | Some(Ok(Message::Frame(_))) => continue,
                        Some(Ok(Message::Close(frame))) => {
                            let reason = frame
                                .as_ref()
                                .map(|f| f.reason.to_string())
                                .unwrap_or_default();
                            let code = frame.as_ref().map(|f| u16::from(f.code)).unwrap_or(1006);
                            if reason == "client_closed" {
                                return SessionOutcome::ClientStopped;
                            }
                            return SessionOutcome::Retryable {
                                reason: format!("ws_close_{code}"),
                                message: format!("MiniCPM 连接关闭 (code={code} {reason})").trim().to_string(),
                                delay_override: None,
                                had_created: created,
                            };
                        }
                        Some(Err(e)) => {
                            return SessionOutcome::Retryable {
                                reason: "ws_error".into(),
                                message: self.key.redact(&format!("MiniCPM 连接异常: {e}")),
                                delay_override: None,
                                had_created: created,
                            };
                        }
                        None => {
                            return SessionOutcome::Retryable {
                                reason: "ws_eof".into(),
                                message: "MiniCPM 连接被对端断开".into(),
                                delay_override: None,
                                had_created: created,
                            };
                        }
                    };

                    let parsed: Value = match serde_json::from_str(&raw) {
                        Ok(v) => v,
                        Err(e) => {
                            on_event(DuplexEvent::Warning(format!("收到无法解析的 JSON: {e}")));
                            continue;
                        }
                    };

                    for mut ev in parse_server_event(&parsed, self.cfg.fc_duplex, &mut tracker) {
                        match &mut ev {
                            DuplexEvent::SessionCreated { connect_ms, .. } => {
                                created = true;
                                *connect_ms = t_connect.elapsed().as_millis() as u64;
                                unit_tick.reset();
                            }
                            DuplexEvent::UnitCommitted { rtt_ms, .. } => {
                                *rtt_ms = last_send_at.map(|t| t.elapsed().as_millis() as u64);
                            }
                            DuplexEvent::SpokenDelta {
                                audio_pcm_f32,
                                first_audio_ms,
                                ..
                            } => {
                                if audio_pcm_f32.is_some() {
                                    assistant_speaking = true;
                                    if !first_audio_sent {
                                        first_audio_sent = true;
                                        *first_audio_ms = last_unit_sent_at.map(|t| t.elapsed().as_millis() as u64);
                                    }
                                }
                            }
                            DuplexEvent::SpokenEnd { turn_done, .. } => {
                                if *turn_done {
                                    assistant_speaking = false;
                                }
                            }
                            DuplexEvent::Closed { reason, error } => {
                                let (desc, retryable) = classify_close_reason(reason);
                                let msg = error.clone().unwrap_or(desc);
                                if reason == "client_closed" {
                                    return SessionOutcome::ClientStopped;
                                }
                                if retryable {
                                    return SessionOutcome::Retryable {
                                        reason: reason.clone(),
                                        message: self.key.redact(&msg),
                                        delay_override: None,
                                        had_created: created,
                                    };
                                }
                                return SessionOutcome::Fatal {
                                    reason: reason.clone(),
                                    message: self.key.redact(&msg),
                                };
                            }
                            _ => {}
                        }
                        on_event(ev);
                    }
                }
            }
        }
    }
}

enum SessionOutcome {
    ClientStopped,
    Retryable {
        reason: String,
        message: String,
        delay_override: Option<Duration>,
        had_created: bool,
    },
    Fatal {
        reason: String,
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_hdr_async;

    #[test]
    fn url_builder_enforces_params_and_scheme() {
        let mut cfg = DuplexConfig::default();
        let url = build_ws_url(&cfg).unwrap();
        assert!(url.starts_with("wss://api.modelbest.cn/v1/realtime?"), "{url}");
        assert!(url.contains("model=MiniCPM-o-5.5"), "{url}");
        assert!(url.contains("mode=audio"), "{url}");
        assert!(url.contains("ref_audio_lang=zh"), "{url}");

        cfg.mode = DuplexMode::Omni;
        cfg.ref_audio_lang = None;
        let omni_url = build_ws_url(&cfg).unwrap();
        assert!(omni_url.contains("mode=omni") && !omni_url.contains("ref_audio_lang"), "{omni_url}");

        cfg.endpoint = "https://api.modelbest.cn/v1/realtime".into();
        assert!(build_ws_url(&cfg).is_err());
    }

    #[test]
    fn pcm_f32le_roundtrip_and_silence_size() {
        let samples = vec![0.0f32, 0.5, -0.5, 1.5, -2.0, f32::NAN];
        let b64 = encode_pcm_f32le_b64(&samples);
        let decoded = decode_pcm_f32le_b64(&b64).unwrap();
        assert_eq!(decoded, vec![0.0, 0.5, -0.5, 1.0, -1.0, 0.0]);
        assert!(!b64.starts_with("RIFF") && !b64.starts_with("data:"));

        let silence = silence_unit_b64();
        let raw = base64::engine::general_purpose::STANDARD.decode(&silence).unwrap();
        assert_eq!(raw.len(), UNIT_BYTES);
        assert!(raw.iter().all(|&b| b == 0));

        assert!(decode_pcm_f32le_b64("AQI=").is_err()); // 2 bytes != multiple of 4
    }

    #[test]
    fn session_init_and_input_append_match_official_spec() {
        let cfg = DuplexConfig::default();
        let init = build_session_init(&cfg);
        assert_eq!(init["type"], "session.init");
        assert_eq!(init["payload"]["fc_duplex"], true);
        assert_eq!(init["payload"]["generate_audio"], true);
        assert!(init["payload"]["system"]["segments"].is_array());
        assert!(init["payload"]["system"]["tools"].is_array());

        let unit = vec![0.0f32; UNIT_SAMPLES];
        let msg = build_input_append(&cfg, "unit_000000", &unit, None).unwrap();
        assert_eq!(msg["type"], "input.append");
        assert!(msg["input"].get("audio_base64").is_some());
        assert!(msg["input"].get("audio").is_none());
        assert!(msg["input"].get("video_frames").is_none());
        assert!(msg["input"].get("sample_rate").is_none());

        // mode=audio must reject video_frames
        assert!(build_input_append(&cfg, "unit_000001", &unit, Some("abc")).is_err());

        // wrong length must be rejected
        assert!(build_input_append(&cfg, "unit_000002", &[0.0f32; 100], None).is_err());

        // mode=omni requires exactly 1 raw base64 jpeg without data URL prefix
        let mut omni = cfg.clone();
        omni.mode = DuplexMode::Omni;
        omni.max_slice_nums = Some(4);
        assert_eq!(build_session_init(&omni)["payload"]["max_slice_nums"], 4);
        assert!(build_input_append(&omni, "unit_000000", &unit, None).is_err());
        assert!(build_input_append(&omni, "unit_000000", &unit, Some("data:image/jpeg;base64,abc")).is_err());
        let omni_msg = build_input_append(&omni, "unit_000000", &unit, Some("/9j/4AAQ")).unwrap();
        assert_eq!(omni_msg["input"]["video_frames"], json!(["/9j/4AAQ"]));

        // no-FC basic mode uses `audio` and `system_prompt` / `use_tts`
        let mut basic = cfg;
        basic.fc_duplex = false;
        let b_init = build_session_init(&basic);
        assert_eq!(b_init["payload"]["fc_duplex"], false);
        assert_eq!(b_init["payload"]["use_tts"], true);
        assert!(b_init["payload"]["system_prompt"].is_string());
        let b_msg = build_input_append(&basic, "unit_000000", &unit, None).unwrap();
        assert!(b_msg["input"].get("audio").is_some());
        assert!(b_msg["input"].get("audio_base64").is_none());
    }

    #[test]
    fn parser_skips_pending_separates_think_and_deduplicates_tool_calls() {
        let mut tracker = ToolCallTracker::default();
        // queue_done is ignored
        assert!(parse_server_event(&json!({"type": "session.queue_done"}), true, &mut tracker).is_empty());

        // think event stays ThinkDelta
        let think_evs = parse_server_event(
            &json!({"type": "response.think.delta", "steps": [{"kind": "text", "text": "思考中"}]}),
            true,
            &mut tracker,
        );
        assert!(matches!(think_evs.as_slice(), [DuplexEvent::ThinkDelta(t)] if t == "思考中"));

        // spoken delta skips pending
        let pcm_b64 = encode_pcm_f32le_b64(&[0.25f32; 4]);
        let spoken = parse_server_event(
            &json!({
                "type": "response.spoken.delta",
                "steps": [{"kind": "pending"}, {"kind": "text", "text": "你好"}, {"kind": "text", "text": "！"}],
                "audio": pcm_b64,
                "sample_rate": 24000
            }),
            true,
            &mut tracker,
        );
        assert_eq!(spoken.len(), 1);
        match &spoken[0] {
            DuplexEvent::SpokenDelta { text, audio_pcm_f32, sample_rate, .. } => {
                assert_eq!(text, "你好！");
                assert_eq!(*sample_rate, 24000);
                assert_eq!(audio_pcm_f32.as_ref().unwrap().len(), 4);
            }
            other => panic!("unexpected: {other:?}"),
        }

        // tool call accepted once, duplicate ignored, parse error never replied
        let tc = json!({
            "type": "response.tool_call.done",
            "tool_call_id": "tc_001",
            "call": {"name": "get_current_time", "arguments": "{}"}
        });
        assert_eq!(parse_server_event(&tc, true, &mut tracker).len(), 1);
        assert!(parse_server_event(&tc, true, &mut tracker).is_empty());
        assert!(tracker.mark_replied("tc_001"));
        assert!(!tracker.mark_replied("tc_001"));

        let bad_tc = json!({
            "type": "response.tool_call.done",
            "tool_call_id": "tc_bad",
            "error": {"code": "parse_error", "message": "bad json"}
        });
        let bad_evs = parse_server_event(&bad_tc, true, &mut tracker);
        assert!(matches!(bad_evs.as_slice(), [DuplexEvent::ToolCallParseError { .. }]));
        assert!(!tracker.mark_replied("tc_bad"));
    }

    #[test]
    fn http_and_close_classifications() {
        for (code, retryable) in [(400, false), (401, false), (402, false), (403, false), (404, false), (429, true), (503, true)] {
            let (msg, r, delay) = classify_http_status(StatusCode::from_u16(code).unwrap(), Some("7"));
            assert_eq!(r, retryable, "{code}: {msg}");
            if code == 429 {
                assert_eq!(delay, Some(Duration::from_secs(7)));
            }
        }
        assert!(!classify_close_reason("client_closed").1);
        assert!(!classify_close_reason("input_mode_error").1);
        assert!(!classify_close_reason("tool_result_error").1);
        assert!(classify_close_reason("timeout").1);
        assert!(classify_close_reason("worker_removed").1);
    }

    #[test]
    fn accumulator_resamples_24k_and_48k_to_exact_16k_units() {
        for rate in [16_000u32, 24_000, 48_000] {
            let mut acc = AudioUnitAccumulator::new(rate);
            let samples: Vec<i16> = (0..rate as usize)
                .map(|i| ((i as f64 * 440.0 * std::f64::consts::TAU / rate as f64).sin() * 12000.0) as i16)
                .collect();
            acc.push_i16(&samples);
            acc.push_i16(&vec![0i16; (rate / 10) as usize]);
            let unit = acc.pop_unit().expect("1s unit produced");
            assert_eq!(unit.len(), UNIT_SAMPLES);
            let rms = (unit.iter().map(|v| v * v).sum::<f32>() / unit.len() as f32).sqrt();
            assert!(rms > 0.2, "rate={rate} rms={rms}");
        }
        let mut empty = AudioUnitAccumulator::new(24_000);
        let silence = empty.take_unit_or_silence();
        assert_eq!(silence.len(), UNIT_SAMPLES);
        assert!(silence.iter().all(|&v| v == 0.0));
    }

    #[test]
    fn barge_in_triggers_only_during_assistant_speech() {
        let mut det = BargeInDetector::default();
        let loud = vec![10_000i16; 960];
        let now = Instant::now();
        assert!(!det.observe(&loud, false, now));
        assert!(!det.observe(&loud, true, now));
        assert!(!det.observe(&loud, true, now));
        assert!(!det.observe(&loud, true, now));
        assert!(det.observe(&loud, true, now));
        // Cooldown prevents spamming interrupts
        assert!(!det.observe(&loud, true, now + Duration::from_millis(100)));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn full_duplex_mock_server_end_to_end_and_reconnect() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen_auth = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_msgs = Arc::new(Mutex::new(Vec::<Value>::new()));
        let auth_clone = seen_auth.clone();
        let msgs_clone = seen_msgs.clone();

        let server = tokio::spawn(async move {
            for conn_idx in 0..2 {
                let (tcp, _) = listener.accept().await.unwrap();
                let auth_inner = auth_clone.clone();
                let mut ws = accept_hdr_async(tcp, move |req: &tokio_tungstenite::tungstenite::handshake::server::Request, resp| {
                    let hdr = req
                        .headers()
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    auth_inner.lock().unwrap().push(hdr);
                    Ok(resp)
                })
                .await
                .unwrap();

                let init_raw = ws.next().await.unwrap().unwrap().into_text().unwrap();
                let init: Value = serde_json::from_str(&init_raw).unwrap();
                msgs_clone.lock().unwrap().push(init);

                // Old server queue_done should be ignored cleanly
                ws.send(Message::text(json!({"type": "session.queue_done"}).to_string())).await.unwrap();
                ws.send(Message::text(json!({"type": "session.created", "session_id": format!("sess_{conn_idx}")}).to_string())).await.unwrap();

                // Wait for first 1-second unit
                let unit_raw = ws.next().await.unwrap().unwrap().into_text().unwrap();
                let unit: Value = serde_json::from_str(&unit_raw).unwrap();
                msgs_clone.lock().unwrap().push(unit);

                if conn_idx == 0 {
                    // Emit tool call, parse error, spoken text + 24kHz audio, then simulate worker_removed disconnect
                    ws.send(Message::text(json!({
                        "type": "response.unit.started",
                        "unit_index": 0,
                        "input_id": "unit_000000",
                        "tool_events": [],
                        "standalone_events": []
                    }).to_string())).await.unwrap();
                    ws.send(Message::text(json!({
                        "type": "response.tool_call.done",
                        "tool_call_id": "tc_time_1",
                        "call": {"name": "get_current_time", "arguments": {}}
                    }).to_string())).await.unwrap();
                    ws.send(Message::text(json!({
                        "type": "response.tool_call.done",
                        "tool_call_id": "tc_err_1",
                        "error": {"code": "parse_error", "message": "bad args"}
                    }).to_string())).await.unwrap();
                    let audio_b64 = encode_pcm_f32le_b64(&vec![0.1f32; 240]);
                    ws.send(Message::text(json!({
                        "type": "response.spoken.delta",
                        "steps": [{"kind": "pending"}, {"kind": "text", "text": "你好，测试成功。"}],
                        "audio": audio_b64,
                        "sample_rate": 24000
                    }).to_string())).await.unwrap();
                    ws.send(Message::text(json!({
                        "type": "response.spoken.end",
                        "reason": "turn_eos",
                        "full_text": "你好，测试成功。"
                    }).to_string())).await.unwrap();
                    ws.send(Message::text(json!({
                        "type": "response.unit.committed",
                        "unit_index": 0
                    }).to_string())).await.unwrap();

                    // Receive tool result
                    let tr_raw = ws.next().await.unwrap().unwrap().into_text().unwrap();
                    msgs_clone.lock().unwrap().push(serde_json::from_str(&tr_raw).unwrap());

                    // Force retryable close
                    ws.send(Message::text(json!({
                        "type": "session.closed",
                        "reason": "worker_removed"
                    }).to_string())).await.unwrap();
                } else {
                    // On reconnect, wait for session.close
                    let _ = ws.next().await;
                    break;
                }
            }
        });

        let cfg = DuplexConfig {
            endpoint: format!("ws://{addr}/v1/realtime"),
            max_reconnects: 2,
            ..Default::default()
        };
        let (audio_tx, audio_rx) = mpsc::unbounded_channel::<Vec<i16>>();
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<DuplexCmd>();
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let events = Arc::new(Mutex::new(Vec::<String>::new()));
        let ev_clone = events.clone();
        let stop_slot = Arc::new(Mutex::new(Some(stop_tx)));
        let stop_clone = stop_slot.clone();
        let sessions = Arc::new(Mutex::new(Vec::<String>::new()));
        let sess_clone = sessions.clone();

        // Feed a little audio (will be zero-padded to 1s unit)
        let _ = audio_tx.send(vec![1000i16; 960]);

        let runner = MiniCpmRunner {
            cfg,
            key: Key::fake("test-minicpm-key"),
        };
        tokio::time::timeout(
            Duration::from_secs(10),
            runner.run(audio_rx, 24_000, cmd_rx, stop_rx, move |ev| match ev {
                DuplexEvent::SessionCreated { session_id, .. } => {
                    ev_clone.lock().unwrap().push(format!("created:{session_id}"));
                    let mut s = sess_clone.lock().unwrap();
                    s.push(session_id);
                    if s.len() == 2
                        && let Some(tx) = stop_clone.lock().unwrap().take()
                    {
                        let _ = tx.send(());
                    }
                }
                DuplexEvent::ToolCall(req) => {
                    ev_clone.lock().unwrap().push(format!("tool:{}", req.tool_call_id));
                    let content = execute_builtin_tool(&req).unwrap_or_else(|| "ok".into());
                    let _ = cmd_tx.send(DuplexCmd::ToolResult {
                        tool_call_id: req.tool_call_id,
                        content,
                    });
                }
                DuplexEvent::ToolCallParseError { tool_call_id, .. } => {
                    ev_clone.lock().unwrap().push(format!("tool_err:{tool_call_id}"));
                }
                DuplexEvent::SpokenDelta { text, audio_pcm_f32, .. } => {
                    ev_clone
                        .lock()
                        .unwrap()
                        .push(format!("delta:{text}:audio={}", audio_pcm_f32.as_ref().map_or(0, Vec::len)));
                }
                DuplexEvent::SpokenEnd { turn_done, .. } => {
                    ev_clone.lock().unwrap().push(format!("end:{turn_done}"));
                }
                DuplexEvent::Reconnecting { attempt, .. } => {
                    ev_clone.lock().unwrap().push(format!("reconnecting:{attempt}"));
                }
                _ => {}
            }),
        )
        .await
        .unwrap();
        server.await.unwrap();

        let auth = seen_auth.lock().unwrap().clone();
        assert_eq!(auth, vec!["Bearer test-minicpm-key", "Bearer test-minicpm-key"]);

        let msgs = seen_msgs.lock().unwrap().clone();
        assert_eq!(msgs[0]["type"], "session.init");
        assert_eq!(msgs[0]["payload"]["fc_duplex"], true);
        assert_eq!(msgs[1]["type"], "input.append");
        let b64 = msgs[1]["input"]["audio_base64"].as_str().unwrap();
        assert_eq!(
            base64::engine::general_purpose::STANDARD.decode(b64).unwrap().len(),
            UNIT_BYTES
        );
        assert_eq!(msgs[2]["type"], "input.tool_result");
        assert_eq!(msgs[2]["tool_call_id"], "tc_time_1");

        let got = events.lock().unwrap().clone();
        assert!(got.contains(&"created:sess_0".to_string()), "{got:?}");
        assert!(got.contains(&"created:sess_1".to_string()), "{got:?}");
        assert!(got.contains(&"tool:tc_time_1".to_string()), "{got:?}");
        assert!(got.contains(&"tool_err:tc_err_1".to_string()), "{got:?}");
        assert!(got.contains(&"delta:你好，测试成功。:audio=240".to_string()), "{got:?}");
        assert!(got.contains(&"end:true".to_string()), "{got:?}");
        assert!(got.iter().any(|s| s.starts_with("reconnecting:")), "{got:?}");
    }

    #[test]
    fn omni_sizes_slices_coords_and_tools() {
        assert_eq!(choose_fixed_omni_size(2560, 1440), (1280, 720));
        assert_eq!(choose_fixed_omni_size(1470, 956), (1106, 720));
        assert_eq!(choose_fixed_omni_size(1080, 2400), (576, 1280));
        assert_eq!(choose_fixed_omni_size(1080, 1920), (720, 1280));
        assert_eq!(choose_fixed_omni_size(640, 360), (640, 360));

        assert_eq!(recommended_max_slice_nums(400, 400), 1);
        assert_eq!(recommended_max_slice_nums(640, 480), 2);
        assert_eq!(recommended_max_slice_nums(1280, 720), 4);
        assert_eq!(recommended_max_slice_nums(576, 1280), 4);

        assert_eq!(norm_to_screen(0.0, 0.0, 0, 0, 1080, 2400), (0, 0));
        assert_eq!(norm_to_screen(1000.0, 1000.0, 0, 0, 1080, 2400), (1079, 2399));
        assert_eq!(norm_to_screen(500.0, 500.0, 100, 200, 1001, 2001), (600, 1200));
        assert_eq!(norm_to_screen(-50.0, 1200.0, 0, 0, 1000, 1000), (0, 999));

        assert!(is_minicpm_model("minicpm-o-5.5"));
        assert!(is_minicpm_model("minicpm-o-5.5-omni"));
        assert!(!is_omni_model("minicpm-o-5.5"));
        assert!(is_omni_model("minicpm-o-5.5-omni"));

        let tools = omni_tools();
        let names: Vec<&str> = tools
            .iter()
            .filter_map(|t| t["function"]["name"].as_str())
            .collect();
        for required in ["click", "long_press", "swipe", "input_text", "press_key", "open_app", "get_current_time", "stop"] {
            assert!(names.contains(&required), "missing {required} in {names:?}");
        }
        assert!(!names.contains(&"run_desktop_task"), "omni mode must not expose GPT bridge");

        let cfg = DuplexConfig::omni(MODELBEST_REALTIME_URL.into(), 1280, 720, None);
        assert_eq!(cfg.mode, DuplexMode::Omni);
        assert_eq!(cfg.max_slice_nums, Some(4));
        assert!(cfg.system_prompt.contains("0 到 1000"));
        assert!(cfg.system_prompt.contains("1280x720"));
        let init = build_session_init(&cfg);
        assert_eq!(init["payload"]["fc_duplex"], true);
        assert_eq!(init["payload"]["max_slice_nums"], 4);

        let mut enc = OmniFrameEncoder::new(70);
        let img = vec![128u8; 640 * 360 * 4];
        let (b64_1, len_1, sz_1) = enc.encode_bgra(&img, 640, 360).unwrap();
        assert!(!b64_1.starts_with("data:") && len_1 > 0);
        assert_eq!(sz_1, (640, 360));
        // Even if a subsequent frame has different source dimensions, encoder locks to first size.
        let big = vec![96u8; 1280 * 720 * 4];
        let (b64_2, len_2, sz_2) = enc.encode_bgra(&big, 1280, 720).unwrap();
        assert!(!b64_2.starts_with("data:") && len_2 > 0);
        assert_eq!(sz_2, (640, 360));
    }

    #[cfg(not(target_os = "android"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "live paid API test against wss://api.modelbest.cn (budget <= 5 min)"]
    async fn live_audio_vs_omni_benchmark() {
        fn read_wav_pcm16(path: &str) -> Vec<i16> {
            let bytes = std::fs::read(path).expect("read wav");
            let mut off = 12usize;
            while off + 8 <= bytes.len() {
                let id = &bytes[off..off + 4];
                let sz = u32::from_le_bytes([bytes[off + 4], bytes[off + 5], bytes[off + 6], bytes[off + 7]]) as usize;
                off += 8;
                if id == b"data" {
                    let end = (off + sz).min(bytes.len());
                    return bytes[off..end]
                        .chunks_exact(2)
                        .map(|c| i16::from_le_bytes([c[0], c[1]]))
                        .collect();
                }
                off += sz + (sz % 2);
            }
            panic!("no data chunk in {path}");
        }

        let key = load_local_key().expect("MINICPM_API_KEY required in ~/.sayhand/minicpm.env");
        let scratch = std::env::var("OMNI_BENCH_DIR")
            .unwrap_or_else(|_| "/Users/aplier/.gemini/antigravity-cli/brain/ffdfb18b-c1d4-4a42-a9b1-8aa08e267e7c/scratch".into());

        // ── Part 1: Audio baseline (~12s) ──────────────────────────────────────
        let q_time = read_wav_pcm16(&format!("{scratch}/q_time.wav"));
        let (a_tx, a_rx) = mpsc::unbounded_channel::<Vec<i16>>();
        let (a_cmd_tx, a_cmd_rx) = mpsc::unbounded_channel::<DuplexCmd>();
        let (a_stop_tx, a_stop_rx) = oneshot::channel::<()>();
        let a_log = Arc::new(Mutex::new(Vec::<String>::new()));
        let a_log_c = a_log.clone();
        let a_connect = Arc::new(Mutex::new(0u64));
        let a_connect_c = a_connect.clone();
        let a_first = Arc::new(Mutex::new(None::<u64>));
        let a_first_c = a_first.clone();
        let a_rtts = Arc::new(Mutex::new(Vec::<u64>::new()));
        let a_rtts_c = a_rtts.clone();
        let a_tools = Arc::new(Mutex::new(Vec::<String>::new()));
        let a_tools_c = a_tools.clone();
        let a_spoken = Arc::new(Mutex::new(String::new()));
        let a_spoken_c = a_spoken.clone();
        let a_started = Arc::new(Mutex::new(false));
        let a_started_c = a_started.clone();

        let a_cfg = DuplexConfig {
            endpoint: MODELBEST_REALTIME_URL.into(),
            fc_duplex: true,
            max_reconnects: 0,
            ..Default::default()
        };
        let a_runner = MiniCpmRunner { cfg: a_cfg, key: key.clone() };
        let a_t0 = Instant::now();
        let a_task = tokio::spawn(a_runner.run(a_rx, INPUT_RATE, a_cmd_rx, a_stop_rx, move |ev| match ev {
            DuplexEvent::SessionCreated { session_id, connect_ms } => {
                *a_connect_c.lock().unwrap() = connect_ms;
                *a_started_c.lock().unwrap() = true;
                a_log_c.lock().unwrap().push(format!("audio session_created sid={session_id} connect_ms={connect_ms}"));
            }
            DuplexEvent::UnitCommitted { unit_index, rtt_ms } => {
                if let Some(ms) = rtt_ms {
                    a_rtts_c.lock().unwrap().push(ms);
                }
                let _ = unit_index;
            }
            DuplexEvent::SpokenDelta { text, first_audio_ms, .. } => {
                if let Some(ms) = first_audio_ms {
                    let mut f = a_first_c.lock().unwrap();
                    if f.is_none() { *f = Some(ms); }
                }
                if !text.is_empty() {
                    a_spoken_c.lock().unwrap().push_str(&text);
                }
            }
            DuplexEvent::ToolCall(req) => {
                a_tools_c.lock().unwrap().push(format!("{}({})", req.name, req.arguments));
                let res = execute_builtin_tool(&req).unwrap_or_else(|| json!({"ok": true}).to_string());
                let _ = a_cmd_tx.send(DuplexCmd::ToolResult { tool_call_id: req.tool_call_id, content: res });
            }
            DuplexEvent::Closed { reason, error } => {
                a_log_c.lock().unwrap().push(format!("audio closed reason={reason} err={error:?}"));
            }
            DuplexEvent::Warning(w) => {
                a_log_c.lock().unwrap().push(format!("audio warn={w}"));
            }
            _ => {}
        }));

        for _ in 0..80 {
            if *a_started.lock().unwrap() { break; }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(*a_started.lock().unwrap(), "audio session failed to start: {:?}", a_log.lock().unwrap());
        let _ = a_tx.send(q_time.clone());
        tokio::time::sleep(Duration::from_secs(12)).await;
        let _ = a_stop_tx.send(());
        let _ = tokio::time::timeout(Duration::from_secs(5), a_task).await;
        let a_dur_s = a_t0.elapsed().as_secs_f64();
        let mut report = String::new();
        use std::fmt::Write as _;
        let _ = writeln!(report, "=== AUDIO BASELINE ===");
        let _ = writeln!(
            report,
            "duration_s={a_dur_s:.2} connect_ms={} first_audio_ms={:?} rtts_ms={:?}",
            *a_connect.lock().unwrap(),
            *a_first.lock().unwrap(),
            *a_rtts.lock().unwrap()
        );
        let _ = writeln!(report, "tools={:?}", *a_tools.lock().unwrap());
        let _ = writeln!(report, "spoken={}", *a_spoken.lock().unwrap());
        for l in a_log.lock().unwrap().iter() {
            let _ = writeln!(report, "  {l}");
        }

        // ── Part 2: Omni direct-control (~42s, well under 5 min cap) ──────────
        let img = image::open(format!("{scratch}/omni_test_screen.png")).expect("open test screen").to_rgba8();
        let (iw, ih) = img.dimensions();
        let mut bgra = Vec::with_capacity((iw * ih * 4) as usize);
        for px in img.pixels() {
            bgra.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
        let mut enc = OmniFrameEncoder::new(72);
        let (frame_b64, frame_bytes, (fw, fh)) = enc.encode_bgra(&bgra, iw, ih).expect("encode omni frame");
        let slices = recommended_max_slice_nums(fw, fh);

        let q_blue = read_wav_pcm16(&format!("{scratch}/q_blue.wav"));
        let q_red = read_wav_pcm16(&format!("{scratch}/q_red.wav"));
        let q_green = read_wav_pcm16(&format!("{scratch}/q_green.wav"));

        let (o_tx, o_rx) = mpsc::unbounded_channel::<Vec<i16>>();
        let (o_cmd_tx, o_cmd_rx) = mpsc::unbounded_channel::<DuplexCmd>();
        let (o_stop_tx, o_stop_rx) = oneshot::channel::<()>();
        let _ = o_cmd_tx.send(DuplexCmd::VideoFrame(frame_b64.clone()));

        let o_log = Arc::new(Mutex::new(Vec::<String>::new()));
        let o_log_c = o_log.clone();
        let o_connect = Arc::new(Mutex::new(0u64));
        let o_connect_c = o_connect.clone();
        let o_first = Arc::new(Mutex::new(None::<u64>));
        let o_first_c = o_first.clone();
        let o_rtts = Arc::new(Mutex::new(Vec::<u64>::new()));
        let o_rtts_c = o_rtts.clone();
        let o_tools = Arc::new(Mutex::new(Vec::<(u64, String, Value)>::new()));
        let o_tools_c = o_tools.clone();
        let o_spoken = Arc::new(Mutex::new(String::new()));
        let o_spoken_c = o_spoken.clone();
        let o_started = Arc::new(Mutex::new(false));
        let o_started_c = o_started.clone();
        let o_t0 = Instant::now();

        let o_cfg = DuplexConfig::omni(MODELBEST_REALTIME_URL.into(), fw, fh, Some(slices));
        let o_runner = MiniCpmRunner { cfg: o_cfg, key };
        let o_task = tokio::spawn(o_runner.run(o_rx, INPUT_RATE, o_cmd_rx, o_stop_rx, move |ev| match ev {
            DuplexEvent::SessionCreated { session_id, connect_ms } => {
                *o_connect_c.lock().unwrap() = connect_ms;
                *o_started_c.lock().unwrap() = true;
                o_log_c.lock().unwrap().push(format!("omni session_created sid={session_id} connect_ms={connect_ms}"));
            }
            DuplexEvent::UnitCommitted { rtt_ms, .. } => {
                if let Some(ms) = rtt_ms {
                    o_rtts_c.lock().unwrap().push(ms);
                }
            }
            DuplexEvent::SpokenDelta { text, first_audio_ms, .. } => {
                if let Some(ms) = first_audio_ms {
                    let mut f = o_first_c.lock().unwrap();
                    if f.is_none() { *f = Some(ms); }
                }
                if !text.is_empty() {
                    o_spoken_c.lock().unwrap().push_str(&text);
                }
            }
            DuplexEvent::ToolCall(req) => {
                let elapsed_ms = o_t0.elapsed().as_millis() as u64;
                o_tools_c.lock().unwrap().push((elapsed_ms, req.name.clone(), req.arguments.clone()));
                let res = execute_builtin_tool(&req).unwrap_or_else(|| {
                    json!({ "ok": true, "action": req.name, "executed": true }).to_string()
                });
                let _ = o_cmd_tx.send(DuplexCmd::ToolResult { tool_call_id: req.tool_call_id, content: res });
            }
            DuplexEvent::ToolCallParseError { tool_call_id, message } => {
                o_log_c.lock().unwrap().push(format!("omni tool_parse_err id={tool_call_id} msg={message}"));
            }
            DuplexEvent::Closed { reason, error } => {
                o_log_c.lock().unwrap().push(format!("omni closed reason={reason} err={error:?}"));
            }
            DuplexEvent::Warning(w) => {
                o_log_c.lock().unwrap().push(format!("omni warn={w}"));
            }
            _ => {}
        }));

        for _ in 0..100 {
            if *o_started.lock().unwrap() { break; }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(*o_started.lock().unwrap(), "omni session failed to start: {:?}", o_log.lock().unwrap());
        tokio::time::sleep(Duration::from_secs(2)).await;
        let _ = o_tx.send(q_blue);
        tokio::time::sleep(Duration::from_secs(10)).await;
        let _ = o_tx.send(q_red);
        tokio::time::sleep(Duration::from_secs(10)).await;
        let _ = o_tx.send(q_green);
        tokio::time::sleep(Duration::from_secs(10)).await;
        let _ = o_tx.send(q_time);
        tokio::time::sleep(Duration::from_secs(10)).await;

        let _ = o_stop_tx.send(());
        let _ = tokio::time::timeout(Duration::from_secs(5), o_task).await;
        let o_dur_s = o_t0.elapsed().as_secs_f64();

        let _ = writeln!(report, "=== OMNI DIRECT TEST ===");
        let _ = writeln!(
            report,
            "frame={}x{} slices={slices} jpeg_bytes={frame_bytes} ({:.1} KB) b64_len={}",
            fw,
            fh,
            frame_bytes as f64 / 1024.0,
            frame_b64.len()
        );
        let _ = writeln!(
            report,
            "duration_s={o_dur_s:.2} est_credits={:.3} connect_ms={} first_audio_ms={:?} rtts_ms={:?}",
            o_dur_s / 60.0 * 0.45,
            *o_connect.lock().unwrap(),
            *o_first.lock().unwrap(),
            *o_rtts.lock().unwrap()
        );
        let _ = writeln!(report, "spoken={}", *o_spoken.lock().unwrap());

        let targets = [
            ("确认(蓝)", (180, 220, 420, 310)),
            ("设置(红)", (840, 480, 1080, 570)),
            ("搜索(绿)", (500, 120, 760, 200)),
        ];
        for (ms, name, args) in o_tools.lock().unwrap().iter() {
            let mut extra = String::new();
            if let (Some(nx), Some(ny)) = (args.get("x").and_then(Value::as_f64), args.get("y").and_then(Value::as_f64)) {
                let (px, py) = norm_to_screen(nx, ny, 0, 0, 1280, 720);
                let mut hit = "MISS";
                let mut best_err = f64::MAX;
                let mut best_name = "";
                for (tname, (x0, y0, x1, y1)) in targets {
                    let cx = (x0 + x1) as f64 / 2.0;
                    let cy = (y0 + y1) as f64 / 2.0;
                    let dist = ((px as f64 - cx).powi(2) + (py as f64 - cy).powi(2)).sqrt();
                    if dist < best_err {
                        best_err = dist;
                        best_name = tname;
                    }
                    if px >= x0 && px <= x1 && py >= y0 && py <= y1 {
                        hit = tname;
                    }
                }
                extra = format!(" -> px=({px},{py}) hit={hit} nearest={best_name} err_px={best_err:.1}");
            }
            let _ = writeln!(report, "  tool @{ms}ms: {name} {args}{extra}");
        }
        for l in o_log.lock().unwrap().iter() {
            let _ = writeln!(report, "  {l}");
        }
        let report_path = format!("{scratch}/omni_bench_result.txt");
        let _ = std::fs::write(&report_path, &report);
        print!("{report}");
    }
}
