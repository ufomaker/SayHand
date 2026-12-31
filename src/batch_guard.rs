//! 5-gate micro-batch safety guard and `[NOT_EXECUTED]` receipt formatter.
//! Adapted from AirCue's ActionBatch discipline for SayHand's streaming `act(steps:[...])` queue.
use crate::action::Action;
use crate::executor::ANY_WINDOW;
use crate::progress::ProgressTier;

/// Maximum actions allowed in one chained micro-batch (including the first running step).
pub const MAX_BATCH_STEPS: usize = 4;
/// Strict production cap on pointer clicks per micro-batch: only the first step may click.
pub const MAX_BATCH_CLICKS: usize = 1;

const SENSITIVE_KEYWORDS: &[&str] = &[
    "password",
    "passcode",
    "passwd",
    "pin",
    "otp",
    "cvv",
    "密码",
    "验证码",
    "支付",
    "付款",
    "转账",
    "确认删除",
    "永久删除",
];

/// Policy governing micro-batch admission and runtime circuit breaking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatchPolicy {
    pub max_steps: usize,
    pub strict_single_click: bool,
    pub break_on_noop_click: bool,
    pub break_on_window_change: bool,
}

impl BatchPolicy {
    pub const fn production() -> Self {
        Self { max_steps: MAX_BATCH_STEPS, strict_single_click: true, break_on_noop_click: true, break_on_window_change: true }
    }

    /// Simulation and upstream unit tests deliberately exercise multi-click and longer lists (`agent_tests.rs`).
    pub const fn for_agent(is_sim_or_test: bool) -> Self {
        if is_sim_or_test {
            Self { max_steps: usize::MAX, strict_single_click: false, break_on_noop_click: false, break_on_window_change: false }
        } else {
            Self::production()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchReject {
    TooLong,
    SecondaryClick,
    DestructiveOrUnsafe(&'static str),
    SensitiveContext(&'static str),
}

impl BatchReject {
    pub fn reason(self) -> &'static str {
        match self {
            Self::TooLong => "batch exceeded max 4 steps",
            Self::SecondaryClick => "only the first step in a micro-batch may click",
            Self::DestructiveOrUnsafe(why) => why,
            Self::SensitiveContext(why) => why,
        }
    }
}

pub fn is_click(action: &Action) -> bool {
    matches!(action, Action::Click { .. } | Action::DoubleClick { .. } | Action::RightClick { .. })
}

pub fn is_submit_hotkey(action: &Action) -> bool {
    matches!(action, Action::Hotkey { keys } if normalized_tokens(keys).iter().any(|k| matches!(k.as_str(), "enter" | "return")))
}

fn normalized_tokens(keys: &str) -> Vec<String> {
    keys.to_ascii_lowercase()
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| match s {
            "command" | "super" | "meta" | "win" => "cmd".to_string(),
            "control" => "ctrl".to_string(),
            "option" => "alt".to_string(),
            "del" => "delete".to_string(),
            "return" => "enter".to_string(),
            other => other.to_string(),
        })
        .collect()
}

pub fn is_destructive_hotkey(keys: &str) -> bool {
    let mut tokens = normalized_tokens(keys);
    tokens.sort();
    let joined = tokens.join("+");
    matches!(
        joined.as_str(),
        "alt+f4"
            | "cmd+q"
            | "ctrl+q"
            | "cmd+w"
            | "ctrl+w"
            | "delete+shift"
            | "ctrl+delete+shift"
            | "backspace+cmd"
            | "alt+ctrl+delete"
    )
}

pub fn is_sensitive_target(target_what: Option<&str>, _action: &Action) -> bool {
    let Some(what) = target_what else { return false };
    let lower = what.to_ascii_lowercase();
    SENSITIVE_KEYWORDS.iter().any(|kw| lower.contains(kw))
}

/// Gates 1–4 evaluated before pushing a follow-up step onto `Acting.queue`.
pub fn check_enqueue(
    policy: BatchPolicy,
    executed_plus_running: usize,
    click_count: usize,
    prev_was_submit: bool,
    action: &Action,
    target_what: Option<&str>,
) -> Result<(), BatchReject> {
    // Gate 1: hard cap on chained micro-batch length.
    if executed_plus_running >= policy.max_steps {
        return Err(BatchReject::TooLong);
    }

    // Gate 2: in production, only step 1 may click (subsequent clicks need a fresh screenshot).
    if policy.strict_single_click && is_click(action) && (click_count >= MAX_BATCH_CLICKS || executed_plus_running > 0) {
        return Err(BatchReject::SecondaryClick);
    }

    // Gate 3: ban chaining drag/hold/release/open_app, destructive hotkeys, or typing right after Enter submit.
    match action {
        Action::Drag { .. } => return Err(BatchReject::DestructiveOrUnsafe("drag cannot be chained in micro-batch")),
        Action::Hold { .. } | Action::Release => return Err(BatchReject::DestructiveOrUnsafe("hold/release cannot be chained in micro-batch")),
        Action::OpenApp { .. } => return Err(BatchReject::DestructiveOrUnsafe("open_app must run standalone")),
        Action::Hotkey { keys } if is_destructive_hotkey(keys) => {
            return Err(BatchReject::DestructiveOrUnsafe("destructive hotkey cannot be chained in micro-batch"));
        }
        Action::Type { .. } if prev_was_submit => {
            return Err(BatchReject::DestructiveOrUnsafe("typing after submit hotkey requires a fresh look"));
        }
        _ => {}
    }

    // Gate 4: never chain clicks/typing/hotkeys into password/payment/permanent-delete surfaces.
    if is_sensitive_target(target_what, action)
        && matches!(action, Action::Type { .. } | Action::Hotkey { .. } | Action::Click { .. } | Action::DoubleClick { .. } | Action::RightClick { .. })
    {
        return Err(BatchReject::SensitiveContext("sensitive_or_password_field"));
    }

    Ok(())
}

/// Gate 5: runtime circuit breaker checked after each step completes before dispatching the queued tail.
pub fn runtime_break_reason(
    policy: BatchPolicy,
    completed_action: Option<&Action>,
    completed_progress: ProgressTier,
    prev_front: u64,
    cur_front: u64,
    next_action: &Action,
    practice: bool,
) -> Option<&'static str> {
    if practice {
        return None;
    }
    let next_is_keyboard = matches!(next_action, Action::Type { .. } | Action::Hotkey { .. });
    if policy.break_on_window_change
        && prev_front != ANY_WINDOW
        && prev_front != 0
        && cur_front != 0
        && cur_front != prev_front
        && next_is_keyboard
    {
        return Some("foreground window changed before keyboard step");
    }
    if policy.break_on_noop_click
        && completed_action.is_some_and(is_click)
        && completed_progress == ProgressTier::DispatchedOnly
        && next_is_keyboard
    {
        return Some("previous click produced no visual change (dispatched_only)");
    }
    None
}

/// Explicit receipt format so the model never hallucinates that skipped tail steps succeeded.
pub fn format_not_executed(action_desc: &str, reason: &str) -> String {
    format!("[NOT_EXECUTED] {action_desc} ({reason})")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(x: i32, y: i32) -> Action {
        Action::Click { x, y }
    }

    #[test]
    fn allows_safe_search_form_micro_batch() {
        let policy = BatchPolicy::production();
        // step 1 already running: click(search box) -> ctrl+a -> type -> enter (4 total)
        assert_eq!(check_enqueue(policy, 1, 1, false, &Action::Hotkey { keys: "ctrl+a".into() }, None), Ok(()));
        assert_eq!(check_enqueue(policy, 2, 1, false, &Action::Type { text: "玫瑰".into() }, Some("search input")), Ok(()));
        assert_eq!(check_enqueue(policy, 3, 1, false, &Action::Hotkey { keys: "enter".into() }, None), Ok(()));
    }

    #[test]
    fn gate1_caps_batch_at_four_steps() {
        let policy = BatchPolicy::production();
        let err = check_enqueue(policy, 4, 1, false, &Action::Hotkey { keys: "enter".into() }, None);
        assert_eq!(err, Err(BatchReject::TooLong));
    }

    #[test]
    fn gate2_blocks_secondary_clicks_in_production() {
        let prod = BatchPolicy::production();
        assert_eq!(check_enqueue(prod, 1, 1, false, &click(200, 200), None), Err(BatchReject::SecondaryClick));
        assert_eq!(check_enqueue(prod, 1, 0, false, &click(200, 200), None), Err(BatchReject::SecondaryClick));
        let test_policy = BatchPolicy::for_agent(true);
        assert_eq!(check_enqueue(test_policy, 1, 1, false, &click(200, 200), None), Ok(()));
    }

    #[test]
    fn gate3_blocks_unsafe_chaining_and_post_submit_typing() {
        let p = BatchPolicy::production();
        assert!(matches!(check_enqueue(p, 1, 1, false, &Action::Drag { x: 1, y: 1, to: (9, 9) }, None), Err(BatchReject::DestructiveOrUnsafe(_))));
        assert!(matches!(check_enqueue(p, 1, 1, false, &Action::OpenApp { name: "WeChat".into() }, None), Err(BatchReject::DestructiveOrUnsafe(_))));
        assert!(matches!(check_enqueue(p, 1, 1, false, &Action::Hotkey { keys: "Alt+F4".into() }, None), Err(BatchReject::DestructiveOrUnsafe(_))));
        assert!(matches!(check_enqueue(p, 1, 1, false, &Action::Hotkey { keys: "ctrl+shift+del".into() }, None), Err(BatchReject::DestructiveOrUnsafe(_))));
        assert!(matches!(check_enqueue(p, 2, 1, true, &Action::Type { text: "after".into() }, None), Err(BatchReject::DestructiveOrUnsafe(_))));
    }

    #[test]
    fn gate4_blocks_sensitive_password_and_payment_fields() {
        let p = BatchPolicy::production();
        assert_eq!(
            check_enqueue(p, 1, 1, false, &Action::Type { text: "secret".into() }, Some("密码输入框")),
            Err(BatchReject::SensitiveContext("sensitive_or_password_field"))
        );
        assert_eq!(
            check_enqueue(p, 1, 1, false, &Action::Hotkey { keys: "enter".into() }, Some("确认支付")),
            Err(BatchReject::SensitiveContext("sensitive_or_password_field"))
        );
    }

    #[test]
    fn gate5_breaks_on_window_jump_or_noop_click() {
        let p = BatchPolicy::production();
        let next = Action::Type { text: "hello".into() };
        let c = click(100, 100);
        assert!(runtime_break_reason(p, Some(&c), ProgressTier::Substantive, 10, 20, &next, false).is_some());
        assert!(runtime_break_reason(p, Some(&c), ProgressTier::DispatchedOnly, 10, 10, &next, false).is_some());
        assert_eq!(runtime_break_reason(p, Some(&c), ProgressTier::ControlOnly, 10, 10, &next, false), None);
        assert_eq!(runtime_break_reason(p, Some(&c), ProgressTier::Substantive, 10, 10, &next, false), None);
        assert_eq!(runtime_break_reason(p, Some(&c), ProgressTier::DispatchedOnly, 10, 20, &next, true), None);
    }

    #[test]
    fn not_executed_receipt_format_is_explicit() {
        assert_eq!(
            format_not_executed("hotkey(\"enter\")", "previous click produced no visual change (dispatched_only)"),
            "[NOT_EXECUTED] hotkey(\"enter\") (previous click produced no visual change (dispatched_only))"
        );
    }
}
