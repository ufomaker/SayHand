//! macOS MiniCPM-o 5.5 audio & omni direct-control session runner.
//!
//! - Reuses shared `crate::minicpm_duplex` protocol, `OmniFrameEncoder`, and `norm_to_screen`.
//! - Plays 24 kHz mono float32 output via `cpal` with single-lock chunk draining, sample-rate
//!   conversion, and instant `flush()` on barge-in.
//! - In `mode=omni`, captures frames from the existing ScreenCaptureKit `FrameStore` at a
//!   session-locked fixed resolution (1 Hz when active, 5 s fresh-capture throttle when idle
//!   while `MiniCpmRunner` keeps resending the cached frame at 1 Hz to avoid `input_mode_error`).
//! - Executes low-level tools (`click`, `long_press`, `swipe`, `input_text`, `press_key`,
//!   `open_app`, `get_current_time`, `stop`) directly via `MacInput` on a dedicated sequential
//!   blocking worker so the WebSocket loop stays responsive.

use crate::action::Action;
use crate::audio;
use crate::config::Live;
use crate::crops::{View, Whole};
use crate::frame::{Frame, FrameStore, Rect, Settle};
use crate::input::Button;
use crate::key::Key;
use crate::keys;
use crate::ledger::Ledger;
use crate::listener::ListenEv;
use crate::log::Log;
use crate::macos::input::MacInput;
use crate::minicpm_duplex::{
    self, DuplexCmd, DuplexConfig, DuplexEvent, EscalationReason, EscalationTracker, MiniCpmRunner,
    OmniFrameEncoder, ToolCallRequest, UPSTREAM_DEFAULT_JPEG_QUALITY, classify_escalation_reason,
    execute_builtin_tool, extract_confidence, format_standalone_progress, is_hybrid_model,
    is_omni_model, norm_to_screen, should_escalate_for_confidence,
};
use crate::pointer_lease::Lease;
use crate::vision::{Ask, ModelEv, Vision};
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
const HYBRID_FAILURE_COOLDOWN: Duration = Duration::from_secs(6);
const HYBRID_MAX_BACKUP_STEPS: u32 = 4;

const HYBRID_SETTLE: Settle = Settle {
    first: Duration::from_millis(260),
    quiet: Duration::from_millis(120),
    max: Duration::from_millis(700),
};

/// Optional GPT high-resolution visual backup attached in `minicpm-o-5.5-hybrid` and audio-only modes.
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

/// RAII single-flight guard ensuring only one GPT escalation executes at a time.
struct InFlightGuard(Arc<AtomicBool>);

impl InFlightGuard {
    fn try_acquire(flag: &Arc<AtomicBool>) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| Self(flag.clone()))
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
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

fn lock_unpoison<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn failure_cooldown_active(last_failure_at: &Mutex<Option<Instant>>, now: Instant) -> bool {
    lock_unpoison(last_failure_at)
        .is_some_and(|t| now.saturating_duration_since(t) < HYBRID_FAILURE_COOLDOWN)
}

fn record_failure(last_failure_at: &Mutex<Option<Instant>>) {
    *lock_unpoison(last_failure_at) = Some(Instant::now());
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

fn send_failure_event(
    cmd_tx: &mpsc::UnboundedSender<DuplexCmd>,
    event_seq: &AtomicU64,
    detail: &str,
) {
    let seq = event_seq.fetch_add(1, Ordering::Relaxed) + 1;
    let content = format!(
        "【GPT后援·失败】{}。请直接向用户说明情况，不要重复调用 escalate_to_gpt。",
        detail.trim()
    );
    let _ = cmd_tx.send(DuplexCmd::StandaloneEvent {
        event_id: Some(format!("gpt-esc-{seq}")),
        content,
    });
}

/// Programmatic sensitive-action gate protecting against accidental payment, transfer,
/// permanent deletion, uninstall, account cancellation, or irreversible sending.
/// Splits into clauses so compound instructions like `"关闭弹窗并确认支付"` cannot bypass
/// the gate via an earlier negation/close verb.
pub fn is_sensitive_action(text: &str) -> Option<&'static str> {
    let lower = text.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }

    const SENSITIVE_GROUPS: &[(&str, &[&str])] = &[
        (
            "支付/转账",
            &[
                "支付", "付款", "转账", "汇款", "打款", "下单", "结账", "扣款", "充值",
                "提现", "确认付款", "立即支付", "pay now", "checkout", "transfer", "purchase", "wire money",
            ],
        ),
        (
            "注销账号",
            &[
                "注销账号", "注销账户", "删除账号", "删除账户", "永久注销", "销户",
                "delete account", "close account", "deactivate account",
            ],
        ),
        (
            "删除/卸载",
            &[
                "永久删除", "彻底删除", "清空回收站", "格式化", "恢复出厂", "卸载",
                "wipe", "factory reset", "format disk", "uninstall", "permanent delete", "permanently delete",
            ],
        ),
        (
            "发送不可撤回消息",
            &[
                "发送邮件", "群发", "发布动态", "公开发布", "提交订单", "发送转账",
                "send email", "broadcast", "submit order", "publish post",
            ],
        ),
    ];

    const NEGATIONS: &[&str] = &["不要", "别", "不用", "无需", "取消", "拒绝", "关闭", "跳过", "阻止", "不", "don't", "do not", "cancel", "avoid", "skip", "close"];
    const AFFIRMATIVES: &[&str] = &["确认", "立即", "继续", "执行", "同意", "提交", "确定", "confirm", "proceed", "yes"];

    // Normalize conjunctions into clause boundaries so `"关闭弹窗并确认支付"` splits cleanly.
    let mut normalized = lower;
    for sep in ["并且", "然后", "以及", "同时", "但是", "并", "再", "但", "而", " and ", " then ", "，", ",", "；", ";", "。", "！", "!", "？", "?", "\n"] {
        normalized = normalized.replace(sep, "\0");
    }

    for clause in normalized.split('\0').map(str::trim).filter(|c| !c.is_empty()) {
        for &(label, keywords) in SENSITIVE_GROUPS {
            for &kw in keywords {
                if let Some(pos) = clause.find(kw) {
                    let prefix = &clause[..pos];
                    let has_negation = NEGATIONS.iter().any(|neg| {
                        prefix.rfind(neg).is_some_and(|npos| {
                            let between = &prefix[npos + neg.len()..];
                            between.chars().count() <= 6
                                && !AFFIRMATIVES.iter().any(|aff| between.contains(aff))
                        })
                    });
                    if !has_negation {
                        return Some(label);
                    }
                }
            }
        }
    }
    None
}

fn execute_mac_gpt_action(
    action: &Action,
    frame: &Frame,
    sent: (u32, u32),
    lease: &Lease,
    stop_gen: &AtomicU64,
    my_gen: u64,
) -> (bool, String) {
    let to_desktop = |sx: i32, sy: i32| frame.to_desktop(sx, sy, sent);
    let mut mac = MacInput::default();
    match action {
        Action::Click { x, y } => {
            let (px, py) = to_desktop(*x, *y);
            let mut loan = CursorLoan::begin(lease, &mut mac);
            let ok = loan.mac.move_to(px, py)
                && loan.mac.button(Button::Left, true)
                && loan.mac.button(Button::Left, false);
            loan.mark_buttons_released();
            (ok, format!("点击 ({px}, {py})"))
        }
        Action::DoubleClick { x, y } => {
            let (px, py) = to_desktop(*x, *y);
            let mut loan = CursorLoan::begin(lease, &mut mac);
            let ok = loan.mac.move_to(px, py)
                && loan.mac.button(Button::Left, true)
                && loan.mac.button(Button::Left, false)
                && {
                    std::thread::sleep(Duration::from_millis(60));
                    loan.mac.button(Button::Left, true) && loan.mac.button(Button::Left, false)
                };
            loan.mark_buttons_released();
            (ok, format!("双击 ({px}, {py})"))
        }
        Action::RightClick { x, y } => {
            let (px, py) = to_desktop(*x, *y);
            let mut loan = CursorLoan::begin(lease, &mut mac);
            let ok = loan.mac.move_to(px, py)
                && loan.mac.button(Button::Right, true)
                && loan.mac.button(Button::Right, false);
            loan.mark_buttons_released();
            (ok, format!("右键 ({px}, {py})"))
        }
        Action::Drag { x, y, to } => {
            let (px1, py1) = to_desktop(*x, *y);
            let (px2, py2) = to_desktop(to.0, to.1);
            let mut loan = CursorLoan::begin(lease, &mut mac);
            let mut ok = loan.mac.move_to(px1, py1) && loan.mac.button(Button::Left, true);
            for i in 1..=10 {
                if stop_gen.load(Ordering::SeqCst) != my_gen {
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
            loan.mark_buttons_released();
            (ok, format!("拖拽 ({px1},{py1})->({px2},{py2})"))
        }
        Action::Type { text } => {
            let mut ok = true;
            for unit in text.encode_utf16() {
                if stop_gen.load(Ordering::SeqCst) != my_gen {
                    ok = false;
                    break;
                }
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
            let loan = CursorLoan::begin(lease, &mut mac);
            let delta = if *down { -120 } else { 120 } * (*notches).max(1);
            let ok = loan.mac.move_to(px, py) && loan.mac.wheel(delta);
            (ok, format!("滚动 ({px}, {py})"))
        }
        Action::Reply { text, .. } => (true, text.clone()),
        Action::Done => (true, "已完成".into()),
        other => (false, format!("暂未在后援直执中执行的动作: {}", other.describe())),
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_gpt_escalation(
    backup: GptBackup,
    store: Arc<FrameStore>,
    lease: Arc<Lease>,
    job: EscalationJob,
    execute: bool,
    stop_gen: Arc<AtomicU64>,
    my_gen: u64,
    last_failure_at: Arc<Mutex<Option<Instant>>>,
    cmd_tx: mpsc::UnboundedSender<DuplexCmd>,
    event_seq: Arc<AtomicU64>,
    cb: Arc<dyn Fn(ListenEv) + Send + Sync>,
    _in_flight: InFlightGuard,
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
        if stop_gen.load(Ordering::SeqCst) != my_gen {
            send_progress(&cmd_tx, &event_seq, "已停止", "用户已取消后援任务");
            return;
        }
        let Some(frame) = store.latest().or_else(|| job.pre_action_frame.clone()) else {
            record_failure(&last_failure_at);
            send_failure_event(&cmd_tx, &event_seq, "未获取到高清截图");
            return;
        };
        let sent = backup.vision.size(&frame, false);
        // macOS Capture & CGEvent operate in logical points (`scale: 100` -> 1.0).
        let scale = 1.0;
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
                    let (sx, sy) = frame.from_desktop(dx as f32, dy as f32, sent);
                    let mut v = whole.closer([
                        (sx - 120).max(0),
                        (sy - 90).max(0),
                        (sx + 120).min(sent.0 as i32),
                        (sy + 90).min(sent.1 as i32),
                    ]);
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
            record_failure(&last_failure_at);
            send_failure_event(&cmd_tx, &event_seq, "已达到预算上限，跳过 GPT 后援");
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
            record_failure(&last_failure_at);
            send_failure_event(&cmd_tx, &event_seq, &e);
            cb(ListenEv::Warn(format!("GPT 后援调用失败: {e}")));
            return;
        }
        if stop_gen.load(Ordering::SeqCst) != my_gen {
            send_progress(&cmd_tx, &event_seq, "已停止", "用户已取消后援任务");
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
                let desktop_pt = frame.to_desktop(x, y, sent);
                let what = target_what.unwrap_or_else(|| job.task.clone());
                let rx = backup.vision.look_before_press(
                    frame.clone(),
                    desktop_pt,
                    what,
                    scale,
                    sent,
                    backup.ledger.clone(),
                    backup.log.clone(),
                );
                if let Ok(seen) = tokio::task::spawn_blocking(move || rx.recv_timeout(Duration::from_millis(3500))).await
                    && let Ok(crate::executor::Seen::At((rx_x, rx_y))) = seen
                {
                    let (nx, ny) = frame.from_desktop(rx_x as f32, rx_y as f32, sent);
                    action = match action {
                        Action::DoubleClick { .. } => Action::DoubleClick { x: nx, y: ny },
                        _ => Action::Click { x: nx, y: ny },
                    };
                    crop_attached = true;
                }
            }
        }
        if stop_gen.load(Ordering::SeqCst) != my_gen {
            send_progress(&cmd_tx, &event_seq, "已停止", "用户已取消后援任务");
            return;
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
            last_summary = format!("GPT 建议动作（未实际执行）: {}", action.describe());
            break;
        }
        if let Action::Type { ref text } = action
            && let Some(cat) = is_sensitive_action(text)
        {
            last_summary = format!("涉及敏感操作（{cat}），已暂停等待用户确认");
            break;
        }
        let lease_exec = lease.clone();
        let stop_exec = stop_gen.clone();
        let frame_exec = frame.clone();
        let action_exec = action.clone();
        let (ok, desc) = tokio::task::spawn_blocking(move || {
            execute_mac_gpt_action(&action_exec, &frame_exec, sent, &lease_exec, &stop_exec, my_gen)
        })
        .await
        .unwrap_or_else(|e| (false, format!("执行线程异常: {e}")));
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
}

/// RAII cursor loan using shared `crate::pointer_lease::Lease` so MiniCPM omni clicks/drags
/// borrow the user's pointer briefly, always release any held mouse buttons, and restore the
/// cursor home on completion, cancel, or error.
struct CursorLoan<'a> {
    lease: &'a Lease,
    mac: &'a mut MacInput,
    buttons_down: bool,
}

impl<'a> CursorLoan<'a> {
    fn begin(lease: &'a Lease, mac: &'a mut MacInput) -> Self {
        let cur = mac.cursor();
        lease.begin(|| cur, OMNI_POINTER_LOAN);
        Self {
            lease,
            mac,
            buttons_down: true,
        }
    }

    fn mark_buttons_released(&mut self) {
        self.buttons_down = false;
    }
}

impl Drop for CursorLoan<'_> {
    fn drop(&mut self) {
        if self.buttons_down {
            self.mac.release_but(&[], None);
        }
        if let Some((hx, hy)) = self.lease.end() {
            let _ = self.mac.move_to(hx, hy);
        }
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn resample_linear(samples: &[f32], in_rate: u32, out_rate: u32) -> Vec<f32> {
    if samples.is_empty() || in_rate == 0 || in_rate == out_rate {
        return samples.to_vec();
    }
    let ratio = in_rate as f64 / out_rate as f64;
    let out_len = ((samples.len() as f64 / ratio).ceil() as usize).max(1);
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos as usize;
        if idx + 1 < samples.len() {
            let f = (pos - idx as f64) as f32;
            out.push(samples[idx] + (samples[idx + 1] - samples[idx]) * f);
        } else {
            out.push(samples[samples.len() - 1]);
        }
    }
    out
}

/// Thread-safe 24 kHz mono float32 playback buffer backed by `cpal` default output device.
pub struct AudioPlayer {
    queue: Arc<Mutex<VecDeque<f32>>>,
    flush_gen: Arc<AtomicU64>,
    _stream: Option<cpal::Stream>,
}

impl AudioPlayer {
    pub fn open() -> (Self, Option<String>) {
        let queue = Arc::new(Mutex::new(VecDeque::<f32>::with_capacity(24_000 * 4)));
        let flush_gen = Arc::new(AtomicU64::new(0));
        match build_output_stream(queue.clone(), flush_gen.clone()) {
            Ok(stream) => (
                Self {
                    queue,
                    flush_gen,
                    _stream: Some(stream),
                },
                None,
            ),
            Err(e) => (
                Self {
                    queue,
                    flush_gen,
                    _stream: None,
                },
                Some(format!("音频输出初始化失败：{e:#}")),
            ),
        }
    }

    pub fn enqueue(&self, samples: &[f32], sample_rate: u32) {
        if samples.is_empty() {
            return;
        }
        let converted = if sample_rate > 0 && sample_rate != minicpm_duplex::OUTPUT_RATE {
            Some(resample_linear(samples, sample_rate, minicpm_duplex::OUTPUT_RATE))
        } else {
            None
        };
        let src = converted.as_deref().unwrap_or(samples);
        let mut q = lock_unpoison(&self.queue);
        for &s in src {
            if q.len() >= MAX_PLAYBACK_SAMPLES {
                q.pop_front();
            }
            q.push_back(if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 });
        }
    }

    pub fn flush(&self) {
        self.flush_gen.fetch_add(1, Ordering::SeqCst);
        let mut q = lock_unpoison(&self.queue);
        q.clear();
    }
}

fn fill_mono_chunk(
    queue: &Mutex<VecDeque<f32>>,
    flush_gen: &AtomicU64,
    seen_flush: &mut u64,
    hw_rate: f64,
    step: f64,
    frac: &mut f64,
    cur: &mut f32,
    next: &mut f32,
    scratch: &mut Vec<f32>,
    frames: usize,
) {
    scratch.clear();
    if scratch.capacity() < frames {
        scratch.reserve(frames - scratch.capacity());
    }
    let cur_flush = flush_gen.load(Ordering::SeqCst);
    if cur_flush != *seen_flush {
        *seen_flush = cur_flush;
        *frac = 0.0;
        *cur = 0.0;
        *next = 0.0;
    }

    // Lock queue ONCE per audio callback buffer rather than per sample.
    let mut g = lock_unpoison(queue);
    let same_rate = (hw_rate - minicpm_duplex::OUTPUT_RATE as f64).abs() < 1.0;
    if same_rate {
        for _ in 0..frames {
            scratch.push(g.pop_front().unwrap_or(0.0));
        }
    } else {
        for _ in 0..frames {
            while *frac >= 1.0 {
                *cur = *next;
                *next = g.pop_front().unwrap_or(0.0);
                *frac -= 1.0;
            }
            let sample = *cur + (*next - *cur) * (*frac as f32);
            *frac += step;
            scratch.push(sample);
        }
    }
}

fn build_output_stream(
    queue: Arc<Mutex<VecDeque<f32>>>,
    flush_gen: Arc<AtomicU64>,
) -> anyhow::Result<cpal::Stream> {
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
    let mut seen_flush = flush_gen.load(Ordering::SeqCst);
    let mut scratch = Vec::<f32>::with_capacity(2048);
    let err_fn = |_err| {};

    let stream = match cfg.sample_format() {
        cpal::SampleFormat::F32 => device.build_output_stream(
            cfg.into(),
            move |data: &mut [f32], _| {
                let frames = data.len() / channels;
                fill_mono_chunk(
                    &queue,
                    &flush_gen,
                    &mut seen_flush,
                    hw_rate,
                    step,
                    &mut frac,
                    &mut cur,
                    &mut next,
                    &mut scratch,
                    frames,
                );
                for (frame, &s) in data.chunks_mut(channels).zip(scratch.iter()) {
                    frame.fill(s);
                }
            },
            err_fn,
            None,
        )?,
        cpal::SampleFormat::I16 => device.build_output_stream(
            cfg.into(),
            move |data: &mut [i16], _| {
                let frames = data.len() / channels;
                fill_mono_chunk(
                    &queue,
                    &flush_gen,
                    &mut seen_flush,
                    hw_rate,
                    step,
                    &mut frac,
                    &mut cur,
                    &mut next,
                    &mut scratch,
                    frames,
                );
                for (frame, &s) in data.chunks_mut(channels).zip(scratch.iter()) {
                    let v = (s * 32767.0).clamp(-32768.0, 32767.0) as i16;
                    frame.fill(v);
                }
            },
            err_fn,
            None,
        )?,
        cpal::SampleFormat::U16 => device.build_output_stream(
            cfg.into(),
            move |data: &mut [u16], _| {
                let frames = data.len() / channels;
                fill_mono_chunk(
                    &queue,
                    &flush_gen,
                    &mut seen_flush,
                    hw_rate,
                    step,
                    &mut frac,
                    &mut cur,
                    &mut next,
                    &mut scratch,
                    frames,
                );
                for (frame, &s) in data.chunks_mut(channels).zip(scratch.iter()) {
                    let v = ((s * 0.5 + 0.5) * 65535.0).clamp(0.0, 65535.0) as u16;
                    frame.fill(v);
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
#[allow(clippy::too_many_arguments)]
pub fn execute_mac_tool(
    req: &ToolCallRequest,
    origin_x: i32,
    origin_y: i32,
    screen_w: u32,
    screen_h: u32,
    execute: bool,
    lease: &Lease,
    stop_gen: &AtomicU64,
    my_gen: u64,
) -> String {
    if let Some(builtin) = execute_builtin_tool(req) {
        return builtin;
    }
    let name = req.name.trim().to_ascii_lowercase();
    let args = &req.arguments;

    if name == "stop" || name == "stop_current_task" {
        stop_gen.fetch_add(1, Ordering::SeqCst);
        return json!({ "ok": true, "action": "stop", "message": "已停止当前操作" }).to_string();
    }

    if stop_gen.load(Ordering::SeqCst) != my_gen {
        return json!({ "ok": false, "skipped": true, "message": "操作已被用户停止" }).to_string();
    }

    let mut mac = MacInput::default();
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
                let mut loan = CursorLoan::begin(lease, &mut mac);
                if !loan.mac.move_to(px, py) {
                    return json!({ "ok": false, "error": "移动鼠标失败（请检查 macOS 辅助功能权限）", "screen": [px, py] }).to_string();
                }
                let ok = match button.as_str() {
                    "right" => loan.mac.button(Button::Right, true) && loan.mac.button(Button::Right, false),
                    "double" => {
                        let a = loan.mac.button(Button::Left, true) && loan.mac.button(Button::Left, false);
                        std::thread::sleep(Duration::from_millis(60));
                        let b = loan.mac.button(Button::Left, true) && loan.mac.button(Button::Left, false);
                        a && b
                    }
                    _ => loan.mac.button(Button::Left, true) && loan.mac.button(Button::Left, false),
                };
                loan.mark_buttons_released();
                ok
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
                let mut loan = CursorLoan::begin(lease, &mut mac);
                let ok = loan.mac.move_to(px, py) && loan.mac.button(Button::Left, true);
                let mut slept = 0u64;
                while slept < dur {
                    if stop_gen.load(Ordering::SeqCst) != my_gen {
                        break;
                    }
                    let chunk = (dur - slept).min(25);
                    std::thread::sleep(Duration::from_millis(chunk));
                    slept += chunk;
                }
                let up = loan.mac.button(Button::Left, false);
                loan.mark_buttons_released();
                (ok && stop_gen.load(Ordering::SeqCst) == my_gen, up)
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
                let mut loan = CursorLoan::begin(lease, &mut mac);
                let mut ok = loan.mac.move_to(px1, py1) && loan.mac.button(Button::Left, true);
                for i in 1..=steps {
                    if stop_gen.load(Ordering::SeqCst) != my_gen {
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
                loan.mark_buttons_released();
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
                let mut loan = CursorLoan::begin(lease, &mut mac);
                let _ = loan.mac.move_to(px, py);
                let _ = loan.mac.button(Button::Left, true);
                let _ = loan.mac.button(Button::Left, false);
                loan.mark_buttons_released();
                drop(loan);
                std::thread::sleep(Duration::from_millis(80));
            }
            let mut ok = true;
            for unit in text.encode_utf16() {
                if stop_gen.load(Ordering::SeqCst) != my_gen {
                    ok = false;
                    break;
                }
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
#[allow(clippy::too_many_arguments)]
pub async fn run_session(
    live: Live,
    key: Key,
    store: Arc<FrameStore>,
    lease: Arc<Lease>,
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
    let stop_gen = Arc::new(AtomicU64::new(0));
    let gpt_in_flight = Arc::new(AtomicBool::new(false));
    let last_failure_at = Arc::new(Mutex::new(None::<Instant>));
    let delta_emitted_this_turn = Arc::new(AtomicBool::new(false));
    let screen_meta = Arc::new(Mutex::new((0i32, 0i32, 1280u32, 720u32)));
    let esc_tracker = Arc::new(Mutex::new(EscalationTracker::default()));
    let event_seq = Arc::new(AtomicU64::new(0));

    let duplex_cfg = if omni {
        let mut enc_init = OmniFrameEncoder::default();
        let (init_w, init_h) = match store.latest() {
            Some(f) => {
                *lock_unpoison(&screen_meta) = (f.x, f.y, f.w, f.h);
                (f.w, f.h)
            }
            None => {
                let all = crate::displays::list();
                if let Some(d) = all.first() {
                    *lock_unpoison(&screen_meta) = (d.x, d.y, d.w, d.h);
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
            let (_, _, mw, mh) = *lock_unpoison(&f_meta);
            let _ = enc.lock_for_source(mw, mh);
            let mut enc_slot = Some(enc);
            let mut has_encoded = false;
            let mut last_encode = Instant::now() - ACTIVE_FRAME_INTERVAL;
            while !f_stop.load(Ordering::Relaxed) {
                let idle_ms = now_unix_ms().saturating_sub(f_act.load(Ordering::Relaxed));
                let interval = if idle_ms >= IDLE_AFTER_MS {
                    IDLE_FRAME_INTERVAL
                } else {
                    ACTIVE_FRAME_INTERVAL
                };
                if last_encode.elapsed() >= interval || !has_encoded {
                    if let Some(frame) = frame_store.latest() {
                        *lock_unpoison(&f_meta) = (frame.x, frame.y, frame.w, frame.h);
                        if let Some(mut e) = enc_slot.take() {
                            let res = tokio::task::spawn_blocking(move || {
                                let encoded = e.encode_frame(&frame);
                                (e, encoded)
                            })
                            .await;
                            match res {
                                Ok((e, encoded)) => {
                                    enc_slot = Some(e);
                                    if let Ok((b64, _bytes, _sz)) = encoded {
                                        let _ = frame_tx.send(DuplexCmd::VideoFrame(b64));
                                        last_encode = Instant::now();
                                        has_encoded = true;
                                    }
                                }
                                Err(_) => break,
                            }
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        });
    }

    let (player, player_err) = AudioPlayer::open();
    let player = Arc::new(player);
    let cb = Arc::new(on_event);
    if let Some(err) = player_err {
        cb(ListenEv::Warn(err));
    }

    // Dedicated sequential tool execution worker so `execute_mac_tool` never blocks the WS loop.
    let (tool_tx, mut tool_rx) = mpsc::unbounded_channel::<(ToolCallRequest, u64)>();
    {
        let store_w = store.clone();
        let lease_w = lease.clone();
        let meta_w = screen_meta.clone();
        let stop_w = stop_gen.clone();
        let in_flight_w = gpt_in_flight.clone();
        let fail_at_w = last_failure_at.clone();
        let tracker_w = esc_tracker.clone();
        let cmd_w = cmd_tx.clone();
        let seq_w = event_seq.clone();
        let cb_w = cb.clone();
        let backup_w = backup.clone();
        tokio::spawn(async move {
            while let Some((req, my_gen)) = tool_rx.recv().await {
                if stop_w.load(Ordering::SeqCst) != my_gen {
                    let _ = cmd_w.send(DuplexCmd::ToolResult {
                        tool_call_id: req.tool_call_id,
                        content: json!({ "ok": false, "skipped": true, "message": "操作已被用户停止" }).to_string(),
                    });
                    continue;
                }
                // Refresh screen_meta from latest frame before computing click coords.
                if let Some(f) = store_w.latest() {
                    *lock_unpoison(&meta_w) = (f.x, f.y, f.w, f.h);
                }
                let (ox, oy, sw, sh) = *lock_unpoison(&meta_w);
                let tname = req.name.trim().to_ascii_lowercase();
                let reason_hint = json_str(&req.arguments, "reason");
                let task_hint = json_str(&req.arguments, "task");
                let text_hint = req.arguments.get("text").and_then(Value::as_str).unwrap_or("");
                let combined = format!("{reason_hint} {task_hint} {text_hint}");

                // Audio-only mode: route `run_desktop_task` to GPT backup.
                if !omni && tname == "run_desktop_task" {
                    if let Some(bk) = backup_w.clone() {
                        if let Some(cat) = is_sensitive_action(&combined) {
                            let _ = cmd_w.send(DuplexCmd::ToolResult {
                                tool_call_id: req.tool_call_id,
                                content: json!({
                                    "ok": false,
                                    "needs_confirm": true,
                                    "category": cat,
                                    "message": format!("涉及敏感操作（{cat}），请先口头向用户确认后再执行")
                                })
                                .to_string(),
                            });
                            continue;
                        }
                        if failure_cooldown_active(&fail_at_w, Instant::now()) {
                            let _ = cmd_w.send(DuplexCmd::ToolResult {
                                tool_call_id: req.tool_call_id,
                                content: json!({
                                    "ok": false,
                                    "skipped": true,
                                    "message": "GPT 后援失败冷却中，请稍后再试"
                                })
                                .to_string(),
                            });
                            continue;
                        }
                        let Some(guard) = InFlightGuard::try_acquire(&in_flight_w) else {
                            let _ = cmd_w.send(DuplexCmd::ToolResult {
                                tool_call_id: req.tool_call_id,
                                content: json!({
                                    "ok": false,
                                    "skipped": true,
                                    "message": "GPT 后援正在操作中，请等待完成"
                                })
                                .to_string(),
                            });
                            continue;
                        };
                        let _ = cmd_w.send(DuplexCmd::ToolResult {
                            tool_call_id: req.tool_call_id,
                            content: json!({ "ok": true, "status": "dispatched" }).to_string(),
                        });
                        let job = EscalationJob {
                            task: if task_hint.is_empty() {
                                "执行用户请求的桌面任务".into()
                            } else {
                                task_hint
                            },
                            reason: EscalationReason::ComplexPlan,
                            context: String::new(),
                            hint_px: None,
                            pre_action_frame: store_w.latest(),
                            plan_only: false,
                            from_missed_click: false,
                        };
                        tokio::spawn(run_gpt_escalation(
                            bk,
                            store_w.clone(),
                            lease_w.clone(),
                            job,
                            execute,
                            stop_w.clone(),
                            my_gen,
                            fail_at_w.clone(),
                            cmd_w.clone(),
                            seq_w.clone(),
                            cb_w.clone(),
                            guard,
                        ));
                    } else {
                        let _ = cmd_w.send(DuplexCmd::ToolResult {
                            tool_call_id: req.tool_call_id,
                            content: json!({ "ok": false, "error": "未配置 GPT 后援，无法执行桌面任务" }).to_string(),
                        });
                    }
                    continue;
                }

                // Programmatic sensitive-action gate.
                if matches!(
                    tname.as_str(),
                    "click" | "tap" | "long_press" | "input_text" | "type_text" | "escalate_to_gpt"
                ) && let Some(cat) = is_sensitive_action(&combined)
                {
                    let _ = cmd_w.send(DuplexCmd::ToolResult {
                        tool_call_id: req.tool_call_id,
                        content: json!({
                            "ok": false,
                            "needs_confirm": true,
                            "category": cat,
                            "message": format!("涉及敏感操作（{cat}），已拦截执行，请先口头向用户确认")
                        })
                        .to_string(),
                    });
                    continue;
                }

                // Explicit hybrid escalation (`escalate_to_gpt`).
                if hybrid && tname == "escalate_to_gpt" {
                    let reason_raw = json_str(&req.arguments, "reason");
                    let context = json_str(&req.arguments, "context");
                    let plan_only = req.arguments.get("plan_only").and_then(Value::as_bool).unwrap_or(false);
                    let reason = classify_escalation_reason(&reason_raw);
                    let hint_px = json_num(&req.arguments, "x")
                        .zip(json_num(&req.arguments, "y"))
                        .map(|(nx, ny)| norm_to_screen(nx, ny, ox, oy, sw, sh));
                    let now = Instant::now();
                    if failure_cooldown_active(&fail_at_w, now) {
                        let _ = cmd_w.send(DuplexCmd::ToolResult {
                            tool_call_id: req.tool_call_id,
                            content: json!({ "ok": false, "skipped": true, "message": "GPT 后援刚调用失败，冷却中请稍后再试" }).to_string(),
                        });
                        continue;
                    }
                    let Some(guard) = InFlightGuard::try_acquire(&in_flight_w) else {
                        let _ = cmd_w.send(DuplexCmd::ToolResult {
                            tool_call_id: req.tool_call_id,
                            content: json!({ "ok": false, "skipped": true, "message": "GPT 后援正在操作中，请等待完成" }).to_string(),
                        });
                        continue;
                    };
                    let claimed = lock_unpoison(&tracker_w).try_claim(reason, now);
                    if !claimed {
                        drop(guard);
                        let _ = cmd_w.send(DuplexCmd::ToolResult {
                            tool_call_id: req.tool_call_id,
                            content: json!({ "ok": false, "skipped": true, "message": "刚刚已呼叫过 GPT 后援，请等待当前结果" }).to_string(),
                        });
                        continue;
                    }
                    let _ = cmd_w.send(DuplexCmd::ToolResult {
                        tool_call_id: req.tool_call_id,
                        content: json!({
                            "ok": true,
                            "status": "escalated",
                            "reason": reason.as_str(),
                            "message": "已升级呼叫 GPT 高清视觉后援，完成后将同步进度"
                        })
                        .to_string(),
                    });
                    if let Some(bk) = backup_w.clone() {
                        let job = EscalationJob {
                            task: if task_hint.is_empty() { "协助精准定位并完成当前操作".into() } else { task_hint },
                            reason,
                            context,
                            hint_px,
                            pre_action_frame: store_w.latest(),
                            plan_only,
                            from_missed_click: matches!(reason, EscalationReason::NoChange | EscalationReason::MissedClick),
                        };
                        tokio::spawn(run_gpt_escalation(
                            bk,
                            store_w.clone(),
                            lease_w.clone(),
                            job,
                            execute,
                            stop_w.clone(),
                            my_gen,
                            fail_at_w.clone(),
                            cmd_w.clone(),
                            seq_w.clone(),
                            cb_w.clone(),
                            guard,
                        ));
                    }
                    continue;
                }

                let is_gui_action = matches!(
                    tname.as_str(),
                    "click" | "tap" | "long_press" | "swipe" | "drag" | "input_text" | "type_text" | "press_key"
                );
                if is_gui_action && in_flight_w.load(Ordering::SeqCst) {
                    let _ = cmd_w.send(DuplexCmd::ToolResult {
                        tool_call_id: req.tool_call_id,
                        content: json!({
                            "ok": false,
                            "skipped": true,
                            "message": "GPT 后援正在操作中，请等待完成"
                        })
                        .to_string(),
                    });
                    continue;
                }

                let is_press = matches!(tname.as_str(), "click" | "tap" | "long_press");
                let norm_xy = json_num(&req.arguments, "x").zip(json_num(&req.arguments, "y"));

                // Trigger #2: low coordinate confidence / small or dense UI -> escalate BEFORE pressing.
                // Never fall through to a blind click if escalation cannot be claimed.
                if hybrid && is_press {
                    let conf = extract_confidence(&req.arguments);
                    if let Some(reason) = should_escalate_for_confidence(conf, &reason_hint) {
                        let now = Instant::now();
                        let guard = (!failure_cooldown_active(&fail_at_w, now))
                            .then(|| InFlightGuard::try_acquire(&in_flight_w))
                            .flatten();
                        let claimed = guard
                            .is_some()
                            && lock_unpoison(&tracker_w).try_claim(reason, now);
                        if claimed
                            && let (Some(g), Some(bk)) = (guard, backup_w.clone())
                        {
                            let hint_px = norm_xy.map(|(nx, ny)| norm_to_screen(nx, ny, ox, oy, sw, sh));
                            let _ = cmd_w.send(DuplexCmd::ToolResult {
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
                                pre_action_frame: store_w.latest(),
                                plan_only: false,
                                from_missed_click: false,
                            };
                            tokio::spawn(run_gpt_escalation(
                                bk,
                                store_w.clone(),
                                lease_w.clone(),
                                job,
                                execute,
                                stop_w.clone(),
                                my_gen,
                                fail_at_w.clone(),
                                cmd_w.clone(),
                                seq_w.clone(),
                                cb_w.clone(),
                                g,
                            ));
                        } else {
                            let _ = cmd_w.send(DuplexCmd::ToolResult {
                                tool_call_id: req.tool_call_id,
                                content: json!({
                                    "ok": false,
                                    "skipped": true,
                                    "message": "目标置信度过低且后援冷却中，已跳过点击以防误触"
                                })
                                .to_string(),
                            });
                        }
                        continue;
                    }
                }

                let before_frame = (hybrid && is_press && execute).then(|| store_w.latest()).flatten();
                let action_started = Instant::now();
                let req_exec = req.clone();
                let lease_exec = lease_w.clone();
                let stop_exec = stop_w.clone();
                let content = tokio::task::spawn_blocking(move || {
                    execute_mac_tool(&req_exec, ox, oy, sw, sh, execute, &lease_exec, &stop_exec, my_gen)
                })
                .await
                .unwrap_or_else(|e| json!({ "ok": false, "error": format!("工具执行线程异常: {e}") }).to_string());
                let _ = cmd_w.send(DuplexCmd::ToolResult {
                    tool_call_id: req.tool_call_id,
                    content,
                });

                // Trigger #1: after a real press, settle and check frame diff; if unchanged, escalate.
                if let (Some(before), Some(bk)) = (before_frame, backup_w.clone())
                    && hybrid
                {
                    let store_chk = store_w.clone();
                    let lease_chk = lease_w.clone();
                    let tracker_chk = tracker_w.clone();
                    let cmd_chk = cmd_w.clone();
                    let seq_chk = seq_w.clone();
                    let cb_chk = cb_w.clone();
                    let stop_chk = stop_w.clone();
                    let in_flight_chk = in_flight_w.clone();
                    let fail_at_chk = fail_at_w.clone();
                    let target_px = norm_xy.map(|(nx, ny)| norm_to_screen(nx, ny, ox, oy, sw, sh));
                    tokio::spawn(async move {
                        let store_settle = store_chk.clone();
                        let stop_settle = stop_chk.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            store_settle.settle(
                                action_started,
                                HYBRID_SETTLE,
                                || stop_settle.load(Ordering::SeqCst) != my_gen,
                            )
                        })
                        .await;
                        if stop_chk.load(Ordering::SeqCst) != my_gen || in_flight_chk.load(Ordering::SeqCst) {
                            return;
                        }
                        let Some(after) = store_chk.latest() else { return };
                        if after.at <= before.at {
                            return;
                        }
                        let screen_changed = store_chk.differs(&before, &after, Instant::now());
                        let region_changed = match target_px {
                            // `region_changed` expects desktop coordinates directly.
                            Some((dx, dy)) => store_chk.region_changed(
                                &before,
                                &after,
                                Rect::around(dx, dy, 96, 96),
                            ),
                            None => screen_changed,
                        };
                        let now = Instant::now();
                        let maybe_reason = lock_unpoison(&tracker_chk).observe_action_result(
                            true,
                            norm_xy,
                            screen_changed,
                            region_changed,
                            now,
                        );
                        if let Some(reason) = maybe_reason {
                            if failure_cooldown_active(&fail_at_chk, now) {
                                return;
                            }
                            let Some(guard) = InFlightGuard::try_acquire(&in_flight_chk) else {
                                return;
                            };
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
                            run_gpt_escalation(
                                bk,
                                store_chk,
                                lease_chk,
                                job,
                                execute,
                                stop_chk,
                                my_gen,
                                fail_at_chk,
                                cmd_chk,
                                seq_chk,
                                cb_chk,
                                guard,
                            )
                            .await;
                        }
                    });
                }
            }
        });
    }

    let player_ev = player.clone();
    let act_ev = last_activity.clone();
    let stop_ev = stop_gen.clone();
    let delta_ev = delta_emitted_this_turn.clone();
    let cb_ev = cb.clone();
    let f_stop_ev = frame_stop.clone();
    let cmd_ev = cmd_tx.clone();

    let runner = MiniCpmRunner { cfg: duplex_cfg, key };
    runner
        .run(audio_rx, audio::RATE, cmd_rx, stop_rx, move |ev| match ev {
            DuplexEvent::SessionCreated { connect_ms, .. } => {
                act_ev.store(now_unix_ms(), Ordering::Relaxed);
                delta_ev.store(false, Ordering::SeqCst);
                cb_ev(ListenEv::Up { ms: connect_ms, sees: omni });
            }
            DuplexEvent::SpokenDelta {
                text,
                audio_pcm_f32,
                sample_rate,
                ..
            } => {
                act_ev.store(now_unix_ms(), Ordering::Relaxed);
                if let Some(pcm) = audio_pcm_f32 {
                    player_ev.enqueue(&pcm, sample_rate);
                }
                if !text.is_empty() {
                    delta_ev.store(true, Ordering::SeqCst);
                    cb_ev(ListenEv::Said(text));
                }
            }
            DuplexEvent::SpokenEnd {
                full_text,
                turn_done,
                ..
            } => {
                if turn_done {
                    act_ev.store(now_unix_ms(), Ordering::Relaxed);
                    let already_emitted = delta_ev.swap(false, Ordering::SeqCst);
                    if !already_emitted
                        && let Some(t) = full_text.filter(|s| !s.trim().is_empty())
                    {
                        cb_ev(ListenEv::Said(t));
                    }
                }
            }
            DuplexEvent::Interrupt => {
                act_ev.store(now_unix_ms(), Ordering::Relaxed);
                delta_ev.store(false, Ordering::SeqCst);
                player_ev.flush();
            }
            DuplexEvent::ToolCall(req) => {
                act_ev.store(now_unix_ms(), Ordering::Relaxed);
                let tname = req.name.trim().to_ascii_lowercase();
                if tname == "stop" || tname == "stop_current_task" {
                    stop_ev.fetch_add(1, Ordering::SeqCst);
                    let _ = cmd_ev.send(DuplexCmd::ToolResult {
                        tool_call_id: req.tool_call_id,
                        content: json!({ "ok": true, "action": "stop", "message": "已停止当前操作" }).to_string(),
                    });
                    return;
                }
                let my_gen = stop_ev.load(Ordering::SeqCst);
                let _ = tool_tx.send((req, my_gen));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitive_gate_blocks_compound_bypass_and_allows_negations() {
        assert!(is_sensitive_action("确认支付").is_some());
        assert!(is_sensitive_action("关闭弹窗并确认支付").is_some());
        assert!(is_sensitive_action("点击确认按钮然后转账").is_some());
        assert!(is_sensitive_action("永久删除这个文件").is_some());
        assert!(is_sensitive_action("注销账户").is_some());
        assert!(is_sensitive_action("卸载应用").is_some());
        assert!(is_sensitive_action("发送邮件给所有人").is_some());

        assert!(is_sensitive_action("不要支付").is_none());
        assert!(is_sensitive_action("取消转账").is_none());
        assert!(is_sensitive_action("关闭支付弹窗").is_none());
        assert!(is_sensitive_action("点击确认按钮").is_none());
        assert!(is_sensitive_action("打开微信").is_none());
    }

    #[test]
    fn resampler_handles_matching_and_different_rates() {
        let s = vec![0.0f32, 0.5, 1.0, 0.5];
        assert_eq!(resample_linear(&s, 24_000, 24_000), s);
        let up = resample_linear(&vec![0.5f32; 160], 16_000, 24_000);
        assert_eq!(up.len(), 240);
        assert!(up.iter().all(|v| (*v - 0.5).abs() < 1e-4));
    }

    #[test]
    fn inflight_guard_enforces_single_flight() {
        let flag = Arc::new(AtomicBool::new(false));
        let g1 = InFlightGuard::try_acquire(&flag);
        assert!(g1.is_some());
        assert!(InFlightGuard::try_acquire(&flag).is_none());
        drop(g1);
        assert!(InFlightGuard::try_acquire(&flag).is_some());
    }
}
