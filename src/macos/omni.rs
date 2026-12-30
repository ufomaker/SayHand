//! macOS MiniCPM-o 5.5 audio & omni direct-control session runner.
//!
//! - Reuses shared `crate::minicpm_duplex` protocol, `OmniFrameEncoder`, and `norm_to_screen`.
//! - Plays 24 kHz mono float32 output via `cpal` with instant `flush()` on barge-in.
//! - In `mode=omni`, captures frames from the existing ScreenCaptureKit `FrameStore` at a
//!   session-locked fixed resolution (1 Hz when active, 5 s fresh-capture throttle when idle
//!   while `MiniCpmRunner` keeps resending the cached frame at 1 Hz to avoid `input_mode_error`).
//! - Executes low-level tools (`click`, `long_press`, `swipe`, `input_text`, `press_key`,
//!   `open_app`, `get_current_time`, `stop`) directly via `MacInput` without calling GPT vision.

use crate::action::Action;
use crate::audio;
use crate::config::Live;
use crate::crops::{View, Whole};
use crate::frame::{FULL, Frame, FrameStore};
use crate::input::Button;
use crate::key::Key;
use crate::keys;
use crate::ledger::Ledger;
use crate::listener::ListenEv;
use crate::log::Log;
use crate::macos::input::MacInput;
use crate::pointer_lease::Lease;
use crate::vision::{Ask, ModelEv, Vision};
use crate::minicpm_duplex::{
    self, DuplexCmd, DuplexConfig, DuplexEvent, EscalationReason, EscalationTracker, MiniCpmRunner,
    OmniFrameEncoder, ToolCallRequest, UPSTREAM_DEFAULT_JPEG_QUALITY, classify_escalation_reason,
    execute_builtin_tool, extract_confidence, format_standalone_progress, is_hybrid_model,
    is_omni_model, norm_to_screen, should_escalate_for_confidence,
};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc, oneshot};

const ACTIVE_FRAME_INTERVAL: Duration = Duration::from_secs(1);
const IDLE_FRAME_INTERVAL: Duration = Duration::from_secs(5);
const IDLE_AFTER_MS: u64 = 15_000;
const MAX_PLAYBACK_SAMPLES: usize = 24_000 * 12;
const OMNI_POINTER_LOAN: Duration = Duration::from_secs(5);
const HYBRID_SETTLE_DELAY: Duration = Duration::from_millis(260);
const HYBRID_MAX_BACKUP_STEPS: u32 = 4;

/// Optional GPT high-resolution visual backup attached only in `minicpm-o-5.5-hybrid` mode.
#[derive(Clone)]
pub struct GptBackup {
    pub vision: Vision,
    pub ledger: Ledger,
    pub log: Log,
    /// Aligned with upstream `[screen].jpeg_quality` default (85).
    pub jpeg_quality: u8,
}

impl GptBackup {
    pub fn new(vision: Vision, ledger: Ledger, log: Log, jpeg_quality: u8) -> Self {
        let mut hd_vision = vision;
        hd_vision.quality = jpeg_quality.max(UPSTREAM_DEFAULT_JPEG_QUALITY).clamp(1, 100);
        Self {
            vision: hd_vision,
            ledger,
            log,
            jpeg_quality: jpeg_quality.max(UPSTREAM_DEFAULT_JPEG_QUALITY).clamp(1, 100),
        }
    }
}

#[derive(Clone)]
struct EscalationJob {
    task: String,
    reason: EscalationReason,
    context: String,
    hint_px: Option<(i32, i32)>,
    pre_action_frame: Option<Arc<Frame>>,
    plan_only: bool,
    from_missed_click: bool,
}

fn send_progress(
    cmd_tx: &mpsc::UnboundedSender<DuplexCmd>,
    event_seq: &AtomicU64,
    phase: &str,
    detail: &str,
) {
    let seq = event_seq.fetch_add(1, Ordering::Relaxed) + 1;
    let content = format_standalone_progress(phase, detail);
    let _ = cmd_tx.send(DuplexCmd::StandaloneEvent {
        event_id: Some(format!("gpt-esc-{seq}")),
        content,
    });
}

fn execute_mac_gpt_action(
    action: &Action,
    frame: &Frame,
    sent: (u32, u32),
    stop_flag: &AtomicBool,
) -> (bool, String) {
    let to_desktop = |sx: i32, sy: i32| -> (i32, i32) {
        let fx = (sx as f64 / sent.0.max(1) as f64 * frame.w.max(1) as f64).round() as i32;
        let fy = (sy as f64 / sent.1.max(1) as f64 * frame.h.max(1) as f64).round() as i32;
        (
            frame.x + fx.clamp(0, frame.w.saturating_sub(1) as i32),
            frame.y + fy.clamp(0, frame.h.saturating_sub(1) as i32),
        )
    };
    let mut mac = MacInput::default();
    let lease = Lease::default();
    match action {
        Action::Click { x, y } => {
            let (px, py) = to_desktop(*x, *y);
            let loan = CursorLoan::begin(&lease, &mut mac);
            let ok = loan.mac.move_to(px, py)
                && loan.mac.button(Button::Left, true)
                && loan.mac.button(Button::Left, false);
            (ok, format!("点击 ({px}, {py})"))
        }
        Action::DoubleClick { x, y } => {
            let (px, py) = to_desktop(*x, *y);
            let loan = CursorLoan::begin(&lease, &mut mac);
            let ok = loan.mac.move_to(px, py)
                && loan.mac.button(Button::Left, true)
                && loan.mac.button(Button::Left, false)
                && {
                    std::thread::sleep(Duration::from_millis(60));
                    loan.mac.button(Button::Left, true) && loan.mac.button(Button::Left, false)
                };
            (ok, format!("双击 ({px}, {py})"))
        }
        Action::RightClick { x, y } => {
            let (px, py) = to_desktop(*x, *y);
            let loan = CursorLoan::begin(&lease, &mut mac);
            let ok = loan.mac.move_to(px, py)
                && loan.mac.button(Button::Right, true)
                && loan.mac.button(Button::Right, false);
            (ok, format!("右键 ({px}, {py})"))
        }
        Action::Drag { x, y, to } => {
            let (px1, py1) = to_desktop(*x, *y);
            let (px2, py2) = to_desktop(to.0, to.1);
            let loan = CursorLoan::begin(&lease, &mut mac);
            let mut ok = loan.mac.move_to(px1, py1) && loan.mac.button(Button::Left, true);
            for i in 1..=10 {
                if stop_flag.load(Ordering::Relaxed) {
                    ok = false;
                    break;
                }
                let t = i as f64 / 10.0;
                let ix = px1 + ((px2 - px1) as f64 * t).round() as i32;
                let iy = py1 + ((py2 - py1) as f64 * t).round() as i32;
                ok &= loan.mac.move_to(ix, iy);
                std::thread::sleep(Duration::from_millis(25));
            }
            ok &= loan.mac.button(Button::Left, false);
            (ok, format!("拖拽 ({px1},{py1})->({px2},{py2})"))
        }
        Action::Type { text } => {
            let mut ok = true;
            for unit in text.encode_utf16() {
                ok &= mac.unicode(unit);
            }
            (ok, format!("输入 {} 字", text.chars().count()))
        }
        Action::OpenApp { name } => {
            let ok = mac.open_app(name).unwrap_or(false);
            (ok, format!("打开应用 {name}"))
        }
        Action::Scroll { x, y, down, notches } => {
            let (px, py) = to_desktop(*x, *y);
            let loan = CursorLoan::begin(&lease, &mut mac);
            let delta = if *down { -120 } else { 120 } * (*notches).max(1);
            let ok = loan.mac.move_to(px, py) && loan.mac.wheel(delta);
            (ok, format!("滚动 ({px}, {py})"))
        }
        Action::Reply { text, .. } => (true, text.clone()),
        Action::Done => (true, "已完成".into()),
        other => (false, format!("暂未在后援直执中执行的动作: {other:?}")),
    }
}

async fn run_gpt_escalation(
    backup: GptBackup,
    store: Arc<FrameStore>,
    job: EscalationJob,
    execute: bool,
    stop_flag: Arc<AtomicBool>,
    cmd_tx: mpsc::UnboundedSender<DuplexCmd>,
    event_seq: Arc<AtomicU64>,
    cb: Arc<dyn Fn(ListenEv) + Send + Sync>,
) {
    let t0 = Instant::now();
    let max_steps = if job.plan_only {
        1
    } else if job.reason.allows_multi_step() {
        HYBRID_MAX_BACKUP_STEPS
    } else {
        1
    };
    send_progress(
        &cmd_tx,
        &event_seq,
        "已启动",
        &format!("原因：{}，任务：{}", job.reason.label_zh(), job.task),
    );
    let mut history: Vec<String> = Vec::new();
    let mut last_summary = String::new();
    let mut crop_attached = false;

    for step in 1..=max_steps {
        if stop_flag.load(Ordering::Relaxed) {
            send_progress(&cmd_tx, &event_seq, "已停止", "用户已取消后援任务");
            return;
        }
        let Some(frame) = store.latest().or_else(|| job.pre_action_frame.clone()) else {
            send_progress(&cmd_tx, &event_seq, "失败", "未获取到高清截图");
            return;
        };
        let sent = backup.vision.size(&frame, false);
        let scale = (frame.w as f64 / 1280.0).clamp(1.0, 2.5);
        let whole = Whole {
            screen: (frame.w, frame.h),
            sent,
            scale,
        };
        let mut views: Vec<View> = Vec::new();
        if step == 1 {
            if let Some((dx, dy)) = job.hint_px {
                let lx = (dx - frame.x).clamp(0, frame.w.saturating_sub(1) as i32);
                let ly = (dy - frame.y).clamp(0, frame.h.saturating_sub(1) as i32);
                if job.from_missed_click {
                    views.push(whole.pressed((lx, ly)));
                } else {
                    let sx = (lx as f64 / frame.w.max(1) as f64 * sent.0.max(1) as f64).round() as i32;
                    let sy = (ly as f64 / frame.h.max(1) as f64 * sent.1.max(1) as f64).round() as i32;
                    let mut v = whole.near((sx, sy));
                    v.text = format!(
                        "疑似目标区域的高清裁剪放大图（对应原屏 ({lx}, {ly}) 附近），请据此精修精确点击坐标。"
                    );
                    views.push(v);
                }
                crop_attached = true;
            }
        }
        let prompt = format!(
            "【混合模式·GPT高清后援 第{step}/{max_steps}步】\n\
触发原因：{} ({})\n\
任务目标：{}\n\
上下文：{}\n\
历史：{}\n\
{}\
请直接给出最精确的单步动作（或 done/reply）。",
            job.reason.label_zh(),
            job.reason.as_str(),
            job.task,
            if job.context.trim().is_empty() { "无" } else { job.context.trim() },
            if history.is_empty() { "无".into() } else { history.join(" -> ") },
            if job.plan_only {
                "仅需要你给出精确坐标或步骤说明，不要要求实际重复操作。\n"
            } else {
                ""
            }
        );
        let images = 1 + views.len();
        let Some(hold) = backup.ledger.hold(&backup.vision.provider.model, "", images) else {
            send_progress(&cmd_tx, &event_seq, "失败", "已达到预算上限，跳过 GPT 后援");
            cb(ListenEv::Warn("GPT 后援已跳过：达到预算上限".into()));
            return;
        };
        let ask = Ask {
            frame: Some(frame.clone()),
            back: vec![],
            text: prompt,
            marks: (false, false),
            views,
            film: None,
            think: job.reason == EscalationReason::ComplexPlan,
            plain: false,
            size: sent,
            scale,
            link: None,
            open: false,
        };
        let mut got_action: Option<(Action, Option<String>)> = None;
        let mut err_msg: Option<String> = None;
        backup
            .vision
            .ask(ask, hold, |_sz, ev| match ev {
                ModelEv::Call { action, target, .. } => {
                    if got_action.is_none() {
                        got_action = Some((action, target.map(|t| t.what)));
                    }
                }
                ModelEv::Failed(e) => {
                    err_msg = Some(e);
                }
                _ => {}
            })
            .await;
        if let Some(e) = err_msg {
            send_progress(&cmd_tx, &event_seq, "失败", &e);
            cb(ListenEv::Warn(format!("GPT 后援调用失败: {e}")));
            return;
        }
        let Some((mut action, target_what)) = got_action else {
            send_progress(&cmd_tx, &event_seq, "结束", "GPT 未返回可执行动作");
            return;
        };
        // Pre-tap enlarged refinement (`dab3b09`) for precise clicks when requested or low-confidence/missed.
        if execute
            && !job.plan_only
            && matches!(action, Action::Click { .. } | Action::DoubleClick { .. })
            && (backup.vision.provider.precise
                || matches!(job.reason, EscalationReason::SmallOrDense | EscalationReason::MissedClick))
        {
            if let Action::Click { x, y } | Action::DoubleClick { x, y } = action {
                let dx = frame.x + (x as f64 / sent.0.max(1) as f64 * frame.w.max(1) as f64).round() as i32;
                let dy = frame.y + (y as f64 / sent.1.max(1) as f64 * frame.h.max(1) as f64).round() as i32;
                let what = target_what.unwrap_or_else(|| job.task.clone());
                let rx = backup.vision.look_before_press(
                    frame.clone(),
                    (dx, dy),
                    what,
                    scale,
                    sent,
                    backup.ledger.clone(),
                    backup.log.clone(),
                );
                if let Ok(seen) = tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_millis(3500))).await
                    && let Ok(crate::executor::Seen::At((rx_x, rx_y))) = seen
                {
                    let nx = ((rx_x - frame.x) as f64 / frame.w.max(1) as f64 * sent.0.max(1) as f64).round() as i32;
                    let ny = ((rx_y - frame.y) as f64 / frame.h.max(1) as f64 * sent.1.max(1) as f64).round() as i32;
                    action = match action {
                        Action::DoubleClick { .. } => Action::DoubleClick { x: nx, y: ny },
                        _ => Action::Click { x: nx, y: ny },
                    };
                    crop_attached = true;
                }
            }
        }
        if matches!(action, Action::Done) {
            last_summary = "GPT 判断任务已完成".into();
            break;
        }
        if let Action::Reply { ref text, finished, .. } = action {
            last_summary = text.clone();
            if finished || job.plan_only {
                break;
            }
            history.push(format!("reply:{text}"));
            continue;
        }
        if job.plan_only || !execute {
            last_summary = format!("GPT 建议动作（未实际执行）: {action:?}");
            break;
        }
        let (ok, desc) = execute_mac_gpt_action(&action, &frame, sent, &stop_flag);
        history.push(desc.clone());
        last_summary = if ok { desc.clone() } else { format!("{desc}（失败）") };
        if max_steps > 1 && step < max_steps {
            send_progress(&cmd_tx, &event_seq, &format!("第{step}步"), &last_summary);
            tokio::time::sleep(HYBRID_SETTLE_DELAY).await;
        }
    }
    let elapsed_ms = t0.elapsed().as_millis() as u64;
    backup.log.ev(
        "hybrid_escalation",
        json!({
            "reason": job.reason.as_str(),
            "elapsed_ms": elapsed_ms,
            "crop_attached": crop_attached,
            "jpeg_quality": backup.jpeg_quality,
            "steps": history.len(),
            "plan_only": job.plan_only,
            "execute": execute,
        }),
    );
    send_progress(
        &cmd_tx,
        &event_seq,
        "完成",
        &format!("{last_summary}（耗时 {elapsed_ms}ms，高清JPEG={}）", backup.jpeg_quality),
    );
    cb(ListenEv::Warn(format!(
        "GPT后援完成 [{}] {}ms (crop={}): {}",
        job.reason.as_str(),
        elapsed_ms,
        crop_attached,
        last_summary
    )));
    let _ = FULL;
}

/// RAII cursor loan using shared `crate::pointer_lease::Lease` so MiniCPM omni clicks/drags
/// borrow the user's pointer briefly and always restore it home on completion or error.
struct CursorLoan<'a> {
    lease: &'a Lease,
    mac: &'a mut MacInput,
    active: bool,
}

impl<'a> CursorLoan<'a> {
    fn begin(lease: &'a Lease, mac: &'a mut MacInput) -> Self {
        let cur = mac.cursor();
        lease.begin(|| cur, OMNI_POINTER_LOAN);
        Self { lease, mac, active: true }
    }
}

impl Drop for CursorLoan<'_> {
    fn drop(&mut self) {
        if self.active {
            if let Some((hx, hy)) = self.lease.end() {
                let _ = self.mac.move_to(hx, hy);
            }
        }
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Thread-safe 24 kHz mono float32 playback buffer backed by `cpal` default output device.
pub struct AudioPlayer {
    queue: Arc<Mutex<VecDeque<f32>>>,
    _stream: Option<cpal::Stream>,
}

impl AudioPlayer {
    pub fn open() -> Self {
        let queue = Arc::new(Mutex::new(VecDeque::<f32>::with_capacity(24_000 * 4)));
        let stream = build_output_stream(queue.clone()).ok();
        Self { queue, _stream: stream }
    }

    pub fn enqueue(&self, samples_24k: &[f32]) {
        if samples_24k.is_empty() {
            return;
        }
        if let Ok(mut q) = self.queue.lock() {
            for &s in samples_24k {
                if q.len() >= MAX_PLAYBACK_SAMPLES {
                    q.pop_front();
                }
                q.push_back(if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 });
            }
        }
    }

    pub fn flush(&self) {
        if let Ok(mut q) = self.queue.lock() {
            q.clear();
        }
    }
}

fn build_output_stream(queue: Arc<Mutex<VecDeque<f32>>>) -> anyhow::Result<cpal::Stream> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| anyhow::anyhow!("未找到音频输出设备"))?;
    let cfg = device.default_output_config()?;
    let hw_rate = cfg.sample_rate() as f64;
    let channels = cfg.channels().max(1) as usize;
    let step = (minicpm_duplex::OUTPUT_RATE as f64 / hw_rate).max(0.05);
    let mut frac = 0.0f64;
    let mut cur = 0.0f32;
    let mut next = 0.0f32;
    let err_fn = |_err| {};

    let pop_next_mono = move |q: &Arc<Mutex<VecDeque<f32>>>,
                              frac: &mut f64,
                              cur: &mut f32,
                              next: &mut f32|
     -> f32 {
        let mut g = match q.lock() {
            Ok(g) => g,
            Err(_) => return 0.0,
        };
        if (hw_rate - minicpm_duplex::OUTPUT_RATE as f64).abs() < 1.0 {
            return g.pop_front().unwrap_or(0.0);
        }
        while *frac >= 1.0 {
            *cur = *next;
            *next = g.pop_front().unwrap_or(0.0);
            *frac -= 1.0;
        }
        let sample = *cur + (*next - *cur) * (*frac as f32);
        *frac += step;
        sample
    };

    let stream = match cfg.sample_format() {
        cpal::SampleFormat::F32 => device.build_output_stream(
            cfg.into(),
            move |data: &mut [f32], _| {
                for frame in data.chunks_mut(channels) {
                    let s = pop_next_mono(&queue, &mut frac, &mut cur, &mut next);
                    frame.fill(s);
                }
            },
            err_fn,
            None,
        )?,
        cpal::SampleFormat::I16 => device.build_output_stream(
            cfg.into(),
            move |data: &mut [i16], _| {
                for frame in data.chunks_mut(channels) {
                    let s = (pop_next_mono(&queue, &mut frac, &mut cur, &mut next) * 32767.0)
                        .clamp(-32768.0, 32767.0) as i16;
                    frame.fill(s);
                }
            },
            err_fn,
            None,
        )?,
        cpal::SampleFormat::U16 => device.build_output_stream(
            cfg.into(),
            move |data: &mut [u16], _| {
                for frame in data.chunks_mut(channels) {
                    let s = ((pop_next_mono(&queue, &mut frac, &mut cur, &mut next) * 0.5 + 0.5)
                        * 65535.0)
                        .clamp(0.0, 65535.0) as u16;
                    frame.fill(s);
                }
            },
            err_fn,
            None,
        )?,
        other => anyhow::bail!("不支持的音频输出格式: {other:?}"),
    };
    stream.play()?;
    Ok(stream)
}

fn json_num(args: &Value, key: &str) -> Option<f64> {
    args.get(key)
        .and_then(|v| v.as_f64().or_else(|| v.as_str()?.trim().parse::<f64>().ok()))
}

fn json_str(args: &Value, key: &str) -> String {
    args.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn tap_vk(mac: &mut MacInput, vk: u16) -> bool {
    let down = mac.key(vk, true);
    std::thread::sleep(Duration::from_millis(25));
    let up = mac.key(vk, false);
    down && up
}

fn press_mac_key(mac: &mut MacInput, raw: &str) -> Result<String, String> {
    let k = raw.trim().to_ascii_lowercase();
    let ok = match k.as_str() {
        "enter" | "return" | "回车" => tap_vk(mac, keys::ENTER),
        "esc" | "escape" | "退出" => tap_vk(mac, keys::ESC),
        "tab" => tap_vk(mac, keys::TAB),
        "backspace" | "delete" | "删除" => tap_vk(mac, 0x08),
        "space" | "空格" => tap_vk(mac, 0x20),
        "back" | "返回" => {
            // Cmd+[ is standard browser/Finder back on macOS
            let m = mac.key(keys::WIN, true);
            std::thread::sleep(Duration::from_millis(15));
            let b = tap_vk(mac, 0xDB); // '['
            let u = mac.key(keys::WIN, false);
            m && b && u
        }
        "home" | "桌面" => tap_vk(mac, 0x7A), // F11 (Show Desktop)
        "recents" | "多任务" => {
            let m = mac.key(keys::CTRL, true);
            std::thread::sleep(Duration::from_millis(15));
            let u = tap_vk(mac, 0x26); // Up Arrow (Mission Control)
            let r = mac.key(keys::CTRL, false);
            m && u && r
        }
        other => return Err(format!("不支持的按键: {other}")),
    };
    if ok {
        Ok(k)
    } else {
        Err("发送按键失败（请确认 SayHand 已获辅助功能权限）".into())
    }
}

/// Executes one MiniCPM omni low-level tool directly on macOS (no GPT vision).
pub fn execute_mac_tool(
    req: &ToolCallRequest,
    origin_x: i32,
    origin_y: i32,
    screen_w: u32,
    screen_h: u32,
    execute: bool,
    stop_flag: &AtomicBool,
) -> String {
    if let Some(builtin) = execute_builtin_tool(req) {
        return builtin;
    }
    let name = req.name.trim().to_ascii_lowercase();
    let args = &req.arguments;

    if name == "stop" || name == "stop_current_task" {
        stop_flag.store(true, Ordering::Relaxed);
        return json!({ "ok": true, "action": "stop", "message": "已停止当前操作" }).to_string();
    }

    let mut mac = MacInput::default();
    let lease = Lease::default();
    match name.as_str() {
        "click" | "tap" => {
            let (Some(nx), Some(ny)) = (json_num(args, "x"), json_num(args, "y")) else {
                return json!({ "ok": false, "error": "click 缺少 x 或 y 归一化坐标 (0-1000)" }).to_string();
            };
            let (px, py) = norm_to_screen(nx, ny, origin_x, origin_y, screen_w, screen_h);
            let button = json_str(args, "button").to_ascii_lowercase();
            if !execute {
                return json!({
                    "ok": true,
                    "dry_run": true,
                    "action": "click",
                    "norm": [nx, ny],
                    "screen": [px, py],
                    "button": if button.is_empty() { "left" } else { &button }
                })
                .to_string();
            }
            let ok = {
                let loan = CursorLoan::begin(&lease, &mut mac);
                if !loan.mac.move_to(px, py) {
                    return json!({ "ok": false, "error": "移动鼠标失败（请检查 macOS 辅助功能权限）", "screen": [px, py] }).to_string();
                }
                match button.as_str() {
                    "right" => loan.mac.button(Button::Right, true) && loan.mac.button(Button::Right, false),
                    "double" => {
                        let a = loan.mac.button(Button::Left, true) && loan.mac.button(Button::Left, false);
                        std::thread::sleep(Duration::from_millis(60));
                        let b = loan.mac.button(Button::Left, true) && loan.mac.button(Button::Left, false);
                        a && b
                    }
                    _ => loan.mac.button(Button::Left, true) && loan.mac.button(Button::Left, false),
                }
            };
            json!({ "ok": ok, "action": "click", "norm": [nx, ny], "screen": [px, py] }).to_string()
        }
        "long_press" => {
            let (Some(nx), Some(ny)) = (json_num(args, "x"), json_num(args, "y")) else {
                return json!({ "ok": false, "error": "long_press 缺少 x 或 y" }).to_string();
            };
            let dur = json_num(args, "duration_ms").unwrap_or(600.0).clamp(300.0, 3000.0) as u64;
            let (px, py) = norm_to_screen(nx, ny, origin_x, origin_y, screen_w, screen_h);
            if !execute {
                return json!({ "ok": true, "dry_run": true, "action": "long_press", "screen": [px, py], "duration_ms": dur }).to_string();
            }
            let (ok, up) = {
                let loan = CursorLoan::begin(&lease, &mut mac);
                let ok = loan.mac.move_to(px, py) && loan.mac.button(Button::Left, true);
                std::thread::sleep(Duration::from_millis(dur));
                let up = loan.mac.button(Button::Left, false);
                (ok, up)
            };
            json!({ "ok": ok && up, "action": "long_press", "screen": [px, py], "duration_ms": dur }).to_string()
        }
        "swipe" | "drag" => {
            let (Some(x1), Some(y1), Some(x2), Some(y2)) = (
                json_num(args, "x1"),
                json_num(args, "y1"),
                json_num(args, "x2"),
                json_num(args, "y2"),
            ) else {
                return json!({ "ok": false, "error": "swipe 缺少 x1/y1/x2/y2" }).to_string();
            };
            let dur = json_num(args, "duration_ms").unwrap_or(350.0).clamp(120.0, 2000.0) as u64;
            let (px1, py1) = norm_to_screen(x1, y1, origin_x, origin_y, screen_w, screen_h);
            let (px2, py2) = norm_to_screen(x2, y2, origin_x, origin_y, screen_w, screen_h);
            if !execute {
                return json!({ "ok": true, "dry_run": true, "action": "swipe", "from": [px1, py1], "to": [px2, py2] }).to_string();
            }
            let steps = 10i32;
            let step_ms = (dur / steps as u64).max(12);
            let ok = {
                let loan = CursorLoan::begin(&lease, &mut mac);
                let mut ok = loan.mac.move_to(px1, py1) && loan.mac.button(Button::Left, true);
                for i in 1..=steps {
                    if stop_flag.load(Ordering::Relaxed) {
                        ok = false;
                        break;
                    }
                    let t = i as f64 / steps as f64;
                    let ix = px1 + ((px2 - px1) as f64 * t).round() as i32;
                    let iy = py1 + ((py2 - py1) as f64 * t).round() as i32;
                    ok &= loan.mac.move_to(ix, iy);
                    std::thread::sleep(Duration::from_millis(step_ms));
                }
                ok &= loan.mac.button(Button::Left, false);
                ok
            };
            json!({ "ok": ok, "action": "swipe", "from": [px1, py1], "to": [px2, py2] }).to_string()
        }
        "input_text" | "type_text" => {
            let text = args.get("text").and_then(Value::as_str).unwrap_or("");
            if text.is_empty() {
                return json!({ "ok": false, "error": "input_text 缺少 text" }).to_string();
            }
            if !execute {
                return json!({ "ok": true, "dry_run": true, "action": "input_text", "len": text.chars().count() }).to_string();
            }
            if let (Some(nx), Some(ny)) = (json_num(args, "x"), json_num(args, "y")) {
                let (px, py) = norm_to_screen(nx, ny, origin_x, origin_y, screen_w, screen_h);
                let loan = CursorLoan::begin(&lease, &mut mac);
                let _ = loan.mac.move_to(px, py);
                let _ = loan.mac.button(Button::Left, true);
                let _ = loan.mac.button(Button::Left, false);
                drop(loan);
                std::thread::sleep(Duration::from_millis(80));
            }
            let mut ok = true;
            for unit in text.encode_utf16() {
                ok &= mac.unicode(unit);
            }
            json!({ "ok": ok, "action": "input_text", "len": text.chars().count() }).to_string()
        }
        "press_key" => {
            let raw = json_str(args, "key");
            if raw.is_empty() {
                return json!({ "ok": false, "error": "press_key 缺少 key" }).to_string();
            }
            if !execute {
                return json!({ "ok": true, "dry_run": true, "action": "press_key", "key": raw }).to_string();
            }
            match press_mac_key(&mut mac, &raw) {
                Ok(k) => json!({ "ok": true, "action": "press_key", "key": k }).to_string(),
                Err(e) => json!({ "ok": false, "error": e }).to_string(),
            }
        }
        "open_app" => {
            let app = json_str(args, "name");
            if app.is_empty() {
                return json!({ "ok": false, "error": "open_app 缺少 name" }).to_string();
            }
            if !execute {
                return json!({ "ok": true, "dry_run": true, "action": "open_app", "name": app }).to_string();
            }
            let ok = mac.open_app(&app).unwrap_or(false);
            json!({ "ok": ok, "action": "open_app", "name": app }).to_string()
        }
        other => json!({ "ok": false, "error": format!("未支持的工具: {other}") }).to_string(),
    }
}

/// Runs a full-duplex MiniCPM-o 5.5 audio, omni, or GPT-hybrid session wired into SayHand's `ListenEv` callback.
pub async fn run_session(
    live: Live,
    key: Key,
    store: Arc<FrameStore>,
    audio_rx: mpsc::UnboundedReceiver<Vec<i16>>,
    stop_rx: oneshot::Receiver<()>,
    execute: bool,
    backup: Option<GptBackup>,
    on_event: impl Fn(ListenEv) + Send + Sync + 'static,
) {
    let omni = is_omni_model(&live.model);
    let hybrid = is_hybrid_model(&live.model) && backup.is_some();
    let endpoint = minicpm_duplex::resolve_endpoint(&live.url);
    let last_activity = Arc::new(AtomicU64::new(now_unix_ms()));
    let stop_flag = Arc::new(AtomicBool::new(false));
    let screen_meta = Arc::new(Mutex::new((0i32, 0i32, 1280u32, 720u32)));
    let esc_tracker = Arc::new(Mutex::new(EscalationTracker::default()));
    let event_seq = Arc::new(AtomicU64::new(0));

    let duplex_cfg = if omni {
        let mut enc_init = OmniFrameEncoder::default();
        let (init_w, init_h) = match store.latest() {
            Some(f) => {
                *screen_meta.lock().unwrap() = (f.x, f.y, f.w, f.h);
                (f.w, f.h)
            }
            None => {
                let all = crate::displays::list();
                if let Some(d) = all.first() {
                    *screen_meta.lock().unwrap() = (d.x, d.y, d.w, d.h);
                    (d.w, d.h)
                } else {
                    (1280, 720)
                }
            }
        };
        let ((fw, fh), slices) = enc_init.lock_for_source(init_w, init_h);
        if hybrid {
            DuplexConfig::hybrid(endpoint, fw, fh, Some(slices))
        } else {
            DuplexConfig::omni(endpoint, fw, fh, Some(slices))
        }
    } else {
        DuplexConfig {
            endpoint,
            fc_duplex: true,
            ..Default::default()
        }
    };

    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let frame_stop = Arc::new(AtomicBool::new(false));
    if omni {
        let frame_store = store.clone();
        let frame_tx = cmd_tx.clone();
        let f_stop = frame_stop.clone();
        let f_act = last_activity.clone();
        let f_meta = screen_meta.clone();
        tokio::spawn(async move {
            let mut enc = OmniFrameEncoder::default();
            // Pre-lock to match DuplexConfig::omni
            let (_, _, mw, mh) = *f_meta.lock().unwrap();
            let _ = enc.lock_for_source(mw, mh);
            let mut last_encode = Instant::now() - ACTIVE_FRAME_INTERVAL;
            while !f_stop.load(Ordering::Relaxed) {
                let idle_ms = now_unix_ms().saturating_sub(f_act.load(Ordering::Relaxed));
                let interval = if idle_ms >= IDLE_AFTER_MS {
                    IDLE_FRAME_INTERVAL
                } else {
                    ACTIVE_FRAME_INTERVAL
                };
                if last_encode.elapsed() >= interval || enc.last_frame().is_none() {
                    if let Some(frame) = frame_store.latest() {
                        *f_meta.lock().unwrap() = (frame.x, frame.y, frame.w, frame.h);
                        if let Ok((b64, _bytes, _sz)) = enc.encode_frame(&frame) {
                            let _ = frame_tx.send(DuplexCmd::VideoFrame(b64));
                            last_encode = Instant::now();
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        });
    }

    let player = Arc::new(AudioPlayer::open());
    let player_ev = player.clone();
    let act_ev = last_activity.clone();
    let meta_ev = screen_meta.clone();
    let stop_ev = stop_flag.clone();
    let cb = Arc::new(on_event);
    let cb_ev = cb.clone();
    let f_stop_ev = frame_stop.clone();

    let runner = MiniCpmRunner { cfg: duplex_cfg, key };
    runner
        .run(audio_rx, audio::RATE, cmd_rx, stop_rx, move |ev| match ev {
            DuplexEvent::SessionCreated { connect_ms, .. } => {
                act_ev.store(now_unix_ms(), Ordering::Relaxed);
                cb_ev(ListenEv::Up { ms: connect_ms, sees: omni });
            }
            DuplexEvent::SpokenDelta { text, audio_pcm_f32, .. } => {
                act_ev.store(now_unix_ms(), Ordering::Relaxed);
                if let Some(pcm) = audio_pcm_f32 {
                    player_ev.enqueue(&pcm);
                }
                if !text.is_empty() {
                    cb_ev(ListenEv::Said(text));
                }
            }
            DuplexEvent::SpokenEnd { full_text, turn_done, .. } => {
                if turn_done {
                    act_ev.store(now_unix_ms(), Ordering::Relaxed);
                    if let Some(t) = full_text.filter(|s| !s.trim().is_empty()) {
                        cb_ev(ListenEv::Said(t));
                    }
                }
            }
            DuplexEvent::Interrupt => {
                act_ev.store(now_unix_ms(), Ordering::Relaxed);
                player_ev.flush();
            }
            DuplexEvent::ToolCall(req) => {
                act_ev.store(now_unix_ms(), Ordering::Relaxed);
                let (ox, oy, sw, sh) = *meta_ev.lock().unwrap();
                let tname = req.name.trim().to_ascii_lowercase();
                if hybrid && tname == "escalate_to_gpt" {
                    let task = json_str(&req.arguments, "task");
                    let reason_raw = json_str(&req.arguments, "reason");
                    let context = json_str(&req.arguments, "context");
                    let plan_only = req.arguments.get("plan_only").and_then(Value::as_bool).unwrap_or(false);
                    let reason = classify_escalation_reason(&reason_raw);
                    let hint_px = json_num(&req.arguments, "x")
                        .zip(json_num(&req.arguments, "y"))
                        .map(|(nx, ny)| norm_to_screen(nx, ny, ox, oy, sw, sh));
                    let claimed = esc_tracker
                        .lock()
                        .map(|mut t| t.try_claim(reason, Instant::now()))
                        .unwrap_or(true);
                    if !claimed {
                        let _ = cmd_tx.send(DuplexCmd::ToolResult {
                            tool_call_id: req.tool_call_id,
                            content: json!({ "ok": false, "skipped": true, "message": "刚刚已呼叫过 GPT 后援，请等待当前结果" }).to_string(),
                        });
                        return;
                    }
                    let _ = cmd_tx.send(DuplexCmd::ToolResult {
                        tool_call_id: req.tool_call_id,
                        content: json!({
                            "ok": true,
                            "status": "escalated",
                            "reason": reason.as_str(),
                            "message": "已升级呼叫 GPT 高清视觉后援，完成后将同步进度"
                        })
                        .to_string(),
                    });
                    if let Some(bk) = backup.clone() {
                        let job = EscalationJob {
                            task: if task.is_empty() { "协助精准定位并完成当前操作".into() } else { task },
                            reason,
                            context,
                            hint_px,
                            pre_action_frame: store.latest(),
                            plan_only,
                            from_missed_click: matches!(reason, EscalationReason::NoChange | EscalationReason::MissedClick),
                        };
                        tokio::spawn(run_gpt_escalation(
                            bk,
                            store.clone(),
                            job,
                            execute,
                            stop_ev.clone(),
                            cmd_tx.clone(),
                            event_seq.clone(),
                            cb_ev.clone(),
                        ));
                    }
                    return;
                }
                let is_press = matches!(tname.as_str(), "click" | "tap" | "long_press");
                let norm_xy = json_num(&req.arguments, "x").zip(json_num(&req.arguments, "y"));
                let reason_hint = json_str(&req.arguments, "reason");
                // Trigger #2: low coordinate confidence / small or dense UI -> escalate BEFORE pressing.
                if hybrid && is_press {
                    let conf = extract_confidence(&req.arguments);
                    if let Some(reason) = should_escalate_for_confidence(conf, &reason_hint) {
                        let claimed = esc_tracker
                            .lock()
                            .map(|mut t| t.try_claim(reason, Instant::now()))
                            .unwrap_or(false);
                        if claimed && let Some(bk) = backup.clone() {
                            let hint_px = norm_xy.map(|(nx, ny)| norm_to_screen(nx, ny, ox, oy, sw, sh));
                            let _ = cmd_tx.send(DuplexCmd::ToolResult {
                                tool_call_id: req.tool_call_id,
                                content: json!({
                                    "ok": true,
                                    "status": "escalated",
                                    "reason": reason.as_str(),
                                    "message": "坐标置信度低/目标较小，已交由 GPT 高清精修后再点击"
                                })
                                .to_string(),
                            });
                            let job = EscalationJob {
                                task: if reason_hint.is_empty() { "精确定位并点击目标".into() } else { reason_hint },
                                reason,
                                context: format!("MiniCPM 置信度={conf:?}，候选归一化坐标={norm_xy:?}"),
                                hint_px,
                                pre_action_frame: store.latest(),
                                plan_only: false,
                                from_missed_click: false,
                            };
                            tokio::spawn(run_gpt_escalation(
                                bk,
                                store.clone(),
                                job,
                                execute,
                                stop_ev.clone(),
                                cmd_tx.clone(),
                                event_seq.clone(),
                                cb_ev.clone(),
                            ));
                            return;
                        }
                    }
                }
                let before_frame = (hybrid && is_press && execute).then(|| store.latest()).flatten();
                let content = execute_mac_tool(&req, ox, oy, sw, sh, execute, &stop_ev);
                let _ = cmd_tx.send(DuplexCmd::ToolResult {
                    tool_call_id: req.tool_call_id,
                    content,
                });
                // Trigger #1: after a real press, check frame diff; if unchanged, escalate with red-ring crop.
                if let (Some(before), Some(bk)) = (before_frame, backup.clone())
                    && hybrid
                {
                    let store_chk = store.clone();
                    let tracker_chk = esc_tracker.clone();
                    let cmd_chk = cmd_tx.clone();
                    let seq_chk = event_seq.clone();
                    let cb_chk = cb_ev.clone();
                    let stop_chk = stop_ev.clone();
                    let target_px = norm_xy.map(|(nx, ny)| norm_to_screen(nx, ny, ox, oy, sw, sh));
                    tokio::spawn(async move {
                        tokio::time::sleep(HYBRID_SETTLE_DELAY).await;
                        let Some(after) = store_chk.latest() else { return };
                        let screen_changed = store_chk.differs(&before, &after, Instant::now());
                        let region_changed = match target_px {
                            Some((dx, dy)) => {
                                let lx = (dx - before.x).clamp(0, before.w.saturating_sub(1) as i32);
                                let ly = (dy - before.y).clamp(0, before.h.saturating_sub(1) as i32);
                                store_chk.region_changed(
                                    &before,
                                    &after,
                                    crate::frame::Rect::around(lx, ly, 96, 96),
                                )
                            }
                            None => screen_changed,
                        };
                        let maybe_reason = tracker_chk
                            .lock()
                            .ok()
                            .and_then(|mut t| {
                                t.observe_action_result(
                                    true,
                                    norm_xy,
                                    screen_changed,
                                    region_changed,
                                    Instant::now(),
                                )
                            });
                        if let Some(reason) = maybe_reason {
                            let job = EscalationJob {
                                task: if reason_hint.is_empty() {
                                    "刚才点击后画面无变化，请定位正确目标并点击".into()
                                } else {
                                    format!("刚才尝试「{reason_hint}」后画面无变化，请复核并精修点击")
                                },
                                reason,
                                context: format!("MiniCPM 原点击屏幕坐标={target_px:?}，未产生画面变化"),
                                hint_px: target_px,
                                pre_action_frame: Some(after),
                                plan_only: false,
                                from_missed_click: true,
                            };
                            run_gpt_escalation(bk, store_chk, job, execute, stop_chk, cmd_chk, seq_chk, cb_chk).await;
                        }
                    });
                }
            }
            DuplexEvent::ToolCallParseError { message, .. } => {
                cb_ev(ListenEv::Warn(format!("MiniCPM 工具参数解析失败: {message}")));
            }
            DuplexEvent::Warning(w) => {
                cb_ev(ListenEv::Warn(w));
            }
            DuplexEvent::Reconnecting { attempt, delay_ms, reason } => {
                cb_ev(ListenEv::Warn(format!("MiniCPM 重连 #{attempt} ({delay_ms}ms): {reason}")));
            }
            DuplexEvent::Closed { error, .. } => {
                f_stop_ev.store(true, Ordering::Relaxed);
                player_ev.flush();
                cb_ev(ListenEv::Down { error });
            }
            _ => {}
        })
        .await;
    frame_stop.store(true, Ordering::Relaxed);
    let _ = player;
}
