//! Android A2 voice pipeline reusing SayHand Rust core modules:
//! - `crate::audio::{Chunker, RATE, CHUNK, peak}` for windowed-sinc resampling (16k/48k -> 24kHz 40ms PCM16)
//! - `crate::level_meter::{Monitor, db, meter}` for peak dB and level bar display
//! - `crate::transcriber::{Transcriber, speaks, wav}` for push-to-talk whole-utterance transcription
//! - `crate::listener::{Listener, ListenEv}` for always-on realtime voice (WebSocket, audio-only)
//! - `crate::voice::{Gate, Cut}` for local VAD fallback when `live_model` is empty or no voice key is set

use crate::android::settings;
use crate::audio::{CHUNK, Chunker, RATE, peak};
use crate::config::{Api, Live, Transcribe};
use crate::ledger::Ledger;
use crate::level_meter::{self, Monitor};
use crate::listener::{ListenEv, Listener};
use crate::log::Log;
use crate::prompts::Prompts;
use crate::transcriber::{self, Transcriber};
use crate::voice::{Cut, Gate};
use anyhow::{Context, Result};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::runtime::Runtime;
use tokio::sync::{mpsc, oneshot};

/// Safety cap for a single PTT utterance: 180 s at 24 kHz mono (~8.6 MB PCM16).
const MAX_PTT_SAMPLES: usize = RATE as usize * 180;
/// Hard wall-clock deadline for one transcription job so the UI can never hang in "transcribing".
pub const TRANSCRIBE_HARD_TIMEOUT: Duration = Duration::from_secs(28);
/// Pause after the last actionable Live transcript delta before finalizing and dispatching the command.
pub const LIVE_DISPATCH_PAUSE: Duration = Duration::from_millis(350);
/// Drop stale unactionable Live transcript buffers after this much silence.
const LIVE_BUFFER_STALE: Duration = Duration::from_millis(2500);
/// Live decision thresholds aligned with desktop defaults (`config.rs`: gate=0.6, act_gate=0.6).
const LIVE_ADDRESSED_GATE: f64 = 0.6;
const LIVE_ACTIONABLE_GATE: f64 = 0.6;
/// Confidence gate and per-app cooldown for mid-speech early `open_app` (`ListenEv::App`).
const LIVE_EARLY_APP_SURE_GATE: f64 = 0.72;
const EARLY_APP_COOLDOWN: Duration = Duration::from_secs(3);
const DEFAULT_LIVE_APPS: &[&str] = &[
    "微信", "QQ", "支付宝", "淘宝", "美团", "美团外卖", "京东", "拼多多",
    "抖音", "小红书", "B站", "高德地图", "百度地图", "百度", "浏览器", "Chrome",
    "夸克", "设置", "相机", "相册", "日历", "时钟", "计算器", "备忘录",
];

/// Drops stray single-character sounds and common filler words that should never launch an agent task.
pub(crate) fn is_trivial_open_mic_noise(text: &str) -> bool {
    let cleaned: String = text
        .chars()
        .filter(|c| {
            !c.is_whitespace()
                && !matches!(
                    c,
                    '，' | '。' | '！' | '？' | '、' | ',' | '.' | '!' | '?' | '~' | '…' | '"' | '\'' | '“' | '”' | '‘' | '’' | '（' | '）' | '(' | ')'
                )
        })
        .collect::<String>()
        .to_ascii_lowercase();
    if cleaned.is_empty() {
        return true;
    }
    if crate::phrases::is_stop(&cleaned)
        || crate::phrases::is_confirm(&cleaned)
        || crate::phrases::is_refusal(&cleaned)
    {
        return false;
    }
    if cleaned.chars().count() <= 1 {
        return true;
    }
    matches!(
        cleaned.as_str(),
        "嗯嗯" | "好的" | "好吧" | "行吧" | "没事" | "问题" | "那个" | "这个" | "然后" | "就是" | "哈哈" | "呵呵" | "呃" | "额" | "ok" | "okay" | "uh" | "um"
    )
}

#[derive(Clone, Debug, Serialize)]
pub struct VoiceStats {
    /// "idle" | "ptt" | "open_mic"
    pub mode: String,
    /// "idle" | "recording" | "transcribing" | "connecting" | "listening" | "listening_local" | "error"
    pub state: String,
    pub sample_rate: u32,
    pub frames_in: u64,
    pub chunks_24k: u64,
    pub ptt_seconds: f32,
    pub level: f32,
    pub peak_level: f32,
    pub db: i32,
    pub meter: String,
    pub voice_active: bool,
    pub service_running: bool,
    pub mic_permission: String,
    pub notif_permission: String,
    pub network_active: bool,
    pub last_transcript: String,
    pub last_transcript_seq: u64,
    pub live_caption: String,
    pub live_reply_caption: String,
    pub live_reply_seq: u64,
    pub early_open_app: String,
    pub early_open_app_seq: u64,
    pub minicpm_session_id: String,
    pub minicpm_connect_ms: u64,
    pub minicpm_first_audio_ms: u64,
    pub minicpm_unit_rtt_ms: u64,
    pub minicpm_omni: bool,
    pub minicpm_hybrid: bool,
    pub minicpm_escalations: u64,
    pub minicpm_last_escalation_reason: String,
    pub minicpm_last_escalation_ms: u64,
    pub minicpm_frame_w: u32,
    pub minicpm_frame_h: u32,
    pub minicpm_last_frame_bytes: usize,
    pub minicpm_last_activity_unix_ms: u64,
    pub last_error: String,
    pub transcribe_elapsed_s: f32,
    pub transcribe_timeout_s: u64,
    pub can_retry_transcribe: bool,
    pub last_update_unix_ms: u64,
}

impl Default for VoiceStats {
    fn default() -> Self {
        Self {
            mode: "idle".into(),
            state: "idle".into(),
            sample_rate: 16000,
            frames_in: 0,
            chunks_24k: 0,
            ptt_seconds: 0.0,
            level: 0.0,
            peak_level: 0.0,
            db: -100,
            meter: level_meter::meter(0.0),
            voice_active: false,
            service_running: false,
            mic_permission: "unknown".into(),
            notif_permission: "unknown".into(),
            network_active: false,
            last_transcript: String::new(),
            last_transcript_seq: 0,
            live_caption: String::new(),
            live_reply_caption: String::new(),
            live_reply_seq: 0,
            early_open_app: String::new(),
            early_open_app_seq: 0,
            minicpm_session_id: String::new(),
            minicpm_connect_ms: 0,
            minicpm_first_audio_ms: 0,
            minicpm_unit_rtt_ms: 0,
            minicpm_omni: false,
            minicpm_hybrid: false,
            minicpm_escalations: 0,
            minicpm_last_escalation_reason: String::new(),
            minicpm_last_escalation_ms: 0,
            minicpm_frame_w: 0,
            minicpm_frame_h: 0,
            minicpm_last_frame_bytes: 0,
            minicpm_last_activity_unix_ms: 0,
            last_error: String::new(),
            transcribe_elapsed_s: 0.0,
            transcribe_timeout_s: TRANSCRIBE_HARD_TIMEOUT.as_secs(),
            can_retry_transcribe: false,
            last_update_unix_ms: 0,
        }
    }
}

struct EngineInner {
    stats: VoiceStats,
    chunker: Chunker,
    chunker_rate: u32,
    monitor: Monitor,
    ptt_samples: Vec<i16>,
    last_ptt_samples: Vec<i16>,
    transcribe_started_at: Option<Instant>,
    transcribe_cancels: Vec<oneshot::Sender<()>>,
    open_mic_tx: Option<mpsc::UnboundedSender<Vec<i16>>>,
    open_mic_stop: Option<oneshot::Sender<()>>,
    minicpm_cmd_tx: Option<mpsc::UnboundedSender<crate::minicpm_duplex::DuplexCmd>>,
    minicpm_audio_out: std::collections::VecDeque<f32>,
    minicpm_interrupt: bool,
    minicpm_turn_fresh: bool,
    minicpm_pending_tools: std::collections::VecDeque<crate::minicpm_duplex::ToolCallRequest>,
    hybrid_tracker: crate::minicpm_duplex::EscalationTracker,
    gate: Gate,
    pending_vad_piece: Option<(u64, Vec<i16>)>,
    live_utterance_buf: String,
    live_last_heard_at: Option<Instant>,
    live_actionable_pending: bool,
    last_early_app: Option<(String, Instant)>,
    launchable_apps: Vec<String>,
    generation: u64,
    session_start: Option<Instant>,
}

impl EngineInner {
    fn new() -> Self {
        Self {
            stats: VoiceStats::default(),
            chunker: Chunker::new(16000, 1),
            chunker_rate: 16000,
            monitor: Monitor::new(Instant::now()),
            ptt_samples: Vec::new(),
            last_ptt_samples: Vec::new(),
            transcribe_started_at: None,
            transcribe_cancels: Vec::new(),
            open_mic_tx: None,
            open_mic_stop: None,
            minicpm_cmd_tx: None,
            minicpm_audio_out: std::collections::VecDeque::new(),
            minicpm_interrupt: false,
            minicpm_turn_fresh: true,
            minicpm_pending_tools: std::collections::VecDeque::new(),
            hybrid_tracker: crate::minicpm_duplex::EscalationTracker::default(),
            gate: Gate::default(),
            pending_vad_piece: None,
            live_utterance_buf: String::new(),
            live_last_heard_at: None,
            live_actionable_pending: false,
            last_early_app: None,
            launchable_apps: Vec::new(),
            generation: 0,
            session_start: None,
        }
    }

    fn maybe_record_early_open_app(&mut self, name: &str, sure: f64, addressed: f64) -> bool {
        let trimmed = name.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("none")
            || addressed < LIVE_ADDRESSED_GATE
            || sure < LIVE_EARLY_APP_SURE_GATE
        {
            return false;
        }
        let key = trimmed.to_ascii_lowercase();
        if let Some((prev, at)) = &self.last_early_app
            && prev == &key
            && at.elapsed() < EARLY_APP_COOLDOWN
        {
            return false;
        }
        self.last_early_app = Some((key, Instant::now()));
        self.stats.early_open_app = trimmed.to_string();
        self.stats.early_open_app_seq += 1;
        self.touch();
        true
    }

    fn reset_open_mic_buffers(&mut self) {
        self.pending_vad_piece = None;
        self.live_utterance_buf.clear();
        self.live_last_heard_at = None;
        self.live_actionable_pending = false;
    }

    /// Commits a finalized open-mic user utterance so Kotlin `AgentRunner` executes it once.
    fn commit_open_mic_command(&mut self, text: &str) -> bool {
        let trimmed = text.trim();
        if trimmed.is_empty() || is_trivial_open_mic_noise(trimmed) {
            self.stats.live_caption.clear();
            self.live_utterance_buf.clear();
            self.live_last_heard_at = None;
            self.live_actionable_pending = false;
            return false;
        }
        self.stats.last_transcript = trimmed.to_string();
        self.stats.last_transcript_seq += 1;
        self.stats.live_caption.clear();
        self.live_utterance_buf.clear();
        self.live_last_heard_at = None;
        self.live_actionable_pending = false;
        self.touch();
        true
    }

    fn flush_live_utterance_if_ready(&mut self, force: bool) -> bool {
        if self.live_utterance_buf.trim().is_empty() {
            self.live_actionable_pending = false;
            return false;
        }
        let elapsed = self
            .live_last_heard_at
            .map(|t| t.elapsed())
            .unwrap_or(Duration::ZERO);
        if force || (self.live_actionable_pending && elapsed >= LIVE_DISPATCH_PAUSE) {
            let cmd = std::mem::take(&mut self.live_utterance_buf);
            return self.commit_open_mic_command(&cmd);
        }
        if !self.live_actionable_pending && elapsed >= LIVE_BUFFER_STALE {
            self.live_utterance_buf.clear();
            self.live_last_heard_at = None;
        }
        false
    }

    fn enforce_transcribe_deadline(&mut self) {
        if self.stats.state == "transcribing" {
            if let Some(started) = self.transcribe_started_at {
                let elapsed = started.elapsed();
                self.stats.transcribe_elapsed_s = elapsed.as_secs_f32();
                if elapsed >= TRANSCRIBE_HARD_TIMEOUT {
                    for tx in self.transcribe_cancels.drain(..) {
                        let _ = tx.send(());
                    }
                    self.generation += 1;
                    self.transcribe_started_at = None;
                    self.stats.state = "error".into();
                    self.stats.mode = "idle".into();
                    self.stats.network_active = false;
                    self.stats.can_retry_transcribe = !self.last_ptt_samples.is_empty();
                    self.stats.last_error = format!(
                        "转写超时（已超过 {} 秒），请检查网络/代理后点击重试",
                        TRANSCRIBE_HARD_TIMEOUT.as_secs()
                    );
                    self.touch();
                }
            } else {
                // Defensive recovery if state was ever marked transcribing without a timestamp.
                self.stats.state = "error".into();
                self.stats.mode = "idle".into();
                self.stats.network_active = false;
                self.stats.can_retry_transcribe = !self.last_ptt_samples.is_empty();
                self.stats.last_error = "转写状态异常，已自动重置，请点击重试".into();
                self.touch();
            }
        } else {
            self.stats.transcribe_elapsed_s = 0.0;
        }
        self.stats.can_retry_transcribe = !self.last_ptt_samples.is_empty();
    }

    fn touch(&mut self) {
        self.stats.last_update_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
    }

    fn reset_chunker(&mut self, rate: u32) {
        let valid_rate = if rate == 48000 { 48000 } else { 16000 };
        self.chunker = Chunker::new(valid_rate, 1);
        self.chunker_rate = valid_rate;
        self.stats.sample_rate = valid_rate;
    }
}

static ENGINE: OnceLock<Mutex<EngineInner>> = OnceLock::new();
static OMNI_ENCODER: OnceLock<Mutex<crate::minicpm_duplex::OmniFrameEncoder>> = OnceLock::new();
static RUNTIME: OnceLock<Runtime> = OnceLock::new();

fn engine() -> &'static Mutex<EngineInner> {
    ENGINE.get_or_init(|| Mutex::new(EngineInner::new()))
}

fn omni_encoder() -> &'static Mutex<crate::minicpm_duplex::OmniFrameEncoder> {
    OMNI_ENCODER.get_or_init(|| Mutex::new(crate::minicpm_duplex::OmniFrameEncoder::default()))
}

pub fn runtime() -> Result<&'static Runtime> {
    if let Some(rt) = RUNTIME.get() {
        return Ok(rt);
    }
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_io()
        .enable_time()
        .thread_name("sayhand-voice")
        .build()
        .context("无法启动 Tokio 语音运行时")?;
    let _ = RUNTIME.set(rt);
    Ok(RUNTIME.get().expect("runtime initialized"))
}

pub fn ensure_tls_provider() {
    #[cfg(target_os = "android")]
    #[allow(deprecated)]
    {
        let _ = rustls::crypto::ring::default_provider().install_default();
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
    let cfg = settings::current();
    let ledger = crate::android::agent_loop::open_shared_ledger(&cfg, false)?;
    let log = Log::open(&dir, false)?;
    Ok((ledger, log))
}

fn make_transcribe_cfg(s: &settings::AndroidSettings) -> Transcribe {
    let api = if settings::same_url(&s.transcribe_url, settings::DEEPSEEK_URL) {
        Api::DeepSeek
    } else {
        Api::OpenAi
    };
    Transcribe {
        api,
        model: s.transcribe_model.clone(),
        url: s.transcribe_url.clone(),
        key_env: "VOICE_API_KEY".into(),
        languages: vec!["zh".into(), "en".into()],
        keywords: vec![],
        usd_per_hour: 0.27,
        streaming_model: String::new(),
        streaming_delay: "low".into(),
        streaming_usd_per_hour: 1.02,
    }
}

pub fn set_launchable_apps(apps_json: &str) {
    let parsed: Vec<String> = serde_json::from_str::<Vec<String>>(apps_json)
        .unwrap_or_default()
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("none"))
        .collect();
    let mut dedup = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for app in parsed {
        let key = app.to_ascii_lowercase();
        if seen.insert(key) {
            dedup.push(app);
            if dedup.len() >= 40 {
                break;
            }
        }
    }
    if let Ok(mut g) = engine().lock() {
        g.launchable_apps = dedup;
    }
}

pub fn update_permissions(mic: String, notif: String, service_running: bool, sample_rate: u32) {
    if let Ok(mut g) = engine().lock() {
        g.stats.mic_permission = mic;
        g.stats.notif_permission = notif;
        g.stats.service_running = service_running;
        if sample_rate == 16000 || sample_rate == 48000 {
            g.stats.sample_rate = sample_rate;
        }
        g.touch();
    }
}

pub fn stats() -> VoiceStats {
    engine()
        .lock()
        .map(|mut g| {
            g.enforce_transcribe_deadline();
            g.flush_live_utterance_if_ready(false);
            g.stats.clone()
        })
        .unwrap_or_default()
}

pub fn stats_json() -> String {
    serde_json::to_string(&stats()).unwrap_or_else(|_| "{}".into())
}

pub fn start_session(mode: &str, sample_rate: u32) -> VoiceStats {
    ensure_tls_provider();
    let cfg = settings::current();
    let rate = if sample_rate == 48000 { 48000 } else { 16000 };
    let is_open_mic = mode.eq_ignore_ascii_case("open_mic");
    let is_minicpm = settings::is_minicpm_model(&cfg.live_model);
    let is_gemini = settings::is_gemini_live_model(&cfg.live_model)
        || settings::is_gemini_url(&cfg.live_url);
    let is_duplex = is_minicpm || is_gemini;

    if let Ok(mut enc) = omni_encoder().lock() {
        *enc = crate::minicpm_duplex::OmniFrameEncoder::default();
    }

    let (
        session_id,
        prev_stop,
        prev_tr_cancels,
        audio_rx_opt,
        stop_rx_opt,
        cmd_pair_opt,
        should_spawn_live,
    ) = {
        let Ok(mut g) = engine().lock() else {
            return VoiceStats::default();
        };
        let prev_stop = g.open_mic_stop.take();
        let prev_tr_cancels: Vec<_> = g.transcribe_cancels.drain(..).collect();
        g.transcribe_started_at = None;
        g.open_mic_tx = None;
        g.ptt_samples.clear();
        g.gate = Gate::default();
        g.reset_open_mic_buffers();
        g.monitor = Monitor::new(Instant::now());
        g.reset_chunker(rate);
        g.generation += 1;
        g.session_start = Some(Instant::now());
        g.stats.frames_in = 0;
        g.stats.chunks_24k = 0;
        g.stats.peak_level = 0.0;
        g.stats.level = 0.0;
        g.stats.db = -100;
        g.stats.meter = level_meter::meter(0.0);
        g.stats.voice_active = false;
        g.stats.ptt_seconds = 0.0;
        g.stats.transcribe_elapsed_s = 0.0;
        g.stats.last_error.clear();
        g.stats.live_caption.clear();
        g.stats.live_reply_caption.clear();
        g.stats.early_open_app.clear();
        g.last_early_app = None;
        g.stats.minicpm_session_id.clear();
        g.stats.minicpm_connect_ms = 0;
        g.stats.minicpm_first_audio_ms = 0;
        g.stats.minicpm_unit_rtt_ms = 0;
        g.stats.minicpm_omni = false;
        g.stats.minicpm_hybrid = false;
        g.stats.minicpm_escalations = 0;
        g.stats.minicpm_last_escalation_reason.clear();
        g.stats.minicpm_last_escalation_ms = 0;
        g.stats.minicpm_frame_w = 0;
        g.stats.minicpm_frame_h = 0;
        g.stats.minicpm_last_frame_bytes = 0;
        g.stats.minicpm_last_activity_unix_ms = 0;
        g.minicpm_cmd_tx = None;
        g.minicpm_audio_out.clear();
        g.minicpm_interrupt = false;
        g.minicpm_turn_fresh = true;
        g.minicpm_pending_tools.clear();
        g.hybrid_tracker.reset();
        g.stats.service_running = true;

        if is_open_mic {
            g.stats.mode = "open_mic".into();
            // DeepSeek has no `/live/sessions` WebSocket; use local VAD Gate + `/v1/tools/asr` directly.
            let live_ws_supported = !cfg.live_model.trim().is_empty()
                && (is_duplex || !settings::same_url(&cfg.live_url, settings::DEEPSEEK_URL));
            let live_key_target = if is_gemini && !settings::is_gemini_url(&cfg.live_url) {
                settings::GEMINI_LIVE_URL
            } else {
                cfg.live_url.as_str()
            };
            let live_key_res = settings::effective_voice_key(&cfg, live_key_target);
            if live_ws_supported && live_key_res.is_ok() {
                let (tx, rx) = mpsc::unbounded_channel();
                let (stop_tx, stop_rx) = oneshot::channel();
                g.open_mic_tx = Some(tx);
                g.open_mic_stop = Some(stop_tx);
                let cmd_pair = if is_duplex {
                    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
                    g.minicpm_cmd_tx = Some(cmd_tx.clone());
                    Some((cmd_tx, cmd_rx))
                } else {
                    None
                };
                g.stats.state = "connecting".into();
                g.stats.network_active = true;
                g.touch();
                (
                    g.generation,
                    prev_stop,
                    prev_tr_cancels,
                    Some(rx),
                    Some(stop_rx),
                    cmd_pair,
                    true,
                )
            } else {
                g.stats.state = "listening_local".into();
                g.stats.network_active = false;
                let tr_key_res = settings::effective_voice_key(&cfg, &cfg.transcribe_url);
                if let Err(e) = tr_key_res {
                    g.stats.last_error = format!("本地拾音监听中（未配置语音转写 Key，无法自动执行：{e}）");
                } else if cfg.transcribe_model.trim().is_empty() {
                    g.stats.last_error = "本地拾音监听中（未配置转写模型，无法自动执行）".into();
                } else if !live_ws_supported && !cfg.live_model.trim().is_empty() {
                    g.stats.last_error.clear();
                } else if let Err(e) = live_key_res {
                    g.stats.last_error = format!("本地 VAD 转写监听中（{e}）");
                }
                g.touch();
                (g.generation, prev_stop, prev_tr_cancels, None, None, None, false)
            }
        } else {
            g.stats.mode = "ptt".into();
            g.stats.state = "recording".into();
            g.stats.network_active = false;
            g.touch();
            (g.generation, prev_stop, prev_tr_cancels, None, None, None, false)
        }
    };

    if let Some(stop_tx) = prev_stop {
        let _ = stop_tx.send(());
    }
    for tr_cancel in prev_tr_cancels {
        let _ = tr_cancel.send(());
    }

    if should_spawn_live
        && let (Some(audio_rx), Some(stop_rx)) = (audio_rx_opt, stop_rx_opt)
    {
        if is_gemini {
            if let Some((cmd_tx, cmd_rx)) = cmd_pair_opt {
                spawn_gemini_live_listener(session_id, cfg, audio_rx, cmd_tx, cmd_rx, stop_rx);
            }
        } else if is_minicpm {
            if let Some((cmd_tx, cmd_rx)) = cmd_pair_opt {
                spawn_minicpm_listener(session_id, cfg, audio_rx, cmd_tx, cmd_rx, stop_rx);
            }
        } else {
            spawn_open_mic_listener(session_id, cfg, audio_rx, stop_rx);
        }
    }

    stats()
}

fn handle_duplex_event(
    session_id: u64,
    provider_label: &str,
    cmd_tx: &mpsc::UnboundedSender<crate::minicpm_duplex::DuplexCmd>,
    ev: crate::minicpm_duplex::DuplexEvent,
) {
    use crate::minicpm_duplex::{DuplexCmd, DuplexEvent, execute_builtin_tool};
    if let DuplexEvent::ToolCall(req) = &ev {
        if let Some(content) = execute_builtin_tool(req) {
            let _ = cmd_tx.send(DuplexCmd::ToolResult {
                tool_call_id: req.tool_call_id.clone(),
                content,
            });
            return;
        }
    }
    let Ok(mut g) = engine().lock() else { return };
    if g.generation != session_id {
        return;
    }
    match ev {
        DuplexEvent::SessionCreated {
            session_id: sid,
            connect_ms,
        } => {
            g.stats.state = "listening".into();
            g.stats.network_active = true;
            g.stats.minicpm_session_id = sid;
            g.stats.minicpm_connect_ms = connect_ms;
            g.minicpm_turn_fresh = true;
            g.stats.minicpm_last_activity_unix_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            g.stats.last_error.clear();
        }
        DuplexEvent::UnitCommitted { rtt_ms, .. } => {
            if let Some(ms) = rtt_ms {
                g.stats.minicpm_unit_rtt_ms = ms;
            }
        }
        DuplexEvent::SpokenDelta {
            text,
            audio_pcm_f32,
            first_audio_ms,
            ..
        } => {
            g.stats.minicpm_last_activity_unix_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            if let Some(ms) = first_audio_ms {
                g.stats.minicpm_first_audio_ms = ms;
            }
            if !text.is_empty() {
                if g.minicpm_turn_fresh {
                    g.stats.live_reply_caption.clear();
                    g.minicpm_turn_fresh = false;
                }
                g.stats.live_reply_caption.push_str(&text);
                if g.stats.live_reply_caption.chars().count() > 280 {
                    let tail: String = g
                        .stats
                        .live_reply_caption
                        .chars()
                        .rev()
                        .take(280)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect();
                    g.stats.live_reply_caption = tail;
                }
                g.stats.live_reply_seq += 1;
            }
            if let Some(pcm) = audio_pcm_f32 {
                const MAX_SAMPLES: usize = 24_000 * 12;
                for s in pcm {
                    if g.minicpm_audio_out.len() >= MAX_SAMPLES {
                        g.minicpm_audio_out.pop_front();
                    }
                    g.minicpm_audio_out.push_back(s);
                }
            }
        }
        DuplexEvent::SpokenEnd {
            full_text,
            turn_done,
            ..
        } => {
            if turn_done {
                g.minicpm_turn_fresh = true;
                if let Some(ft) = full_text.filter(|s| !s.trim().is_empty()) {
                    g.stats.live_reply_caption = ft;
                    g.stats.live_reply_seq += 1;
                }
            }
        }
        DuplexEvent::Interrupt => {
            g.minicpm_audio_out.clear();
            g.minicpm_interrupt = true;
            g.minicpm_turn_fresh = true;
        }
        DuplexEvent::ToolCall(req) => {
            g.stats.minicpm_last_activity_unix_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            g.minicpm_pending_tools.push_back(req);
        }
        DuplexEvent::Reconnecting {
            attempt,
            delay_ms,
            reason,
        } => {
            g.stats.state = "connecting".into();
            g.stats.last_error = format!(
                "{provider_label} 重连中 #{attempt} ({delay_ms}ms): {}",
                settings::redact_text(&reason)
            );
        }
        DuplexEvent::Warning(w) => {
            g.stats.last_error = settings::redact_text(&w);
        }
        DuplexEvent::Closed { error, .. } => {
            g.stats.network_active = false;
            g.open_mic_tx = None;
            g.open_mic_stop = None;
            g.minicpm_cmd_tx = None;
            g.minicpm_turn_fresh = true;
            if let Some(err) = error {
                g.stats.state = "error".into();
                g.stats.mode = "idle".into();
                g.stats.last_error = settings::redact_text(&err);
            } else if g.stats.mode == "open_mic" {
                g.stats.state = "idle".into();
                g.stats.mode = "idle".into();
            }
        }
        _ => {}
    }
    g.touch();
}

fn spawn_gemini_live_listener(
    session_id: u64,
    cfg: settings::AndroidSettings,
    audio_rx: mpsc::UnboundedReceiver<Vec<i16>>,
    cmd_tx: mpsc::UnboundedSender<crate::minicpm_duplex::DuplexCmd>,
    cmd_rx: mpsc::UnboundedReceiver<crate::minicpm_duplex::DuplexCmd>,
    stop_rx: oneshot::Receiver<()>,
) {
    let key_target = if settings::is_gemini_url(&cfg.live_url) {
        cfg.live_url.as_str()
    } else {
        settings::GEMINI_LIVE_URL
    };
    let key = match settings::effective_voice_key(&cfg, key_target) {
        Ok(k) => k,
        Err(e) => {
            update_live_error(session_id, e.to_string());
            return;
        }
    };
    let rt = match runtime() {
        Ok(r) => r,
        Err(e) => {
            update_live_error(session_id, e.to_string());
            return;
        }
    };
    let hybrid = settings::is_gemini_hybrid_model(&cfg.live_model);
    let primary = crate::android::displays::get_primary();
    let (src_w, src_h) = if primary.w > 0 && primary.h > 0 {
        (primary.w, primary.h)
    } else {
        (1080, 2400)
    };
    let ((fw, fh), _slices) = {
        let mut enc = omni_encoder().lock().unwrap_or_else(|e| e.into_inner());
        enc.lock_for_source(src_w, src_h)
    };
    if let Ok(mut g) = engine().lock()
        && g.generation == session_id
    {
        g.stats.minicpm_omni = true;
        g.stats.minicpm_hybrid = hybrid;
        g.stats.minicpm_frame_w = fw;
        g.stats.minicpm_frame_h = fh;
        g.stats.minicpm_last_activity_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
    }
    let runner = crate::gemini_live::GeminiLiveRunner {
        cfg: crate::gemini_live::GeminiLiveConfig {
            endpoint_base: if settings::is_gemini_url(&cfg.live_url) {
                cfg.live_url
            } else {
                settings::GEMINI_LIVE_URL.to_string()
            },
            model: cfg.live_model,
            hybrid,
            voice_name: "Aoede".into(),
            screen_w: src_w,
            screen_h: src_h,
        },
        key,
    };
    rt.spawn(async move {
        runner
            .run(audio_rx, RATE, cmd_rx, stop_rx, move |ev| {
                handle_duplex_event(session_id, "Gemini Live", &cmd_tx, ev);
            })
            .await;
    });
}

fn spawn_minicpm_listener(
    session_id: u64,
    cfg: settings::AndroidSettings,
    audio_rx: mpsc::UnboundedReceiver<Vec<i16>>,
    cmd_tx: mpsc::UnboundedSender<crate::minicpm_duplex::DuplexCmd>,
    cmd_rx: mpsc::UnboundedReceiver<crate::minicpm_duplex::DuplexCmd>,
    stop_rx: oneshot::Receiver<()>,
) {
    let key = match settings::effective_voice_key(&cfg, &cfg.live_url) {
        Ok(k) => k,
        Err(e) => {
            update_live_error(session_id, e.to_string());
            return;
        }
    };
    let rt = match runtime() {
        Ok(r) => r,
        Err(e) => {
            update_live_error(session_id, e.to_string());
            return;
        }
    };
    let hybrid = settings::is_minicpm_hybrid_model(&cfg.live_model);
    let omni = settings::is_minicpm_omni_model(&cfg.live_model) || cfg.minicpm_omni_enabled || hybrid;
    let endpoint = crate::minicpm_duplex::resolve_endpoint(&cfg.live_url);
    let duplex_cfg = if omni {
        let primary = crate::android::displays::get_primary();
        let (src_w, src_h) = if primary.w > 0 && primary.h > 0 {
            (primary.w, primary.h)
        } else {
            (1080, 2400)
        };
        let ((fw, fh), slices) = {
            let mut enc = omni_encoder().lock().unwrap_or_else(|e| e.into_inner());
            enc.lock_for_source(src_w, src_h)
        };
        if let Ok(mut g) = engine().lock()
            && g.generation == session_id
        {
            g.stats.minicpm_omni = true;
            g.stats.minicpm_hybrid = hybrid;
            g.stats.minicpm_frame_w = fw;
            g.stats.minicpm_frame_h = fh;
            g.stats.minicpm_last_activity_unix_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
        }
        if hybrid {
            crate::minicpm_duplex::DuplexConfig::hybrid(endpoint, fw, fh, Some(slices))
        } else {
            crate::minicpm_duplex::DuplexConfig::omni(endpoint, fw, fh, Some(slices))
        }
    } else {
        crate::minicpm_duplex::DuplexConfig {
            endpoint,
            fc_duplex: true,
            ..Default::default()
        }
    };
    let runner = crate::minicpm_duplex::MiniCpmRunner {
        cfg: duplex_cfg,
        key,
    };
    rt.spawn(async move {
        runner
            .run(audio_rx, RATE, cmd_rx, stop_rx, move |ev| {
                handle_duplex_event(session_id, "MiniCPM", &cmd_tx, ev);
            })
            .await;
    });
}

pub fn drain_minicpm_audio(max_samples: usize) -> Vec<f32> {
    let Ok(mut g) = engine().lock() else {
        return Vec::new();
    };
    let take = max_samples.min(g.minicpm_audio_out.len());
    g.minicpm_audio_out.drain(..take).collect()
}

pub fn take_minicpm_interrupt() -> bool {
    let Ok(mut g) = engine().lock() else {
        return false;
    };
    std::mem::take(&mut g.minicpm_interrupt)
}

pub fn poll_minicpm_tool_call() -> Option<String> {
    let mut g = engine().lock().ok()?;
    let req = g.minicpm_pending_tools.pop_front()?;
    let is_omni = g.stats.minicpm_omni;
    let is_hybrid = g.stats.minicpm_hybrid;
    let d = crate::android::displays::get_primary();
    let (sw, sh) = if d.w > 0 && d.h > 0 {
        (d.w, d.h)
    } else if let Some(f) = crate::capture::frame_store().latest() {
        (f.w.max(1), f.h.max(1))
    } else {
        (1080, 2400)
    };
    let mut obj = serde_json::json!({
        "tool_call_id": req.tool_call_id,
        "name": req.name,
        "arguments": req.arguments,
        "omni": is_omni,
        "hybrid": is_hybrid,
        "screen_w": sw,
        "screen_h": sh,
    });
    if is_omni {
        let fnum = |k: &str| {
            req.arguments
                .get(k)
                .and_then(|v| v.as_f64().or_else(|| v.as_str()?.trim().parse::<f64>().ok()))
        };
        if let (Some(nx), Some(ny)) = (fnum("x"), fnum("y")) {
            let (px, py) = crate::minicpm_duplex::norm_to_screen(nx, ny, 0, 0, sw, sh);
            obj["px"] = serde_json::json!(px);
            obj["py"] = serde_json::json!(py);
        }
        if let (Some(nx1), Some(ny1)) = (fnum("x1"), fnum("y1")) {
            let (px1, py1) = crate::minicpm_duplex::norm_to_screen(nx1, ny1, 0, 0, sw, sh);
            obj["px1"] = serde_json::json!(px1);
            obj["py1"] = serde_json::json!(py1);
        }
        if let (Some(nx2), Some(ny2)) = (fnum("x2"), fnum("y2")) {
            let (px2, py2) = crate::minicpm_duplex::norm_to_screen(nx2, ny2, 0, 0, sw, sh);
            obj["px2"] = serde_json::json!(px2);
            obj["py2"] = serde_json::json!(py2);
        }
    }
    Some(obj.to_string())
}

pub fn submit_minicpm_video_frame(jpeg_b64: &str) -> bool {
    let clean = jpeg_b64.trim();
    if clean.is_empty() || clean.starts_with("data:") {
        return false;
    }
    let Ok(g) = engine().lock() else {
        return false;
    };
    if let Some(tx) = &g.minicpm_cmd_tx {
        tx.send(crate::minicpm_duplex::DuplexCmd::VideoFrame(clean.to_string()))
            .is_ok()
    } else {
        false
    }
}

/// Encodes the latest frame in `crate::capture::frame_store()` using the session-locked
/// `OmniFrameEncoder` (in its own mutex, without holding the global `ENGINE` lock)
/// and pushes it into the active MiniCPM omni session.
/// Returns encoded JPEG byte count, or 0 if no frame/session is available.
pub fn push_minicpm_omni_frame_from_store() -> usize {
    let Some(frame) = crate::capture::frame_store().latest() else {
        return 0;
    };
    let (tx, is_omni) = {
        let Ok(g) = engine().lock() else {
            return 0;
        };
        (g.minicpm_cmd_tx.clone(), g.stats.minicpm_omni)
    };
    let Some(tx) = tx else {
        return 0;
    };
    if !is_omni {
        return 0;
    }
    let encoded = {
        let Ok(mut enc) = omni_encoder().lock() else {
            return 0;
        };
        enc.encode_frame(&frame)
    };
    match encoded {
        Ok((b64, bytes, (fw, fh))) => {
            if tx.send(crate::minicpm_duplex::DuplexCmd::VideoFrame(b64)).is_ok() {
                if let Ok(mut g) = engine().lock() {
                    g.stats.minicpm_frame_w = fw;
                    g.stats.minicpm_frame_h = fh;
                    g.stats.minicpm_last_frame_bytes = bytes;
                    g.touch();
                }
                bytes
            } else {
                0
            }
        }
        Err(_) => 0,
    }
}

pub fn submit_minicpm_tool_result(tool_call_id: &str, content: &str) -> bool {
    let Ok(g) = engine().lock() else {
        return false;
    };
    if let Some(tx) = &g.minicpm_cmd_tx {
        tx.send(crate::minicpm_duplex::DuplexCmd::ToolResult {
            tool_call_id: tool_call_id.to_string(),
            content: content.to_string(),
        })
        .is_ok()
    } else {
        false
    }
}

/// Pushes a proactive progress event into the active MiniCPM session via `input.standalone_event`.
pub fn submit_minicpm_standalone_event(event_id: Option<&str>, content: &str) -> bool {
    let clean = content.trim();
    if clean.is_empty() {
        return false;
    }
    let Ok(g) = engine().lock() else {
        return false;
    };
    if let Some(tx) = &g.minicpm_cmd_tx {
        tx.send(crate::minicpm_duplex::DuplexCmd::StandaloneEvent {
            event_id: event_id.map(|s| s.to_string()).filter(|s| !s.trim().is_empty()),
            content: clean.to_string(),
        })
        .is_ok()
    } else {
        false
    }
}

/// Evaluates whether a hybrid MiniCPM action should escalate to GPT backup using shared
/// Rust trigger rules and cooldowns (`EscalationTracker`).
/// `phase`: `"pre"` (confidence / hint check) | `"post"` (frame diff check) | `"explicit"` (`escalate_to_gpt`).
pub fn evaluate_hybrid_trigger_json(
    phase: &str,
    confidence: f64,
    reason_hint: &str,
    norm_x: f64,
    norm_y: f64,
    screen_changed: bool,
    region_changed: bool,
) -> String {
    let Ok(mut g) = engine().lock() else {
        return serde_json::json!({"escalate": false}).to_string();
    };
    if !g.stats.minicpm_hybrid {
        return serde_json::json!({"escalate": false, "reason": ""}).to_string();
    }
    let now = Instant::now();
    let res = match phase.trim().to_ascii_lowercase().as_str() {
        "pre" => {
            let conf = (confidence >= 0.0 && confidence.is_finite()).then_some(confidence);
            crate::minicpm_duplex::should_escalate_for_confidence(conf, reason_hint)
                .filter(|&r| g.hybrid_tracker.try_claim(r, now))
        }
        "post" => {
            let xy = (norm_x.is_finite() && norm_y.is_finite() && norm_x >= 0.0 && norm_y >= 0.0)
                .then_some((norm_x, norm_y));
            g.hybrid_tracker
                .observe_action_result(true, xy, screen_changed, region_changed, now)
        }
        "explicit" => {
            let r = crate::minicpm_duplex::classify_escalation_reason(reason_hint);
            g.hybrid_tracker.try_claim(r, now).then_some(r)
        }
        _ => None,
    };
    if let Some(reason) = res {
        g.stats.minicpm_escalations = g.hybrid_tracker.escalation_count;
        g.stats.minicpm_last_escalation_reason = reason.as_str().to_string();
        g.touch();
        serde_json::json!({
            "escalate": true,
            "reason": reason.as_str(),
            "label_zh": reason.label_zh(),
            "allows_multi_step": reason.allows_multi_step(),
        })
        .to_string()
    } else {
        serde_json::json!({
            "escalate": false,
            "reason": "",
            "consecutive_no_change": g.hybrid_tracker.consecutive_no_change,
        })
        .to_string()
    }
}

pub fn record_minicpm_escalation_ms(reason: &str, elapsed_ms: u64) {
    if let Ok(mut g) = engine().lock() {
        g.stats.minicpm_last_escalation_reason = reason.to_string();
        g.stats.minicpm_last_escalation_ms = elapsed_ms;
        g.touch();
    }
}

fn spawn_open_mic_listener(
    session_id: u64,
    cfg: settings::AndroidSettings,
    audio_rx: mpsc::UnboundedReceiver<Vec<i16>>,
    stop_rx: oneshot::Receiver<()>,
) {
    let key = match settings::effective_voice_key(&cfg, &cfg.live_url) {
        Ok(k) => k,
        Err(e) => {
            if let Ok(mut g) = engine().lock()
                && g.generation == session_id
            {
                g.stats.state = "listening_local".into();
                g.stats.network_active = false;
                g.stats.last_error = e.to_string();
                g.touch();
            }
            return;
        }
    };
    let rt = match runtime() {
        Ok(r) => r,
        Err(e) => {
            if let Ok(mut g) = engine().lock()
                && g.generation == session_id
            {
                g.stats.state = "error".into();
                g.stats.network_active = false;
                g.stats.last_error = e.to_string();
                g.touch();
            }
            return;
        }
    };

    rt.spawn(async move {
        let (ledger, log) = match open_ledger_and_log() {
            Ok(v) => v,
            Err(e) => {
                update_live_error(session_id, format!("初始化日志/账本失败: {e}"));
                return;
            }
        };
        let http = match crate::vision::client() {
            Ok(c) => c,
            Err(e) => {
                update_live_error(session_id, format!("初始化 HTTP 客户端失败: {e}"));
                return;
            }
        };
        let apps_list: Vec<String> = engine()
            .lock()
            .ok()
            .map(|g| g.launchable_apps.clone())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEFAULT_LIVE_APPS.iter().map(|s| s.to_string()).collect());
        let model = Live {
            model: cfg.live_model.clone(),
            watch: false,
            decide: "gpt-6-luna".into(),
            url: cfg.live_url.clone(),
            key_env: "VOICE_API_KEY".into(),
            apps: Arc::new(apps_list),
        };
        let (_notes_tx, notes_rx) = mpsc::unbounded_channel();
        let listener = Listener {
            key,
            model,
            ledger,
            log,
            screen: None,
            http,
            prompts: Arc::new(Prompts::of(Api::OpenAi)),
            line_url: String::new(),
        };
        listener
            .run(audio_rx, notes_rx, stop_rx, move |ev| {
                let mut should_warm = false;
                {
                    let Ok(mut g) = engine().lock() else { return };
                    if g.generation != session_id {
                        return;
                    }
                    match ev {
                        ListenEv::Up { .. } => {
                            g.stats.state = "listening".into();
                            g.stats.network_active = true;
                            g.stats.last_error.clear();
                        }
                        ListenEv::Heard { text, .. } => {
                            if g.live_last_heard_at
                                .is_some_and(|t| t.elapsed() >= LIVE_BUFFER_STALE)
                                && !g.live_actionable_pending
                            {
                                g.live_utterance_buf.clear();
                            }
                            g.live_utterance_buf.push_str(&text);
                            g.live_last_heard_at = Some(Instant::now());
                            g.stats.live_caption.push_str(&text);
                            if g.stats.live_caption.chars().count() > 240 {
                                let tail: String = g
                                    .stats
                                    .live_caption
                                    .chars()
                                    .rev()
                                    .take(240)
                                    .collect::<Vec<_>>()
                                    .into_iter()
                                    .rev()
                                    .collect();
                                g.stats.live_caption = tail;
                            }
                        }
                        ListenEv::App {
                            name,
                            sure,
                            addressed,
                            ..
                        } => {
                            if g.maybe_record_early_open_app(&name, sure, addressed) {
                                should_warm = true;
                            }
                        }
                        ListenEv::Decision {
                            addressed,
                            actionable,
                            ..
                        } => {
                            if addressed >= LIVE_ADDRESSED_GATE
                                && actionable >= LIVE_ACTIONABLE_GATE
                            {
                                g.live_actionable_pending = true;
                                should_warm = true;
                                if g.live_last_heard_at.is_none() {
                                    g.live_last_heard_at = Some(Instant::now());
                                }
                            }
                        }
                        ListenEv::Handed { .. } => {
                            should_warm = true;
                            let ready = !g.live_utterance_buf.trim().is_empty()
                                && (g.live_actionable_pending
                                    || !is_trivial_open_mic_noise(&g.live_utterance_buf));
                            if ready {
                                let _ = g.flush_live_utterance_if_ready(true);
                            } else {
                                g.live_utterance_buf.clear();
                                g.stats.live_caption.clear();
                                g.live_last_heard_at = None;
                                g.live_actionable_pending = false;
                            }
                        }
                        ListenEv::Words { text, .. } => {
                            let _ = g.commit_open_mic_command(&text);
                        }
                        ListenEv::Warn(w) => {
                            g.stats.last_error = settings::redact_text(&w);
                        }
                        ListenEv::Down { error } => {
                            g.stats.network_active = false;
                            g.open_mic_tx = None;
                            g.open_mic_stop = None;
                            g.reset_open_mic_buffers();
                            if let Some(err) = error {
                                // Keep local VAD + Transcriber listening alive when Live fails/times out.
                                let safe_err = settings::redact_text(&err);
                                if g.stats.mode == "open_mic" && g.stats.service_running {
                                    g.stats.state = "listening_local".into();
                                    g.stats.last_error = format!("Live 连接失败（已切本地 VAD 转写）：{safe_err}");
                                } else {
                                    g.stats.state = "error".into();
                                    g.stats.last_error = safe_err;
                                }
                            } else if g.stats.mode == "open_mic" {
                                g.stats.state = "idle".into();
                                g.stats.mode = "idle".into();
                            }
                        }
                        _ => {}
                    }
                    g.touch();
                }
                if should_warm {
                    crate::android::agent_loop::warm_ws_line();
                    crate::android::agent_loop::preencode_latest_frame();
                }
            })
            .await;
    });
}

fn update_live_error(session_id: u64, msg: String) {
    if let Ok(mut g) = engine().lock()
        && g.generation == session_id
    {
        let safe_err = settings::redact_text(&msg);
        if g.stats.mode == "open_mic" && g.stats.service_running {
            g.stats.state = "listening_local".into();
            g.stats.last_error = format!("Live 初始化失败（已切本地拾音监听）：{safe_err}");
        } else {
            g.stats.state = "error".into();
            g.stats.last_error = safe_err;
        }
        g.stats.network_active = false;
        g.open_mic_tx = None;
        g.open_mic_stop = None;
        g.touch();
    }
}

pub fn push_pcm16(samples: &[i16], sample_rate: u32) -> f32 {
    let rate = if sample_rate == 48000 { 48000 } else { 16000 };
    let mut local_pieces_to_transcribe: Vec<(u64, Vec<i16>)> = Vec::new();

    let level = {
        let Ok(mut g) = engine().lock() else {
            return 0.0;
        };
        if g.chunker_rate != rate {
            g.reset_chunker(rate);
        }
        let raw_peak = peak(samples);
        g.stats.frames_in += 1;

        let mut produced: Vec<Vec<i16>> = Vec::new();
        g.chunker
            .feed(samples.iter().map(|&v| v as f32 / 32768.0), |chunk| {
                produced.push(chunk);
            });

        let mut smoothed = g.stats.level * 0.78;
        smoothed = smoothed.max(raw_peak);
        let mut any_voice = false;
        let is_ptt = g.stats.mode == "ptt";
        let is_open_mic = g.stats.mode == "open_mic";
        let is_local_vad = is_open_mic && g.open_mic_tx.is_none() && g.stats.state == "listening_local";

        if is_open_mic && g.open_mic_tx.is_some() {
            g.flush_live_utterance_if_ready(false);
        }

        for chunk in produced {
            let p = peak(&chunk);
            g.monitor.level(p);
            g.stats.chunks_24k += 1;
            smoothed = smoothed.max(p);
            any_voice |= g.monitor.voice();

            if is_ptt {
                if g.ptt_samples.len() < MAX_PTT_SAMPLES {
                    let take = (MAX_PTT_SAMPLES - g.ptt_samples.len()).min(chunk.len());
                    g.ptt_samples.extend_from_slice(&chunk[..take]);
                }
                g.stats.ptt_seconds = g.ptt_samples.len() as f32 / RATE as f32;
            } else if is_open_mic {
                if let Some(tx) = &g.open_mic_tx {
                    if tx.send(chunk).is_err() {
                        g.open_mic_tx = None;
                        g.stats.network_active = false;
                        if g.stats.last_error.is_empty() {
                            g.stats.last_error = "实时语音通道已断开，已切本地 VAD 转写".into();
                        }
                        if g.stats.state == "listening" || g.stats.state == "connecting" {
                            g.stats.state = "listening_local".into();
                        }
                    }
                } else if is_local_vad {
                    let cuts = g.gate.hear(&chunk);
                    for c in cuts {
                        match c {
                            Cut::Try(piece, _) => {
                                g.pending_vad_piece = Some((g.generation, piece));
                            }
                            Cut::On => {
                                g.pending_vad_piece = None;
                            }
                            Cut::Stands => {
                                if let Some(ready) = g.pending_vad_piece.take() {
                                    local_pieces_to_transcribe.push(ready);
                                }
                            }
                            Cut::Begun => {}
                        }
                    }
                }
            }
        }

        g.stats.level = smoothed;
        g.stats.peak_level = g.stats.peak_level.max(smoothed);
        g.stats.db = level_meter::db(smoothed);
        g.stats.meter = level_meter::meter(smoothed);
        g.stats.voice_active = any_voice || smoothed >= level_meter::VOICE;
        g.touch();
        smoothed
    };

    // Transcribe finalized local-VAD utterances regardless of whether `live_model` was empty or fell back from Live WS.
    if !local_pieces_to_transcribe.is_empty() {
        let cfg = settings::current();
        let can_transcribe = !cfg.transcribe_model.trim().is_empty()
            && settings::effective_voice_key(&cfg, &cfg.transcribe_url).is_ok();
        if can_transcribe {
            for (session_id, piece) in local_pieces_to_transcribe {
                if transcriber::speaks(&piece) {
                    spawn_transcribe_job(session_id, cfg.clone(), piece, false);
                }
            }
        }
    }

    level
}

pub fn stop_session() -> VoiceStats {
    let early = {
        let Ok(mut g) = engine().lock() else {
            return VoiceStats::default();
        };
        if g.stats.mode == "idle" && g.open_mic_stop.is_none() && g.open_mic_tx.is_none() {
            g.stats.service_running = false;
            g.touch();
            Some(g.stats.clone())
        } else {
            None
        }
    };
    if let Some(st) = early {
        return st;
    }

    let (session_id, mode, samples, stop_tx, prev_cancels) = {
        let Ok(mut g) = engine().lock() else {
            return VoiceStats::default();
        };
        let mode = g.stats.mode.clone();
        let stop_tx = g.open_mic_stop.take();
        let prev_cancels: Vec<_> = if mode != "ptt" {
            g.transcribe_cancels.drain(..).collect()
        } else {
            Vec::new()
        };
        let elapsed_ms = g.session_start.take().map(|t| t.elapsed().as_millis() as u64).unwrap_or(0);
        let frames_in = g.stats.frames_in;
        g.generation += 1;
        g.open_mic_tx = None;
        g.minicpm_cmd_tx = None;
        g.minicpm_audio_out.clear();
        g.minicpm_interrupt = false;
        g.minicpm_turn_fresh = true;
        g.minicpm_pending_tools.clear();
        g.stats.minicpm_omni = false;
        g.stats.minicpm_hybrid = false;
        g.reset_open_mic_buffers();
        g.stats.service_running = false;
        g.stats.voice_active = false;
        g.stats.level = 0.0;
        g.stats.db = -100;
        g.stats.meter = level_meter::meter(0.0);
        g.stats.network_active = false;

        let samples = if mode == "ptt" {
            std::mem::take(&mut g.ptt_samples)
        } else {
            Vec::new()
        };

        if mode == "ptt" {
            if transcriber::speaks(&samples) {
                g.last_ptt_samples = samples.clone();
                g.stats.can_retry_transcribe = true;
                g.stats.state = "transcribing".into();
                g.stats.transcribe_elapsed_s = 0.0;
                g.transcribe_started_at = Some(Instant::now());
                // Mark mode idle once samples are handed off so a duplicate stop_session()
                // from Service.onDestroy() cannot drain-check an empty buffer and overwrite errors.
                g.stats.mode = "idle".into();
                g.stats.last_error.clear();
            } else {
                g.stats.state = "idle".into();
                g.stats.mode = "idle".into();
                g.stats.last_error = if samples.is_empty() {
                    if frames_in == 0 && elapsed_ms < 250 {
                        format!("按住时间过短，尚未采到首帧音频（{elapsed_ms}ms，请长按 0.5 秒以上）")
                    } else if frames_in == 0 {
                        "未采集到音频数据（本次读取 0 帧，请检查麦克风占用/系统静音/澎湃OS后台录音限制）".into()
                    } else {
                        format!("未形成有效 24kHz 音频块（本次读取 {frames_in} 帧，{elapsed_ms}ms，请长按重试）")
                    }
                } else {
                    "未检测到有效语音（录音过短或过于安静）".into()
                };
            }
        } else {
            g.stats.state = "idle".into();
            g.stats.mode = "idle".into();
        }
        g.touch();
        (g.generation, mode, samples, stop_tx, prev_cancels)
    };

    if let Some(tx) = stop_tx {
        let _ = tx.send(());
    }
    for tx in prev_cancels {
        let _ = tx.send(());
    }

    if mode == "ptt" && transcriber::speaks(&samples) {
        crate::android::agent_loop::warm_ws_line();
        crate::android::agent_loop::preencode_latest_frame();
        let cfg = settings::current();
        spawn_transcribe_job(session_id, cfg, samples, true);
    }

    stats()
}

pub fn cancel_transcribe() -> VoiceStats {
    let cancel_txs: Vec<_> = {
        let Ok(mut g) = engine().lock() else {
            return VoiceStats::default();
        };
        let txs = g.transcribe_cancels.drain(..).collect();
        g.transcribe_started_at = None;
        g.generation += 1;
        g.stats.network_active = false;
        g.stats.transcribe_elapsed_s = 0.0;
        if g.stats.state == "transcribing" {
            g.stats.state = "error".into();
            g.stats.mode = "idle".into();
            g.stats.last_error = "已取消转写，可点击重试".into();
        }
        g.stats.can_retry_transcribe = !g.last_ptt_samples.is_empty();
        g.touch();
        txs
    };
    for tx in cancel_txs {
        let _ = tx.send(());
    }
    stats()
}

pub fn retry_transcribe() -> VoiceStats {
    let (session_id, samples, prev_cancels) = {
        let Ok(mut g) = engine().lock() else {
            return VoiceStats::default();
        };
        if g.last_ptt_samples.is_empty() {
            g.stats.last_error = "没有可重试的录音，请重新按住说话".into();
            g.stats.state = "error".into();
            g.stats.mode = "idle".into();
            g.stats.can_retry_transcribe = false;
            g.touch();
            return g.stats.clone();
        }
        let prev: Vec<_> = g.transcribe_cancels.drain(..).collect();
        g.generation += 1;
        g.stats.state = "transcribing".into();
        g.stats.mode = "idle".into();
        g.stats.last_error.clear();
        g.stats.transcribe_elapsed_s = 0.0;
        g.transcribe_started_at = Some(Instant::now());
        g.stats.can_retry_transcribe = true;
        g.touch();
        (g.generation, g.last_ptt_samples.clone(), prev)
    };
    for tx in prev_cancels {
        let _ = tx.send(());
    }
    let cfg = settings::current();
    spawn_transcribe_job(session_id, cfg, samples, true);
    stats()
}

struct TranscribeGuard {
    session_id: u64,
    is_ptt: bool,
    settled: bool,
}

impl Drop for TranscribeGuard {
    fn drop(&mut self) {
        if self.settled {
            return;
        }
        if let Ok(mut g) = engine().lock()
            && g.generation == self.session_id
            && g.stats.state == "transcribing"
        {
            g.transcribe_cancels.clear();
            g.transcribe_started_at = None;
            g.stats.network_active = false;
            g.stats.transcribe_elapsed_s = 0.0;
            if self.is_ptt {
                g.stats.state = "error".into();
                g.stats.mode = "idle".into();
            }
            g.stats.last_error = "转写任务意外中断，请点击重试".into();
            g.touch();
        }
    }
}

fn spawn_transcribe_job(session_id: u64, cfg: settings::AndroidSettings, samples: Vec<i16>, is_ptt: bool) {
    ensure_tls_provider();
    let key = match settings::effective_voice_key(&cfg, &cfg.transcribe_url) {
        Ok(k) => k,
        Err(e) => {
            if let Ok(mut g) = engine().lock()
                && g.generation == session_id
            {
                if is_ptt {
                    g.transcribe_cancels.clear();
                    g.transcribe_started_at = None;
                    g.stats.transcribe_elapsed_s = 0.0;
                    g.stats.state = "error".into();
                    g.stats.mode = "idle".into();
                }
                g.stats.network_active = false;
                g.stats.last_error = format!("{}（已录制 {:.1}s）", e, samples.len() as f32 / RATE as f32);
                g.stats.can_retry_transcribe = !g.last_ptt_samples.is_empty();
                g.touch();
            }
            return;
        }
    };
    let rt = match runtime() {
        Ok(r) => r,
        Err(e) => {
            if let Ok(mut g) = engine().lock()
                && g.generation == session_id
            {
                if is_ptt {
                    g.transcribe_cancels.clear();
                    g.transcribe_started_at = None;
                    g.stats.transcribe_elapsed_s = 0.0;
                    g.stats.state = "error".into();
                    g.stats.mode = "idle".into();
                }
                g.stats.network_active = false;
                g.stats.last_error = settings::redact_text(&e.to_string());
                g.stats.can_retry_transcribe = !g.last_ptt_samples.is_empty();
                g.touch();
            }
            return;
        }
    };
    let (cancel_tx, cancel_rx) = oneshot::channel();
    if let Ok(mut g) = engine().lock()
        && g.generation == session_id
    {
        g.stats.network_active = true;
        if is_ptt {
            g.transcribe_started_at = Some(Instant::now());
        }
        g.transcribe_cancels.push(cancel_tx);
        g.touch();
    }
    rt.spawn(async move {
        let mut guard = TranscribeGuard {
            session_id,
            is_ptt,
            settled: false,
        };
        let work = async {
            let (ledger, log) = open_ledger_and_log()?;
            let to = make_transcribe_cfg(&cfg);
            let tr = Transcriber::new(to, key)?;
            tr.write_down(&samples, &ledger, &log).await
        };
        let res = tokio::select! {
            _ = cancel_rx => {
                guard.settled = true;
                return;
            }
            timed = tokio::time::timeout(TRANSCRIBE_HARD_TIMEOUT, work) => {
                match timed {
                    Ok(inner) => inner,
                    Err(_) => Err(anyhow::anyhow!(
                        "转写超时（已超过 {} 秒），请检查网络/代理后点击重试",
                        TRANSCRIBE_HARD_TIMEOUT.as_secs()
                    )),
                }
            }
        };

        guard.settled = true;
        if let Ok(mut g) = engine().lock()
            && g.generation == session_id
        {
            if is_ptt {
                g.transcribe_cancels.clear();
                g.transcribe_started_at = None;
                g.stats.transcribe_elapsed_s = 0.0;
            }
            g.stats.network_active = false;
            g.stats.can_retry_transcribe = !g.last_ptt_samples.is_empty();
            match res {
                Ok(text) => {
                    let trimmed = text.trim().to_string();
                    if trimmed.is_empty() {
                        g.stats.last_error = "未识别到文字，请靠近麦克风重试".into();
                        if is_ptt {
                            g.stats.state = "error".into();
                            g.stats.mode = "idle".into();
                        }
                    } else {
                        g.stats.last_transcript = trimmed;
                        g.stats.last_transcript_seq += 1;
                        g.stats.last_error.clear();
                        if is_ptt {
                            g.stats.state = "idle".into();
                            g.stats.mode = "idle".into();
                        }
                    }
                }
                Err(e) => {
                    g.stats.last_error = settings::redact_text(&format!("{e:#}"));
                    if is_ptt {
                        g.stats.state = "error".into();
                        g.stats.mode = "idle".into();
                    }
                }
            }
            g.touch();
        }
    });
}

/// Real offline self-test exercising core `audio::Chunker` (16k & 48k -> 24kHz 40ms chunks),
/// `level_meter::meter`, `voice::Gate`, and `transcriber::wav` without network access.
pub fn probe_audio_pipeline() -> Result<String> {
    let mut details = Vec::new();
    for rate in [16000u32, 48000u32] {
        let mut chunker = Chunker::new(rate, 1);
        let mut out_samples = Vec::new();
        let n = (rate / 2) as usize; // 0.5s sine wave at 1 kHz, amplitude 0.5
        let input: Vec<f32> = (0..n)
            .map(|i| (i as f64 * 1000.0 * std::f64::consts::TAU / rate as f64).sin() as f32 * 0.5)
            .collect();
        chunker.feed(input.into_iter(), |c| {
            assert_eq!(c.len(), CHUNK);
            out_samples.extend(c);
        });
        let expected = RATE as usize / 2;
        if (out_samples.len() as i64 - expected as i64).abs() > 2 * CHUNK as i64 {
            anyhow::bail!("{rate}Hz 重采样长度异常: {}", out_samples.len());
        }
        let rms = (out_samples
            .iter()
            .map(|&x| (x as f64 / 32767.0).powi(2))
            .sum::<f64>()
            / out_samples.len().max(1) as f64)
            .sqrt();
        if (rms - 0.3535).abs() > 0.02 {
            anyhow::bail!("{rate}Hz 重采样 RMS 异常: {rms:.4}");
        }
        let wav_bytes = transcriber::wav(&out_samples);
        if wav_bytes.len() != 44 + out_samples.len() * 2 || &wav_bytes[..4] != b"RIFF" {
            anyhow::bail!("{rate}Hz WAV 封装校验失败");
        }
        let mut gate = Gate::default();
        let begun = out_samples
            .chunks_exact(CHUNK)
            .flat_map(|c| gate.hear(c))
            .any(|ev| matches!(ev, Cut::Begun));
        let bar = level_meter::meter(peak(&out_samples));
        details.push(format!("{rate}→24k {}B vad={begun} {bar}", wav_bytes.len()));
    }
    Ok(details.join(" | "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_audio_pipeline_probe_passes_16k_and_48k() {
        let info = probe_audio_pipeline().unwrap();
        assert!(info.contains("16000→24k"), "{info}");
        assert!(info.contains("48000→24k"), "{info}");
    }

    #[test]
    fn ptt_push_and_stop_without_key_preserves_local_stats() {
        let _ = start_session("ptt", 16000);
        let tone: Vec<i16> = (0..8000)
            .map(|i| ((i as f64 * 0.2).sin() * 9000.0) as i16)
            .collect();
        let lvl = push_pcm16(&tone, 16000);
        assert!(lvl > 0.1, "expected voice level, got {lvl}");
        let st = stats();
        assert!(st.frames_in >= 1 && st.chunks_24k >= 10, "{st:?}");
        let stopped = stop_session();
        assert!(stopped.ptt_seconds > 0.3, "{stopped:?}");
    }

    #[test]
    fn start_session_resets_counters_and_reports_short_ptt_clearly() {
        let _ = start_session("ptt", 16000);
        let tone: Vec<i16> = (0..1600)
            .map(|i| ((i as f64 * 0.2).sin() * 9000.0) as i16)
            .collect();
        let _ = push_pcm16(&tone, 16000);
        assert!(stats().frames_in >= 1);

        let restarted = start_session("ptt", 16000);
        assert_eq!(restarted.frames_in, 0);
        assert_eq!(restarted.chunks_24k, 0);

        let stopped = stop_session();
        assert!(stopped.last_error.contains("过短") || stopped.last_error.contains("0 帧"), "unexpected: {}", stopped.last_error);
    }

    #[test]
    fn duplicate_stop_after_valid_ptt_does_not_clobber_state() {
        let _ = start_session("ptt", 16000);
        let tone: Vec<i16> = (0..16000)
            .map(|i| ((i as f64 * 0.2).sin() * 9000.0) as i16)
            .collect();
        let _ = push_pcm16(&tone, 16000);
        let first = stop_session();
        assert_eq!(first.mode, "idle");
        let second = stop_session();
        assert_eq!(second.mode, "idle");
        assert!(
            !second.last_error.contains("0ms") && !second.last_error.contains("未采集到音频数据"),
            "duplicate stop clobbered error: {}",
            second.last_error
        );
    }

    #[test]
    fn transcribe_deadline_watchdog_recovers_from_stuck_state() {
        let mut inner = EngineInner::new();
        inner.last_ptt_samples = vec![1000; 8000];
        inner.stats.state = "transcribing".into();
        inner.stats.mode = "idle".into();
        inner.stats.network_active = true;
        inner.transcribe_started_at = Some(Instant::now() - TRANSCRIBE_HARD_TIMEOUT - Duration::from_secs(1));
        inner.enforce_transcribe_deadline();
        assert_eq!(inner.stats.state, "error");
        assert!(!inner.stats.network_active);
        assert!(inner.stats.can_retry_transcribe);
        assert!(inner.stats.last_error.contains("超时"), "{}", inner.stats.last_error);
    }

    #[test]
    fn cancel_transcribe_exits_transcribing_and_keeps_retry_buffer() {
        let _ = start_session("ptt", 16000);
        if let Ok(mut g) = engine().lock() {
            g.last_ptt_samples = vec![2000; 16000];
            g.stats.state = "transcribing".into();
            g.stats.mode = "idle".into();
            g.stats.network_active = true;
            g.transcribe_started_at = Some(Instant::now());
        }
        let st = cancel_transcribe();
        assert_eq!(st.state, "error");
        assert!(!st.network_active);
        assert!(st.can_retry_transcribe);
        assert!(st.last_error.contains("取消"), "{}", st.last_error);
    }

    #[test]
    fn live_utterance_flushes_on_decision_pause_and_handed() {
        let mut inner = EngineInner::new();
        inner.stats.mode = "open_mic".into();
        inner.stats.state = "listening".into();

        // Unactionable chatter does not trigger dispatch.
        inner.live_utterance_buf.push_str("嗯今天天气不错");
        inner.live_last_heard_at = Some(Instant::now() - LIVE_DISPATCH_PAUSE - Duration::from_millis(50));
        assert!(!inner.flush_live_utterance_if_ready(false));
        assert_eq!(inner.stats.last_transcript_seq, 0);

        // Actionable utterance waits for pause, then commits and clears live_caption.
        inner.live_utterance_buf = "打开微信".into();
        inner.stats.live_caption = "打开微信".into();
        inner.live_actionable_pending = true;
        inner.live_last_heard_at = Some(Instant::now());
        assert!(!inner.flush_live_utterance_if_ready(false));
        inner.live_last_heard_at = Some(Instant::now() - LIVE_DISPATCH_PAUSE - Duration::from_millis(50));
        assert!(inner.flush_live_utterance_if_ready(false));
        assert_eq!(inner.stats.last_transcript_seq, 1);
        assert_eq!(inner.stats.last_transcript, "打开微信");
        assert!(inner.stats.live_caption.is_empty());

        // Forced flush (ListenEv::Handed) commits immediately.
        inner.live_utterance_buf = "往上滑".into();
        inner.live_last_heard_at = Some(Instant::now());
        assert!(inner.flush_live_utterance_if_ready(true));
        assert_eq!(inner.stats.last_transcript_seq, 2);
        assert_eq!(inner.stats.last_transcript, "往上滑");
    }

    #[test]
    fn local_vad_waits_for_stands_and_ignores_false_pause() {
        let mut g = Gate::default();
        let mut pending: Option<Vec<i16>> = None;
        let mut committed = Vec::new();
        let speech = |secs: f64| -> Vec<i16> {
            (0..(secs * RATE as f64) as usize)
                .map(|i| ((i as f64 * 0.05).sin() * 9000.0) as i16)
                .collect()
        };
        let silence = |secs: f64| vec![0i16; (secs * RATE as f64) as usize];
        // Short 240ms mid-sentence gap triggers Try -> On, then 600ms pause triggers Try -> Stands once.
        let audio = [silence(0.5), speech(0.8), silence(0.24), speech(0.8), silence(0.6)].concat();
        for c in audio.chunks_exact(CHUNK) {
            for ev in g.hear(c) {
                match ev {
                    Cut::Try(p, _) => pending = Some(p),
                    Cut::On => pending = None,
                    Cut::Stands => {
                        if let Some(p) = pending.take() {
                            committed.push(p);
                        }
                    }
                    Cut::Begun => {}
                }
            }
        }
        assert_eq!(committed.len(), 1, "expected exactly 1 finalized utterance");
        assert!(transcriber::speaks(&committed[0]));
    }

    #[test]
    fn voice_prompts_use_upstream_openai_templates() {
        let prompts = Prompts::of(Api::OpenAi);
        assert!(!prompts.live(false).trim().is_empty(), "listen prompt must be non-empty");
        assert!(!prompts.live(true).trim().is_empty(), "watch prompt must be non-empty");
        assert_eq!(LIVE_DISPATCH_PAUSE, Duration::from_millis(350));
        assert_eq!(LIVE_ACTIONABLE_GATE, 0.6);
    }

    #[test]
    fn open_mic_filters_trivial_noise_but_keeps_real_commands_and_stops() {
        let mut inner = EngineInner::new();
        inner.stats.mode = "open_mic".into();
        inner.stats.state = "listening".into();

        for noise in ["问题。", "嗯", "好的", "  ok! ", "哈哈"] {
            assert!(is_trivial_open_mic_noise(noise), "should filter {noise:?}");
            assert!(!inner.commit_open_mic_command(noise), "must not dispatch {noise:?}");
        }
        assert_eq!(inner.stats.last_transcript_seq, 0);

        for real in ["停", "打开浏览器", "搜索谷歌"] {
            assert!(!is_trivial_open_mic_noise(real), "must keep {real:?}");
            assert!(inner.commit_open_mic_command(real), "must dispatch {real:?}");
        }
        assert_eq!(inner.stats.last_transcript_seq, 3);
    }

    #[test]
    fn early_open_app_threshold_and_cooldown_dedup() {
        let mut inner = EngineInner::new();
        assert!(!inner.maybe_record_early_open_app("none", 0.99, 0.99));
        assert!(!inner.maybe_record_early_open_app("微信", 0.65, 0.90));
        assert!(!inner.maybe_record_early_open_app("微信", 0.90, 0.50));
        assert_eq!(inner.stats.early_open_app_seq, 0);

        assert!(inner.maybe_record_early_open_app("Chrome", 0.85, 0.78));
        assert_eq!(inner.stats.early_open_app, "Chrome");
        assert_eq!(inner.stats.early_open_app_seq, 1);

        // Same app (case-insensitive) within cooldown is deduplicated
        assert!(!inner.maybe_record_early_open_app("chrome", 0.95, 0.95));
        assert_eq!(inner.stats.early_open_app_seq, 1);

        // Different app is allowed immediately
        assert!(inner.maybe_record_early_open_app("微信", 0.82, 0.75));
        assert_eq!(inner.stats.early_open_app, "微信");
        assert_eq!(inner.stats.early_open_app_seq, 2);
    }
}
