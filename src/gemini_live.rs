//! Google Gemini Live API (`BidiGenerateContent`) full-duplex realtime WebSocket client.
//!
//! Shares `crate::minicpm_duplex::{DuplexCmd, DuplexEvent, ToolCallRequest}` so Android's
//! existing omni/hybrid audio playback, barge-in interrupt, screen frame pump, direct
//! accessibility execution, and GPT HD escalation pipeline work unchanged.

use crate::key::Key;
use crate::minicpm_duplex::{DuplexCmd, DuplexEvent, ToolCallRequest};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::{Error as WsError, Message, client::IntoClientRequest, http::StatusCode};

pub const GEMINI_LIVE_WS_URL: &str =
    "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
pub const GEMINI_LIVE_MODEL_DEFAULT: &str = "gemini-2.5-flash-native-audio-preview-12-2025";
pub const GEMINI_LIVE_ID: &str = "gemini-live";
pub const GEMINI_LIVE_HYBRID_ID: &str = "gemini-live-hybrid";
pub const GEMINI_INPUT_RATE: u32 = 16_000;
pub const GEMINI_OUTPUT_RATE: u32 = 24_000;
/// 100ms of 16kHz mono PCM16 per realtime audio chunk.
const AUDIO_CHUNK_SAMPLES: usize = 1_600;
const WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
const WS_SEND_TIMEOUT: Duration = Duration::from_secs(8);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(90);
const MAX_RECONNECTS: u32 = 3;
const SPEECH_PEAK_TH: i32 = 900;
const SPEECH_RMS_TH: f32 = 280.0;
const PREBUF_CHUNKS: usize = 3;
const HANGOVER_CHUNKS: usize = 6;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpeechGateAction {
    Idle,
    SendChunks(Vec<Vec<i16>>),
    EndStream,
}

/// Lightweight local RMS/peak speech gate preventing silence & background noise
/// from triggering Gemini Live native-audio hallucinations, while sending
/// `audioStreamEnd: true` promptly after each utterance ends.
#[derive(Default)]
pub struct SpeechGate {
    speaking: bool,
    quiet_chunks: usize,
    prebuf: VecDeque<Vec<i16>>,
}

impl SpeechGate {
    fn is_loud(chunk: &[i16]) -> bool {
        if chunk.is_empty() {
            return false;
        }
        let mut peak: i32 = 0;
        let mut sum_sq: f64 = 0.0;
        for &s in chunk {
            let v = (s as i32).abs();
            if v > peak {
                peak = v;
            }
            let f = s as f64;
            sum_sq += f * f;
        }
        let rms = (sum_sq / chunk.len() as f64).sqrt() as f32;
        peak >= SPEECH_PEAK_TH || rms >= SPEECH_RMS_TH
    }

    pub fn feed_chunk(&mut self, chunk_16k: &[i16]) -> SpeechGateAction {
        let loud = Self::is_loud(chunk_16k);
        if !self.speaking {
            if loud {
                self.speaking = true;
                self.quiet_chunks = 0;
                let mut out: Vec<Vec<i16>> = self.prebuf.drain(..).collect();
                out.push(chunk_16k.to_vec());
                return SpeechGateAction::SendChunks(out);
            }
            if self.prebuf.len() >= PREBUF_CHUNKS {
                self.prebuf.pop_front();
            }
            self.prebuf.push_back(chunk_16k.to_vec());
            return SpeechGateAction::Idle;
        }
        if loud {
            self.quiet_chunks = 0;
            return SpeechGateAction::SendChunks(vec![chunk_16k.to_vec()]);
        }
        self.quiet_chunks += 1;
        if self.quiet_chunks >= HANGOVER_CHUNKS {
            self.speaking = false;
            self.quiet_chunks = 0;
            self.prebuf.clear();
            return SpeechGateAction::EndStream;
        }
        SpeechGateAction::SendChunks(vec![chunk_16k.to_vec()])
    }
}

pub fn build_audio_stream_end_msg() -> Value {
    json!({"realtimeInput": {"audioStreamEnd": true}})
}

pub fn is_gemini_live_model(model: &str) -> bool {
    let m = model.trim().to_ascii_lowercase();
    m == GEMINI_LIVE_ID
        || m == GEMINI_LIVE_HYBRID_ID
        || m.starts_with("gemini-")
        || m.starts_with("models/gemini-")
}

pub fn is_gemini_hybrid_model(model: &str) -> bool {
    let m = model.trim().to_ascii_lowercase();
    m == GEMINI_LIVE_HYBRID_ID || (is_gemini_live_model(&m) && m.contains("-hybrid"))
}

pub fn resolve_api_model(configured: &str) -> String {
    let m = configured.trim();
    if m.is_empty()
        || m.eq_ignore_ascii_case(GEMINI_LIVE_ID)
        || m.eq_ignore_ascii_case(GEMINI_LIVE_HYBRID_ID)
    {
        return format!("models/{GEMINI_LIVE_MODEL_DEFAULT}");
    }
    if m.starts_with("models/") {
        m.to_string()
    } else {
        format!("models/{m}")
    }
}

pub fn resolve_ws_endpoint(configured_url: &str, api_key: &str) -> String {
    let base = configured_url.trim();
    let endpoint = if base.is_empty()
        || base.eq_ignore_ascii_case(GEMINI_LIVE_WS_URL)
        || !base.to_ascii_lowercase().starts_with("ws")
    {
        GEMINI_LIVE_WS_URL
    } else {
        base
    };
    let sep = if endpoint.contains('?') { '&' } else { '?' };
    let encoded_key = percent_encode_query(api_key.trim());
    format!("{endpoint}{sep}key={encoded_key}")
}

fn percent_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn resample_i16_to_16k(samples: &[i16], src_rate: u32) -> Vec<i16> {
    if samples.is_empty() || src_rate == GEMINI_INPUT_RATE || src_rate == 0 {
        return samples.to_vec();
    }
    let ratio = src_rate as f64 / GEMINI_INPUT_RATE as f64;
    let out_len = ((samples.len() as f64) / ratio).floor().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos.floor() as usize;
        let frac = pos - idx as f64;
        let s0 = samples[idx.min(samples.len() - 1)] as f64;
        let s1 = samples[(idx + 1).min(samples.len() - 1)] as f64;
        let v = (s0 + (s1 - s0) * frac).round().clamp(i16::MIN as f64, i16::MAX as f64);
        out.push(v as i16);
    }
    out
}

fn pcm16_le_b64(samples: &[i16]) -> String {
    let mut bytes = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        bytes.extend_from_slice(&s.to_le_bytes());
    }
    base64::engine::general_purpose::STANDARD.encode(&bytes)
}

fn decode_pcm16_b64_to_f32(b64: &str) -> Option<Vec<f32>> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()?;
    if bytes.len() < 2 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        let s = i16::from_le_bytes([chunk[0], chunk[1]]);
        out.push(s as f32 / 32_768.0);
    }
    Some(out)
}

fn parse_sample_rate_from_mime(mime: &str) -> u32 {
    for part in mime.split(';') {
        let p = part.trim();
        if let Some(val) = p.strip_prefix("rate=")
            && let Ok(r) = val.trim().parse::<u32>()
            && r > 0
        {
            return r;
        }
    }
    GEMINI_OUTPUT_RATE
}

#[derive(Clone, Debug)]
pub struct GeminiLiveConfig {
    pub endpoint_base: String,
    pub model: String,
    pub hybrid: bool,
    pub voice_name: String,
    pub screen_w: u32,
    pub screen_h: u32,
}

impl Default for GeminiLiveConfig {
    fn default() -> Self {
        Self {
            endpoint_base: GEMINI_LIVE_WS_URL.into(),
            model: GEMINI_LIVE_MODEL_DEFAULT.into(),
            hybrid: false,
            voice_name: "Aoede".into(),
            screen_w: 1080,
            screen_h: 2400,
        }
    }
}

pub fn build_setup_message(cfg: &GeminiLiveConfig) -> Value {
    let model = resolve_api_model(&cfg.model);
    let voice_name = if cfg.voice_name.trim().is_empty() {
        "Aoede"
    } else {
        cfg.voice_name.trim()
    };

    let mut sys_text = format!(
        "你是 SayHand 安卓静默执行助手（Skydive 风格，当前屏幕 {}x{}）。你会持续收到用户的麦克风语音和实时屏幕画面。\n\
\n\
核心原则（全程静默干活，不要说话）：\n\
1. 严禁语音播报、严禁说 \"Let me check\" 或任何英文/中文口癖、严禁口述操作步骤！\n\
2. 仅当用户提出需要答案的问题（如查剩余存储/电量/页面信息）、需要确认高危操作、或确实无法完成时，才调用 reply_text(message) 在屏幕上显示 1 句简短中文答案。\n\
3. 普通执行指令（打开应用、打开网址、搜索、点击、滑动、返回）全程静默调用工具，绝对不要调用 reply_text，也不要发声。\n\
\n\
工具路由规则：\n\
1. 打开或切换任何应用**必须**直接调用 open_app(name)（禁止回桌面找图标，禁止乱点当前页面元素）。\n\
2. 打开网址（如百度首页 https://www.baidu.com）直接调用 open_url(url)；浏览器直接搜索直接调用 browser_search(query)（禁止先在 Google 里搜“百度首页”）。\n\
3. 回答“内存/存储还剩多少”等问题时，必须区分「存储空间剩余量（总量减已用）」与「运行内存总量」，准确回答用户问的剩余数值。\n\
4. 涉及付款、转账、永久删除、注销、卸载、发送不可撤回消息时，禁止直接点击，必须调用 reply_text 请用户手动确认。",
        cfg.screen_w.max(1),
        cfg.screen_h.max(1),
    );
    if cfg.hybrid {
        sys_text.push_str(
            "\n5. 混合模式（最优先）：任何多步操作、跨页面操作、密集中文列表点击、或页面内搜索提交（例如“打开某应用然后搜索某词并打开”），立刻调用 escalate_to_gpt(task, reason=\"complex_plan\") 把完整任务一次性交给高精度 GPT 执行，不要自己反复试错乱点！",
        );
    }

    let mut decls = vec![
        json!({
            "name": "reply_text",
            "description": "仅在回答用户提问、请求高危操作确认、或无法完成时，在屏幕上显示 1 句简短中文文字答案。普通执行动作绝对不要调用。",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "message": {"type": "STRING", "description": "简短中文答案或确认提示"}
                },
                "required": ["message"]
            }
        }),
        json!({
            "name": "open_url",
            "description": "直接在浏览器中打开指定网址（如 https://www.baidu.com），比搜索更快更准",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "url": {"type": "STRING", "description": "完整 URL 或域名"},
                    "browser": {"type": "STRING", "description": "可选：浏览器名称，如 Chrome / 浏览器"}
                },
                "required": ["url"]
            }
        }),
        json!({
            "name": "browser_search",
            "description": "直接在浏览器中搜索关键词（一步到位打开搜索结果页）",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "query": {"type": "STRING", "description": "搜索关键词"},
                    "browser": {"type": "STRING", "description": "可选：浏览器名称，如 Chrome / 浏览器"}
                },
                "required": ["query"]
            }
        }),
        json!({
            "name": "open_app",
            "description": "直接按应用名称打开手机已安装的 App（如 浏览器、微信、设置、淘宝、美团）",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "name": {"type": "STRING", "description": "要打开的应用名称"},
                    "reason": {"type": "STRING", "description": "简短说明原因"}
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "click",
            "description": "点击当前屏幕归一化坐标 (x, y)，范围 0~1000",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "x": {"type": "NUMBER", "description": "归一化 X 坐标 0~1000"},
                    "y": {"type": "NUMBER", "description": "归一化 Y 坐标 0~1000"},
                    "confidence": {"type": "NUMBER", "description": "定位置信度 0~1"},
                    "reason": {"type": "STRING", "description": "简短说明点击目标"}
                },
                "required": ["x", "y"]
            }
        }),
        json!({
            "name": "long_press",
            "description": "长按当前屏幕归一化坐标 (x, y)，范围 0~1000",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "x": {"type": "NUMBER"},
                    "y": {"type": "NUMBER"},
                    "duration_ms": {"type": "NUMBER"},
                    "confidence": {"type": "NUMBER"},
                    "reason": {"type": "STRING"}
                },
                "required": ["x", "y"]
            }
        }),
        json!({
            "name": "swipe",
            "description": "从 (x1, y1) 滑动到 (x2, y2)，坐标范围 0~1000",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "x1": {"type": "NUMBER"},
                    "y1": {"type": "NUMBER"},
                    "x2": {"type": "NUMBER"},
                    "y2": {"type": "NUMBER"},
                    "duration_ms": {"type": "NUMBER"},
                    "reason": {"type": "STRING"}
                },
                "required": ["x1", "y1", "x2", "y2"]
            }
        }),
        json!({
            "name": "input_text",
            "description": "向当前焦点或指定归一化坐标 (x, y) 的输入框填入文字",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "text": {"type": "STRING"},
                    "x": {"type": "NUMBER"},
                    "y": {"type": "NUMBER"},
                    "reason": {"type": "STRING"}
                },
                "required": ["text"]
            }
        }),
        json!({
            "name": "press_key",
            "description": "按系统导航键或回车键：back / home / recents / enter",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "key": {"type": "STRING", "description": "back | home | recents | enter"},
                    "reason": {"type": "STRING"}
                },
                "required": ["key"]
            }
        }),
        json!({
            "name": "stop",
            "description": "立即停止当前正在执行的任务或操作",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "reason": {"type": "STRING"}
                }
            }
        }),
    ];

    if cfg.hybrid {
        decls.push(json!({
            "name": "escalate_to_gpt",
            "description": "将密集/小目标点击、无响应重试或复杂多步规划升级给 GPT 高清视觉模型精确完成",
            "parameters": {
                "type": "OBJECT",
                "properties": {
                    "task": {"type": "STRING", "description": "要交给 GPT 完成的具体子任务"},
                    "reason": {"type": "STRING", "description": "升级原因：small_target | dense_ui | no_change | complex_plan | self_request"},
                    "context": {"type": "STRING", "description": "当前画面与已尝试动作摘要"},
                    "x": {"type": "NUMBER", "description": "可选：候选目标归一化 X (0~1000)"},
                    "y": {"type": "NUMBER", "description": "可选：候选目标归一化 Y (0~1000)"},
                    "plan_only": {"type": "BOOLEAN", "description": "仅规划建议不直接点击"}
                },
                "required": ["task", "reason"]
            }
        }));
    }

    json!({
        "setup": {
            "model": model,
            "generationConfig": {
                "responseModalities": ["AUDIO"],
                "thinkingConfig": {
                    "thinkingBudget": 0
                },
                "speechConfig": {
                    "voiceConfig": {
                        "prebuiltVoiceConfig": {
                            "voiceName": voice_name
                        }
                    }
                }
            },
            "inputAudioTranscription": {},
            "outputAudioTranscription": {},
            "systemInstruction": {
                "parts": [{"text": sys_text}]
            },
            "tools": [{"functionDeclarations": decls}]
        }
    })
}

pub fn build_audio_chunk_msg(samples_16k: &[i16]) -> Value {
    json!({
        "realtimeInput": {
            "mediaChunks": [{
                "mimeType": "audio/pcm;rate=16000",
                "data": pcm16_le_b64(samples_16k)
            }]
        }
    })
}

pub fn build_video_frame_msg(jpeg_b64: &str) -> Value {
    let raw = jpeg_b64
        .trim()
        .strip_prefix("data:image/jpeg;base64,")
        .or_else(|| jpeg_b64.trim().strip_prefix("data:image/png;base64,"))
        .unwrap_or_else(|| jpeg_b64.trim());
    json!({
        "realtimeInput": {
            "mediaChunks": [{
                "mimeType": "image/jpeg",
                "data": raw
            }]
        }
    })
}

pub fn build_tool_response_msg(id: &str, name: &str, content: &str) -> Value {
    let resp_obj = match serde_json::from_str::<Value>(content) {
        Ok(Value::Object(map)) => Value::Object(map),
        Ok(other) => json!({"result": other}),
        Err(_) => json!({"result": content}),
    };
    json!({
        "toolResponse": {
            "functionResponses": [{
                "id": id,
                "name": name,
                "response": resp_obj
            }]
        }
    })
}

pub fn build_standalone_event_msg(content: &str) -> Value {
    json!({
        "clientContent": {
            "turns": [{
                "role": "user",
                "parts": [{"text": content}]
            }],
            "turnComplete": true
        }
    })
}

/// Parses a single incoming `BidiGenerateContent` JSON message into zero or more `DuplexEvent`s.
pub fn parse_server_message(
    msg: &Value,
    pending_call_names: &mut HashMap<String, String>,
    connect_ms: u64,
    first_audio_ms: Option<u64>,
) -> Vec<DuplexEvent> {
    let mut events = Vec::new();
    if msg.get("setupComplete").is_some() {
        events.push(DuplexEvent::SessionCreated {
            session_id: "gemini-live".into(),
            connect_ms,
        });
    }

    if let Some(sc) = msg.get("serverContent") {
        if sc.get("interrupted").and_then(Value::as_bool) == Some(true) {
            events.push(DuplexEvent::Interrupt);
        }
        if let Some(txt) = sc
            .get("outputTranscription")
            .and_then(|o| o.get("text"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            events.push(DuplexEvent::SpokenDelta {
                text: txt.to_string(),
                audio_pcm_f32: None,
                sample_rate: GEMINI_OUTPUT_RATE,
                first_audio_ms: None,
            });
        }
        if let Some(parts) = sc
            .get("modelTurn")
            .and_then(|m| m.get("parts"))
            .and_then(Value::as_array)
        {
            let mut sent_first = false;
            for part in parts {
                if let Some(inline) = part.get("inlineData") {
                    let mime = inline.get("mimeType").and_then(Value::as_str).unwrap_or("");
                    if mime.to_ascii_lowercase().starts_with("audio/pcm")
                        && let Some(b64) = inline.get("data").and_then(Value::as_str)
                        && let Some(pcm) = decode_pcm16_b64_to_f32(b64)
                    {
                        let sr = parse_sample_rate_from_mime(mime);
                        events.push(DuplexEvent::SpokenDelta {
                            text: String::new(),
                            audio_pcm_f32: Some(pcm),
                            sample_rate: sr,
                            first_audio_ms: if sent_first { None } else { sent_first = true; first_audio_ms },
                        });
                    }
                }
            }
        }
        if sc.get("turnComplete").and_then(Value::as_bool) == Some(true) {
            events.push(DuplexEvent::SpokenEnd {
                reason: "turn_complete".into(),
                full_text: None,
                turn_done: true,
            });
        }
    }

    if let Some(calls) = msg
        .get("toolCall")
        .and_then(|t| t.get("functionCalls"))
        .and_then(Value::as_array)
    {
        for call in calls {
            let name = call
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if name.is_empty() {
                continue;
            }
            let id = call
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(String::from)
                .unwrap_or_else(|| format!("gemini-call-{}", pending_call_names.len() + 1));
            let args = call.get("args").cloned().unwrap_or_else(|| json!({}));
            pending_call_names.insert(id.clone(), name.clone());
            events.push(DuplexEvent::ToolCall(ToolCallRequest {
                tool_call_id: id,
                name,
                arguments: args,
            }));
        }
    }

    if let Some(ids) = msg
        .get("toolCallCancellation")
        .and_then(|t| t.get("ids"))
        .and_then(Value::as_array)
    {
        for id in ids {
            if let Some(s) = id.as_str() {
                pending_call_names.remove(s);
            }
        }
    }

    events
}

fn redact_gemini_error(msg: &str, key: &Key) -> String {
    let mut out = key.redact(msg);
    if let Some(pos) = out.find("key=") {
        let rest = &out[pos + 4..];
        let end = rest
            .find(|c: char| c == '&' || c.is_whitespace() || c == ')' || c == ']')
            .unwrap_or(rest.len());
        out.replace_range(pos + 4..pos + 4 + end, "[key]");
    }
    out
}

fn format_ws_error(err: &WsError, key: &Key) -> (String, bool) {
    match err {
        WsError::Http(resp) => {
            let st = resp.status();
            let retryable = !matches!(
                st,
                StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
            );
            let msg = match st {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                    format!("Gemini Live 鉴权失败（HTTP {}），请检查 Gemini API Key 是否有效或区域是否支持", st.as_u16())
                }
                StatusCode::BAD_REQUEST => {
                    format!("Gemini Live 请求参数错误（HTTP {}），请检查模型名", st.as_u16())
                }
                _ => format!("Gemini Live 连接失败（HTTP {}）", st.as_u16()),
            };
            (msg, retryable)
        }
        other => (
            redact_gemini_error(&format!("Gemini Live 连接异常: {other}"), key),
            true,
        ),
    }
}

async fn ws_send_timeout(
    ws: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    msg: Message,
) -> Result<(), String> {
    match tokio::time::timeout(WS_SEND_TIMEOUT, ws.send(msg)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err(format!("WebSocket 发送超时（{}s）", WS_SEND_TIMEOUT.as_secs())),
    }
}

pub struct GeminiLiveRunner {
    pub cfg: GeminiLiveConfig,
    pub key: Key,
}

enum SessionOutcome {
    ClientStopped,
    Fatal { reason: String, message: String },
    Retryable { reason: String, message: String, had_ready: bool },
}

impl GeminiLiveRunner {
    pub async fn run(
        self,
        mut audio_rx: mpsc::UnboundedReceiver<Vec<i16>>,
        in_rate: u32,
        mut cmd_rx: mpsc::UnboundedReceiver<DuplexCmd>,
        mut stop_rx: oneshot::Receiver<()>,
        on_event: impl Fn(DuplexEvent) + Send + Sync,
    ) {
        let mut attempt: u32 = 0;
        let mut audio_buf: Vec<i16> = Vec::with_capacity(AUDIO_CHUNK_SAMPLES * 2);

        loop {
            let outcome = self
                .run_once(
                    &mut audio_rx,
                    in_rate,
                    &mut audio_buf,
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
                    had_ready,
                } => {
                    if had_ready {
                        attempt = 0;
                    }
                    attempt += 1;
                    if attempt > MAX_RECONNECTS {
                        on_event(DuplexEvent::Closed {
                            reason,
                            error: Some(format!("{message}（已重试 {MAX_RECONNECTS} 次，放弃重连）")),
                        });
                        return;
                    }
                    let delay = Duration::from_secs(1u64 << (attempt - 1).min(3));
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
        in_rate: u32,
        audio_buf: &mut Vec<i16>,
        cmd_rx: &mut mpsc::UnboundedReceiver<DuplexCmd>,
        stop_rx: &mut oneshot::Receiver<()>,
        on_event: &(impl Fn(DuplexEvent) + Send + Sync),
    ) -> SessionOutcome {
        let raw_bearer = self.key.bearer();
        let api_key = raw_bearer
            .to_str()
            .ok()
            .and_then(|s| s.strip_prefix("Bearer "))
            .unwrap_or("");
        let ws_url = resolve_ws_endpoint(&self.cfg.endpoint_base, api_key);
        let req = match ws_url.into_client_request() {
            Ok(r) => r,
            Err(e) => {
                return SessionOutcome::Fatal {
                    reason: "invalid_url".into(),
                    message: redact_gemini_error(&format!("Gemini Live URL 无效: {e}"), &self.key),
                };
            }
        };

        let t_connect = Instant::now();
        let ws_res = tokio::select! {
            r = tokio::time::timeout(WS_CONNECT_TIMEOUT, tokio_tungstenite::connect_async(req)) => r,
            _ = &mut *stop_rx => return SessionOutcome::ClientStopped,
        };
        let mut ws = match ws_res {
            Ok(Ok((stream, _))) => stream,
            Ok(Err(ws_err)) => {
                let (msg, retryable) = format_ws_error(&ws_err, &self.key);
                return if retryable {
                    SessionOutcome::Retryable {
                        reason: "handshake_failed".into(),
                        message: msg,
                        had_ready: false,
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
                    message: "连接 Gemini Live 超时（12s）".into(),
                    had_ready: false,
                };
            }
        };

        let setup_msg = build_setup_message(&self.cfg);
        if let Err(e) = ws_send_timeout(&mut ws, Message::text(setup_msg.to_string())).await {
            return SessionOutcome::Retryable {
                reason: "setup_send_failed".into(),
                message: redact_gemini_error(&format!("发送 Gemini setup 失败: {e}"), &self.key),
                had_ready: false,
            };
        }

        let mut ready = false;
        let mut pending_call_names: HashMap<String, String> = HashMap::new();
        let mut speech_gate = SpeechGate::default();
        let mut last_jpeg: Option<String> = None;
        let mut last_client_tx = Instant::now();
        let mut last_turn_end_or_tx = Instant::now();
        let mut first_audio_sent = false;
        let mut audio_open = true;
        let mut cmd_open = true;
        let mut keepalive = tokio::time::interval(Duration::from_secs(15));
        keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                _ = &mut *stop_rx => {
                    let _ = ws.close(None).await;
                    return SessionOutcome::ClientStopped;
                }
                _ = keepalive.tick() => {
                    // Gemini BidiGenerateContent closes idle sessions after 120s without app-layer input.
                    // Refresh with the last screen frame (preferred) or a tiny silent pulse + audioStreamEnd
                    // so keepalive never triggers hallucinated speech.
                    if ready && last_client_tx.elapsed() >= KEEPALIVE_INTERVAL {
                        let send_res = if let Some(ref b64) = last_jpeg {
                            let msg = build_video_frame_msg(b64);
                            ws_send_timeout(&mut ws, Message::text(msg.to_string())).await
                        } else {
                            let silence = [0i16; 320];
                            let msg = build_audio_chunk_msg(&silence);
                            match ws_send_timeout(&mut ws, Message::text(msg.to_string())).await {
                                Ok(()) => {
                                    let end_msg = build_audio_stream_end_msg();
                                    ws_send_timeout(&mut ws, Message::text(end_msg.to_string())).await
                                }
                                Err(e) => Err(e),
                            }
                        };
                        if let Err(e) = send_res {
                            return SessionOutcome::Retryable {
                                reason: "keepalive_failed".into(),
                                message: redact_gemini_error(&e, &self.key),
                                had_ready: ready,
                            };
                        }
                        last_client_tx = Instant::now();
                    }
                }
                maybe_audio = audio_rx.recv(), if audio_open => {
                    match maybe_audio {
                        Some(samples) => {
                            let rs = resample_i16_to_16k(&samples, in_rate);
                            audio_buf.extend_from_slice(&rs);
                            if ready && audio_buf.len() >= AUDIO_CHUNK_SAMPLES {
                                while audio_buf.len() >= AUDIO_CHUNK_SAMPLES {
                                    let chunk: Vec<i16> = audio_buf.drain(..AUDIO_CHUNK_SAMPLES).collect();
                                    match speech_gate.feed_chunk(&chunk) {
                                        SpeechGateAction::Idle => {}
                                        SpeechGateAction::SendChunks(chunks) => {
                                            for c in chunks {
                                                let msg = build_audio_chunk_msg(&c);
                                                if let Err(e) = ws_send_timeout(&mut ws, Message::text(msg.to_string())).await {
                                                    return SessionOutcome::Retryable {
                                                        reason: "audio_send_failed".into(),
                                                        message: redact_gemini_error(&e, &self.key),
                                                        had_ready: ready,
                                                    };
                                                }
                                            }
                                            last_client_tx = Instant::now();
                                            last_turn_end_or_tx = Instant::now();
                                        }
                                        SpeechGateAction::EndStream => {
                                            let end_msg = build_audio_stream_end_msg();
                                            if let Err(e) = ws_send_timeout(&mut ws, Message::text(end_msg.to_string())).await {
                                                return SessionOutcome::Retryable {
                                                    reason: "audio_end_failed".into(),
                                                    message: redact_gemini_error(&e, &self.key),
                                                    had_ready: ready,
                                                };
                                            }
                                            last_client_tx = Instant::now();
                                        }
                                    }
                                }
                            } else if audio_buf.len() > GEMINI_INPUT_RATE as usize * 3 {
                                // Cap pre-setup buffer so reconnects never stall with stale audio.
                                let drop_n = audio_buf.len() - AUDIO_CHUNK_SAMPLES;
                                audio_buf.drain(..drop_n);
                            }
                        }
                        None => {
                            audio_open = false;
                        }
                    }
                }
                maybe_cmd = cmd_rx.recv(), if cmd_open && ready => {
                    match maybe_cmd {
                        Some(DuplexCmd::VideoFrame(b64)) => {
                            last_jpeg = Some(b64.clone());
                            let msg = build_video_frame_msg(&b64);
                            if let Err(e) = ws_send_timeout(&mut ws, Message::text(msg.to_string())).await {
                                return SessionOutcome::Retryable {
                                    reason: "video_send_failed".into(),
                                    message: redact_gemini_error(&e, &self.key),
                                    had_ready: ready,
                                };
                            }
                            last_client_tx = Instant::now();
                        }
                        Some(DuplexCmd::ToolResult { tool_call_id, content }) => {
                            let fn_name = pending_call_names
                                .remove(&tool_call_id)
                                .unwrap_or_else(|| "tool".into());
                            let msg = build_tool_response_msg(&tool_call_id, &fn_name, &content);
                            if let Err(e) = ws_send_timeout(&mut ws, Message::text(msg.to_string())).await {
                                return SessionOutcome::Retryable {
                                    reason: "tool_response_failed".into(),
                                    message: redact_gemini_error(&e, &self.key),
                                    had_ready: ready,
                                };
                            }
                            last_client_tx = Instant::now();
                        }
                        Some(DuplexCmd::StandaloneEvent { content, .. }) => {
                            let msg = build_standalone_event_msg(&content);
                            if let Err(e) = ws_send_timeout(&mut ws, Message::text(msg.to_string())).await {
                                return SessionOutcome::Retryable {
                                    reason: "standalone_send_failed".into(),
                                    message: redact_gemini_error(&e, &self.key),
                                    had_ready: ready,
                                };
                            }
                            last_client_tx = Instant::now();
                        }
                        None => {
                            cmd_open = false;
                        }
                    }
                }
                incoming = ws.next() => {
                    match incoming {
                        Some(Ok(Message::Text(txt))) => {
                            if let Ok(val) = serde_json::from_str::<Value>(&txt) {
                                if let Some(err) = val.get("error") {
                                    let msg = err.get("message")
                                        .and_then(Value::as_str)
                                        .unwrap_or("Gemini Live 服务端错误");
                                    return SessionOutcome::Fatal {
                                        reason: "server_error".into(),
                                        message: redact_gemini_error(msg, &self.key),
                                    };
                                }
                                let first_ms = if !first_audio_sent {
                                    Some(last_turn_end_or_tx.elapsed().as_millis() as u64)
                                } else {
                                    None
                                };
                                let evs = parse_server_message(
                                    &val,
                                    &mut pending_call_names,
                                    t_connect.elapsed().as_millis() as u64,
                                    first_ms,
                                );
                                for ev in evs {
                                    match &ev {
                                        DuplexEvent::SessionCreated { .. } => {
                                            ready = true;
                                            last_client_tx = Instant::now();
                                        }
                                        DuplexEvent::SpokenDelta { audio_pcm_f32: Some(_), .. } => {
                                            first_audio_sent = true;
                                        }
                                        DuplexEvent::SpokenEnd { turn_done: true, .. }
                                        | DuplexEvent::Interrupt => {
                                            first_audio_sent = false;
                                            last_turn_end_or_tx = Instant::now();
                                        }
                                        _ => {}
                                    }
                                    on_event(ev);
                                }
                            }
                        }
                        Some(Ok(Message::Binary(bin))) => {
                            if let Ok(val) = serde_json::from_slice::<Value>(&bin) {
                                let evs = parse_server_message(
                                    &val,
                                    &mut pending_call_names,
                                    t_connect.elapsed().as_millis() as u64,
                                    if first_audio_sent { None } else { Some(last_turn_end_or_tx.elapsed().as_millis() as u64) },
                                );
                                for ev in evs {
                                    if matches!(&ev, DuplexEvent::SessionCreated { .. }) {
                                        ready = true;
                                        last_client_tx = Instant::now();
                                    }
                                    on_event(ev);
                                }
                            }
                        }
                        Some(Ok(Message::Close(frame))) => {
                            let reason_str = frame
                                .as_ref()
                                .map(|f| format!("{} {}", f.code, f.reason))
                                .unwrap_or_else(|| "closed".into());
                            let fatal = frame.as_ref().is_some_and(|f| {
                                let code = u16::from(f.code);
                                code == 1007 || (code == 1008 && f.reason.to_ascii_lowercase().contains("api key"))
                            });
                            let safe = redact_gemini_error(&format!("Gemini Live 连接关闭: {reason_str}"), &self.key);
                            return if fatal {
                                SessionOutcome::Fatal {
                                    reason: "ws_closed_fatal".into(),
                                    message: safe,
                                }
                            } else {
                                SessionOutcome::Retryable {
                                    reason: "ws_closed".into(),
                                    message: safe,
                                    had_ready: ready,
                                }
                            };
                        }
                        Some(Ok(_)) => {}
                        Some(Err(e)) => {
                            return SessionOutcome::Retryable {
                                reason: "ws_read_error".into(),
                                message: redact_gemini_error(&format!("Gemini Live 读取异常: {e}"), &self.key),
                                had_ready: ready,
                            };
                        }
                        None => {
                            return SessionOutcome::Retryable {
                                reason: "ws_eof".into(),
                                message: "Gemini Live 连接被对端断开".into(),
                                had_ready: ready,
                            };
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_and_endpoint_helpers_work_and_redact_key() {
        assert!(is_gemini_live_model("gemini-live"));
        assert!(is_gemini_live_model("gemini-live-hybrid"));
        assert!(is_gemini_live_model("gemini-2.5-flash-native-audio-preview-12-2025"));
        assert!(is_gemini_live_model("models/gemini-2.5-flash-native-audio-preview-12-2025"));
        assert!(!is_gemini_live_model("minicpm-o-5.5"));

        assert!(is_gemini_hybrid_model("gemini-live-hybrid"));
        assert!(!is_gemini_hybrid_model("gemini-live"));

        assert_eq!(
            resolve_api_model("gemini-live"),
            format!("models/{GEMINI_LIVE_MODEL_DEFAULT}")
        );
        assert_eq!(
            resolve_api_model("gemini-live-hybrid"),
            format!("models/{GEMINI_LIVE_MODEL_DEFAULT}")
        );
        assert_eq!(
            resolve_api_model("models/custom-gemini-live"),
            "models/custom-gemini-live"
        );

        let ep = resolve_ws_endpoint("", "AIzaSECRET+123");
        assert!(ep.starts_with(GEMINI_LIVE_WS_URL));
        assert!(ep.contains("?key=AIzaSECRET%2B123"));

        let k = Key::from("gemini_key", "AIzaSECRET+123").unwrap();
        let red = redact_gemini_error(&format!("failed connecting to {ep}"), &k);
        assert!(!red.contains("AIzaSECRET"));
        assert!(red.contains("key=[key]"));
    }

    #[test]
    fn setup_message_includes_upper_case_tools_and_hybrid_escalation() {
        let std_msg = build_setup_message(&GeminiLiveConfig {
            hybrid: false,
            ..Default::default()
        });
        assert_eq!(std_msg["setup"]["generationConfig"]["responseModalities"], json!(["AUDIO"]));
        assert_eq!(std_msg["setup"]["generationConfig"]["thinkingConfig"]["thinkingBudget"], json!(0));
        let std_decls = std_msg["setup"]["tools"][0]["functionDeclarations"].as_array().unwrap();
        assert!(std_decls.iter().any(|d| d["name"] == "open_app"));
        assert!(std_decls.iter().any(|d| d["name"] == "click"));
        assert!(std_decls.iter().any(|d| d["name"] == "reply_text"));
        assert!(std_decls.iter().any(|d| d["name"] == "open_url"));
        assert!(std_decls.iter().any(|d| d["name"] == "browser_search"));
        assert!(!std_decls.iter().any(|d| d["name"] == "escalate_to_gpt"));
        assert_eq!(std_decls[0]["parameters"]["type"], "OBJECT");

        let hyb_msg = build_setup_message(&GeminiLiveConfig {
            hybrid: true,
            ..Default::default()
        });
        let hyb_decls = hyb_msg["setup"]["tools"][0]["functionDeclarations"].as_array().unwrap();
        assert!(hyb_decls.iter().any(|d| d["name"] == "escalate_to_gpt"));
    }

    #[test]
    fn speech_gate_prebuffers_speech_and_emits_audio_stream_end() {
        let mut gate = SpeechGate::default();
        let quiet = vec![10i16; AUDIO_CHUNK_SAMPLES];
        let loud = vec![2000i16; AUDIO_CHUNK_SAMPLES];

        // Quiet frames stay Idle and pre-buffer up to PREBUF_CHUNKS
        for _ in 0..5 {
            assert_eq!(gate.feed_chunk(&quiet), SpeechGateAction::Idle);
        }

        // First loud frame flushes PREBUF_CHUNKS + current chunk = 4 chunks
        match gate.feed_chunk(&loud) {
            SpeechGateAction::SendChunks(chunks) => assert_eq!(chunks.len(), PREBUF_CHUNKS + 1),
            other => panic!("expected SendChunks, got {other:?}"),
        }

        // Hangover quiet chunks 1..5 continue sending
        for i in 1..HANGOVER_CHUNKS {
            match gate.feed_chunk(&quiet) {
                SpeechGateAction::SendChunks(chunks) => assert_eq!(chunks.len(), 1, "hangover {i}"),
                other => panic!("expected SendChunks on hangover {i}, got {other:?}"),
            }
        }
        // Final hangover chunk emits EndStream once
        assert_eq!(gate.feed_chunk(&quiet), SpeechGateAction::EndStream);
        // Subsequent quiet stays Idle
        assert_eq!(gate.feed_chunk(&quiet), SpeechGateAction::Idle);
        assert_eq!(build_audio_stream_end_msg(), json!({"realtimeInput": {"audioStreamEnd": true}}));
    }

    #[test]
    fn resample_24k_to_16k_and_parse_server_messages() {
        let src_24k: Vec<i16> = (0..2400).map(|i| ((i as f64 / 24.0).sin() * 10000.0) as i16).collect();
        let dst_16k = resample_i16_to_16k(&src_24k, 24_000);
        assert_eq!(dst_16k.len(), 1600);
        assert_eq!(resample_i16_to_16k(&dst_16k, 16_000).len(), 1600);

        let mut pending = HashMap::new();
        let setup_evs = parse_server_message(&json!({"setupComplete": {}}), &mut pending, 210, None);
        assert!(matches!(setup_evs.first(), Some(DuplexEvent::SessionCreated { connect_ms: 210, .. })));

        let pcm_b64 = pcm16_le_b64(&[0, 16384, -16384]);
        let content_msg = json!({
            "serverContent": {
                "outputTranscription": {"text": "好的"},
                "modelTurn": {
                    "parts": [{
                        "inlineData": {"mimeType": "audio/pcm;rate=24000", "data": pcm_b64}
                    }]
                },
                "interrupted": true,
                "turnComplete": true
            }
        });
        let evs = parse_server_message(&content_msg, &mut pending, 0, Some(320));
        assert!(evs.iter().any(|e| matches!(e, DuplexEvent::Interrupt)));
        assert!(evs.iter().any(|e| matches!(e, DuplexEvent::SpokenDelta { text, .. } if text == "好的")));
        assert!(evs.iter().any(|e| matches!(e, DuplexEvent::SpokenDelta { audio_pcm_f32: Some(p), sample_rate: 24000, first_audio_ms: Some(320), .. } if p.len() == 3 && (p[1] - 0.5).abs() < 0.01)));
        assert!(evs.iter().any(|e| matches!(e, DuplexEvent::SpokenEnd { turn_done: true, .. })));

        let call_msg = json!({
            "toolCall": {
                "functionCalls": [{
                    "id": "fc-1",
                    "name": "open_app",
                    "args": {"name": "微信"}
                }]
            }
        });
        let call_evs = parse_server_message(&call_msg, &mut pending, 0, None);
        assert_eq!(call_evs.len(), 1);
        assert_eq!(pending.get("fc-1").map(String::as_str), Some("open_app"));
        let tr = build_tool_response_msg("fc-1", "open_app", r#"{"ok":true}"#);
        assert_eq!(tr["toolResponse"]["functionResponses"][0]["id"], "fc-1");
        assert_eq!(tr["toolResponse"]["functionResponses"][0]["response"]["ok"], true);

        let cancel_msg = json!({"toolCallCancellation": {"ids": ["fc-1"]}});
        let _ = parse_server_message(&cancel_msg, &mut pending, 0, None);
        assert!(pending.is_empty());
    }
}
