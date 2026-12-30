//! Lightweight Android self-check diagnostics for v0.3.0 unified core.

use crate::android::{displays, permissions};
use crate::{capture, wincrypt};
use serde::Serialize;
use serde_json::json;
use std::sync::{Mutex, OnceLock};

static FILES_DIR: OnceLock<Mutex<String>> = OnceLock::new();

pub fn set_files_dir(dir: String) {
    let lock = FILES_DIR.get_or_init(|| Mutex::new(String::new()));
    if let Ok(mut g) = lock.lock() {
        *g = dir;
    }
}

pub fn files_dir() -> String {
    FILES_DIR
        .get()
        .and_then(|m| m.lock().ok().map(|g| g.clone()))
        .unwrap_or_default()
}

#[derive(Serialize)]
struct CheckItem {
    id: &'static str,
    label: &'static str,
    status: &'static str,
    detail: String,
}

pub fn self_check_json() -> String {
    let p = permissions::status();
    let d = displays::get_primary();
    let cap = capture::stats();
    let a11y_ok = p.accessibility == "enabled";
    let overlay_ok = p.overlay == "granted" || p.overlay == "running";
    let mic_ok = p.microphone == "granted";
    let checks = vec![
        CheckItem {
            id: "core",
            label: "共享核心 v0.3.0",
            status: "pass",
            detail: format!("SayHand v{} (Windows/macOS 1:1)", env!("CARGO_PKG_VERSION")),
        },
        CheckItem {
            id: "keystore",
            label: "Android Keystore",
            status: if wincrypt::keystore_ready() { "pass" } else { "fail" },
            detail: if wincrypt::keystore_ready() { "AES-256-GCM 已就绪".into() } else { "未初始化".into() },
        },
        CheckItem {
            id: "display",
            label: "主屏幕信息",
            status: if d.w > 0 && d.h > 0 { "pass" } else { "pending" },
            detail: format!("{}x{} @ {}dpi", d.w, d.h, d.dpi),
        },
        CheckItem {
            id: "a11y",
            label: "无障碍服务",
            status: if a11y_ok { "pass" } else { "pending" },
            detail: if a11y_ok { "已开启".into() } else { "未开启".into() },
        },
        CheckItem {
            id: "overlay",
            label: "悬浮窗权限",
            status: if overlay_ok { "pass" } else { "pending" },
            detail: if overlay_ok { "已开启".into() } else { "未开启".into() },
        },
        CheckItem {
            id: "mic",
            label: "麦克风权限",
            status: if mic_ok { "pass" } else { "pending" },
            detail: if mic_ok { "已开启".into() } else { "未开启".into() },
        },
        CheckItem {
            id: "capture",
            label: "屏幕采集",
            status: if cap.frames_pushed > 0 { "pass" } else { "pending" },
            detail: format!("已采集 {} 帧（{}）", cap.frames_pushed, if cap.capturing { "录屏加速" } else { "无障碍按需" }),
        },
    ];
    let pass = checks.iter().filter(|c| c.status == "pass").count();
    let pending = checks.iter().filter(|c| c.status == "pending").count();
    let fail = checks.iter().filter(|c| c.status == "fail").count();
    json!({
        "ok": fail == 0,
        "summary": { "pass": pass, "pending": pending, "stub": 0, "fail": fail },
        "checks": checks,
    })
    .to_string()
}
