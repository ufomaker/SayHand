//! macOS TCC permission checks and user-friendly Chinese guidance.
#![allow(dead_code)]

use crate::macos::bridge;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const PROMPT_COOLDOWN: Duration = Duration::from_secs(3);
static LAST_PROMPT: Mutex<Option<Instant>> = Mutex::new(None);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub screen_capture: bool,
    pub accessibility: bool,
    pub input_monitoring: bool,
    pub microphone: bool,
}

impl Status {
    pub fn ok_for_execute(&self) -> bool {
        self.screen_capture && self.accessibility
    }

    pub fn format_lines(&self) -> Vec<String> {
        let mark = |ok: bool| if ok { "已授权" } else { "未授权" };
        vec![
            format!("屏幕录制：{}", mark(self.screen_capture)),
            format!("辅助功能：{}", mark(self.accessibility)),
            format!("输入监控：{}", mark(self.input_monitoring)),
            format!("麦克风：{}", mark(self.microphone)),
        ]
    }

    pub fn missing_input_names(&self) -> Vec<&'static str> {
        let mut names = vec![];
        if !self.accessibility {
            names.push("辅助功能（无障碍）");
        }
        if !self.input_monitoring {
            names.push("输入监控");
        }
        names
    }
}

pub fn is_accessibility_trusted() -> bool {
    unsafe { bridge::sh_is_accessibility_trusted(false) }
}

pub fn is_screen_capture_granted() -> bool {
    unsafe { bridge::sh_preflight_screen_capture() }
}

pub fn is_input_monitoring_granted() -> bool {
    unsafe { bridge::sh_preflight_listen_event() }
}

pub fn is_microphone_granted() -> bool {
    // AVAuthorizationStatusAuthorized == 3
    unsafe { bridge::sh_microphone_auth_status() == 3 }
}

pub fn check() -> Status {
    Status {
        screen_capture: is_screen_capture_granted(),
        accessibility: is_accessibility_trusted(),
        input_monitoring: is_input_monitoring_granted(),
        microphone: is_microphone_granted(),
    }
}

pub fn print_guidance(status: &Status, _need_execute: bool) {
    let mut missing = vec![];
    if !status.accessibility {
        missing.push("系统设置 → 隐私与安全性 → 辅助功能（无障碍）");
    }
    if !status.input_monitoring {
        missing.push("系统设置 → 隐私与安全性 → 输入监控");
    }
    if !status.screen_capture {
        missing.push("系统设置 → 隐私与安全性 → 录屏与系统录音（屏幕录制）");
    }
    if !status.microphone {
        missing.push("系统设置 → 隐私与安全性 → 麦克风");
    }
    if missing.is_empty() {
        return;
    }
    println!("macOS 权限提示：请为 SayHand（或当前终端 / IDE）开启以下权限，并点击「重试」或重启程序：");
    for item in missing {
        println!("  - {item}");
    }
}

fn should_prompt(force: bool) -> bool {
    let mut last = LAST_PROMPT.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    if !force && last.is_some_and(|t| now.duration_since(t) < PROMPT_COOLDOWN) {
        return false;
    }
    *last = Some(now);
    true
}

/// Proactively trigger macOS system permission prompts for any missing TCC permissions.
/// `CGEventTapCreate` always requires Accessibility even in record-only mode, so all 4
/// permissions are checked unconditionally. Set `force = true` on app launch or explicit retry.
pub fn prompt_missing(force: bool) -> Status {
    let mut status = check();
    if cfg!(test) {
        return status;
    }
    if (!status.accessibility || !status.input_monitoring || !status.screen_capture || !status.microphone)
        && should_prompt(force)
    {
        if !status.accessibility {
            let _ = unsafe { bridge::sh_is_accessibility_trusted(true) };
        }
        if !status.input_monitoring {
            let _ = unsafe { bridge::sh_request_listen_event() };
        }
        if !status.screen_capture {
            let _ = unsafe { bridge::sh_request_screen_capture() };
        }
        if !status.microphone {
            let _ = unsafe { bridge::sh_request_microphone_access() };
        }
        status = check();
    }
    if !status.accessibility || !status.input_monitoring || !status.screen_capture || !status.microphone {
        print_guidance(&status, true);
    }
    status
}

/// Belt-and-suspenders prompt helper called when `CGEventTapCreate` fails.
pub fn ensure_input_tap_permissions() -> Status {
    if cfg!(test) {
        return check();
    }
    let status = check();
    if !status.accessibility {
        let _ = unsafe { bridge::sh_is_accessibility_trusted(true) };
    }
    if !status.input_monitoring {
        let _ = unsafe { bridge::sh_request_listen_event() };
    }
    check()
}

pub fn check_and_warn(execute: bool) -> Status {
    let status = check();
    if !status.screen_capture || !status.accessibility || !status.input_monitoring || !status.microphone {
        print_guidance(&status, execute);
    }
    status
}

pub fn open_screen_capture_settings() {
    bridge::open_privacy_pane("Privacy_ScreenCapture");
}

pub fn open_accessibility_settings() {
    bridge::open_privacy_pane("Privacy_Accessibility");
}

pub fn open_input_monitoring_settings() {
    bridge::open_privacy_pane("Privacy_ListenEvent");
}

pub fn open_microphone_settings() {
    bridge::open_privacy_pane("Privacy_Microphone");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_status_formats_clearly() {
        let ok = Status { screen_capture: true, accessibility: true, input_monitoring: true, microphone: true };
        assert!(ok.ok_for_execute());
        assert!(ok.missing_input_names().is_empty());
        assert_eq!(
            ok.format_lines(),
            vec!["屏幕录制：已授权", "辅助功能：已授权", "输入监控：已授权", "麦克风：已授权"]
        );

        let missing = Status { screen_capture: false, accessibility: false, input_monitoring: true, microphone: false };
        assert!(!missing.ok_for_execute());
        assert_eq!(missing.missing_input_names(), vec!["辅助功能（无障碍）"]);
        assert_eq!(missing.format_lines()[0], "屏幕录制：未授权");
        assert_eq!(missing.format_lines()[1], "辅助功能：未授权");
        assert_eq!(missing.format_lines()[3], "麦克风：未授权");

        let both = Status { screen_capture: true, accessibility: false, input_monitoring: false, microphone: true };
        assert_eq!(both.missing_input_names(), vec!["辅助功能（无障碍）", "输入监控"]);
    }

    #[test]
    fn prompt_helpers_return_cleanly_under_test() {
        let _s1 = prompt_missing(true);
        let _s2 = prompt_missing(false);
        let _s3 = ensure_input_tap_permissions();
    }
}
