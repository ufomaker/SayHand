//! Real Rust core self-checks for SayHand Android A0 skeleton.
//! Exercises actual SayHand core modules (`config`, `key`, `keys`, `action`, `frame`, `quota`,
//! `wincrypt`, `displays`, `android::permissions`) without mocking or faking unimplemented parts.

use serde::Serialize;
use serde_json::{Value, json};
use std::sync::{Mutex, OnceLock};

const DEFAULT_SETTINGS_TOML: &str = include_str!("../../defaults/settings.toml");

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
pub struct CoreInfo {
    pub crate_name: &'static str,
    pub core_version: &'static str,
    pub target_os: &'static str,
    pub target_arch: &'static str,
    pub milestone: &'static str,
    pub tls_backend: &'static str,
    pub files_dir: String,
    pub initialized: bool,
}

#[derive(Serialize)]
pub struct CheckItem {
    pub id: &'static str,
    pub label: &'static str,
    /// "pass" | "stub" | "fail"
    pub status: &'static str,
    pub detail: String,
}

pub fn core_info_json() -> String {
    let dir = files_dir();
    let info = CoreInfo {
        crate_name: env!("CARGO_PKG_NAME"),
        core_version: env!("CARGO_PKG_VERSION"),
        target_os: std::env::consts::OS,
        target_arch: std::env::consts::ARCH,
        milestone: "A0",
        tls_backend: "rustls",
        initialized: !dir.is_empty(),
        files_dir: dir,
    };
    serde_json::to_string(&info).unwrap_or_else(|_| "{}".into())
}

pub fn run_all() -> String {
    let mut checks: Vec<CheckItem> = Vec::new();

    // 1. Core target / ABI sanity
    checks.push(CheckItem {
        id: "abi",
        label: "Rust 核心架构",
        status: if cfg!(target_arch = "aarch64") && cfg!(target_os = "android") {
            "pass"
        } else {
            "fail"
        },
        detail: format!("{} / {} (core v{})", std::env::consts::OS, std::env::consts::ARCH, env!("CARGO_PKG_VERSION")),
    });

    // 2. Real config parser against embedded defaults/settings.toml
    match toml::from_str::<crate::config::Config>(DEFAULT_SETTINGS_TOML) {
        Ok(cfg) => checks.push(CheckItem {
            id: "config",
            label: "默认配置解析 (config::Config)",
            status: "pass",
            detail: format!("provider={}, fps={}, lang={:?}", cfg.provider.name, cfg.screen.fps, cfg.app.language),
        }),
        Err(e) => checks.push(CheckItem {
            id: "config",
            label: "默认配置解析 (config::Config)",
            status: "fail",
            detail: format!("解析失败: {e}"),
        }),
    }

    // 3. Key redaction in quota module
    let sample = "error with sk-proj-1234567890abcdef and sk-admin-abcdef1234567890";
    let redacted = crate::quota::redact_secrets(sample);
    let redaction_ok = !redacted.contains("1234567890abcdef") && !redacted.contains("abcdef1234567890");
    checks.push(CheckItem {
        id: "redact",
        label: "密钥脱敏 (quota::redact_secrets)",
        status: if redaction_ok { "pass" } else { "fail" },
        detail: redacted,
    });

    // 4. Key combo parser
    match crate::keys::Combo::parse("Ctrl+Shift+Space") {
        Ok(c) if c.main().is_some() => checks.push(CheckItem {
            id: "keys",
            label: "快捷键解析 (keys::Combo)",
            status: "pass",
            detail: format!("Ctrl+Shift+Space -> mods=0x{:x}, keys={:?}", c.mods, c.keys),
        }),
        Ok(_) => checks.push(CheckItem {
            id: "keys",
            label: "快捷键解析 (keys::Combo)",
            status: "fail",
            detail: "未识别主键".into(),
        }),
        Err(e) => checks.push(CheckItem {
            id: "keys",
            label: "快捷键解析 (keys::Combo)",
            status: "fail",
            detail: format!("{e}"),
        }),
    }

    // 5. Action schema parser
    let fields = crate::action::fields(r#"{"x": 120, "y": 340}"#);
    let action_ok = crate::action::Action::from_fields("click", &fields.closed).is_some();
    checks.push(CheckItem {
        id: "action",
        label: "动作解析 (action::from_fields)",
        status: if action_ok { "pass" } else { "fail" },
        detail: if action_ok { "click(120, 340) 解析成功".into() } else { "click 解析失败".into() },
    });

    // 6. FrameStore sanity
    let store = crate::frame::FrameStore::default();
    let empty_ok = store.latest().is_none();
    checks.push(CheckItem {
        id: "frame",
        label: "帧缓存模块 (frame::FrameStore)",
        status: if empty_ok { "pass" } else { "fail" },
        detail: "初始化正常（无帧）".into(),
    });

    // 7. Crypto primitives via ring (SHA-256 + CSPRNG)
    let digest = crate::wincrypt::sha256(b"abc");
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let sha_ok = hex == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let rng_ok = crate::wincrypt::random::<16>() != crate::wincrypt::random::<16>();
    checks.push(CheckItem {
        id: "crypto",
        label: "密码学原语 (ring SHA-256 / CSPRNG)",
        status: if sha_ok && rng_ok { "pass" } else { "fail" },
        detail: if sha_ok && rng_ok {
            "SHA-256 向量与随机熵校验通过".into()
        } else {
            format!("sha_ok={sha_ok}, rng_ok={rng_ok}")
        },
    });

    // 8. Tokio runtime check
    let rt_res = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .map(|rt| rt.block_on(async { 21 + 21 }));
    checks.push(CheckItem {
        id: "tokio",
        label: "异步运行时 (tokio)",
        status: if matches!(rt_res, Ok(42)) { "pass" } else { "fail" },
        detail: match rt_res {
            Ok(v) => format!("current_thread block_on => {v}"),
            Err(e) => format!("启动失败: {e}"),
        },
    });

    // 9. Honest A0 platform stubs (not yet implemented)
    let seal_res = crate::wincrypt::seal(b"probe");
    checks.push(CheckItem {
        id: "keystore",
        label: "密钥安全存储 (Android Keystore)",
        status: "stub",
        detail: match seal_res {
            Err(e) => format!("A3 待实现: {e}"),
            Ok(_) => "已实现".into(),
        },
    });
    checks.push(CheckItem {
        id: "hands_and_eyes",
        label: "屏幕采集 / 无障碍操控 / 悬浮球",
        status: "stub",
        detail: "A1 待实现（MediaProjection + AccessibilityService）".into(),
    });
    checks.push(CheckItem {
        id: "voice",
        label: "麦克风前台保活与语音链路",
        status: "stub",
        detail: "A2 待实现（ForegroundService + AudioRecord / live）".into(),
    });

    let pass_count = checks.iter().filter(|c| c.status == "pass").count();
    let fail_count = checks.iter().filter(|c| c.status == "fail").count();
    let stub_count = checks.iter().filter(|c| c.status == "stub").count();

    let report: Value = json!({
        "ok": fail_count == 0,
        "core_version": env!("CARGO_PKG_VERSION"),
        "crate_name": env!("CARGO_PKG_NAME"),
        "milestone": "A0",
        "target_os": std::env::consts::OS,
        "target_arch": std::env::consts::ARCH,
        "files_dir": files_dir(),
        "summary": {
            "pass": pass_count,
            "fail": fail_count,
            "stub": stub_count,
            "total": checks.len(),
        },
        "permissions": crate::android::permissions::status(),
        "checks": checks,
    });
    report.to_string()
}
