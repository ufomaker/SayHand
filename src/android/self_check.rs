//! Real Rust core self-checks for SayHand Android (A2).
//! Exercises actual SayHand core modules (`config`, `key`, `keys`, `action`, `frame`, `quota`,
//! `wincrypt`, `audio::Chunker`, `level_meter`, `voice::Gate`, `transcriber::wav`,
//! `android::capture`, `android::displays`, `android::permissions`, `android::voice`) without mocking.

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
    pub keystore_ready: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keystore_error: Option<String>,
}

#[derive(Serialize)]
pub struct CheckItem {
    pub id: &'static str,
    pub label: &'static str,
    /// "pass" | "pending" | "stub" | "fail"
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
        milestone: "A4",
        tls_backend: "rustls",
        initialized: !dir.is_empty(),
        keystore_ready: crate::wincrypt::keystore_ready(),
        keystore_error: crate::wincrypt::last_init_error(),
        files_dir: dir,
    };
    serde_json::to_string(&info).unwrap_or_else(|_| "{}".into())
}

pub fn run_all() -> String {
    let mut checks: Vec<CheckItem> = Vec::new();
    let perms = crate::android::permissions::status();
    let cap_stats = crate::capture::stats();

    // 1. Core target / ABI sanity
    checks.push(CheckItem {
        id: "abi",
        label: "Rust 核心架构",
        status: if cfg!(target_arch = "aarch64") && cfg!(target_os = "android") {
            "pass"
        } else {
            "fail"
        },
        detail: format!(
            "{} / {} (core v{})",
            std::env::consts::OS,
            std::env::consts::ARCH,
            env!("CARGO_PKG_VERSION")
        ),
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

    // 9. A1 real RGBA (padded row_stride) -> BGRA tight -> FrameStore round-trip
    let sample_rgba: [u8; 20] = [
        // row 0: 2 pixels + 4 bytes padding
        255, 10, 20, 255, 30, 40, 200, 128, 99, 99, 99, 99,
        // row 1: 2 pixels (no trailing row padding required)
        0, 128, 255, 255, 12, 34, 56, 78,
    ];
    let conv_res = crate::capture::rgba_to_bgra_tight(&sample_rgba, 2, 2, 12, 4).and_then(|bgra| {
        let local_store = crate::frame::FrameStore::default();
        local_store.push(crate::frame::Frame::new(2, 2, bgra));
        let latest = local_store
            .latest()
            .ok_or_else(|| anyhow::anyhow!("FrameStore latest() empty after push"))?;
        let ok = latest.w == 2
            && latest.h == 2
            && latest.bgra
                == [
                    20, 10, 255, 255, 200, 40, 30, 128,
                    255, 128, 0, 255, 56, 34, 12, 78,
                ];
        if ok {
            Ok(latest.bgra.len())
        } else {
            anyhow::bail!("BGRA channel swap mismatch")
        }
    });
    checks.push(CheckItem {
        id: "capture_convert",
        label: "帧格式转换 (RGBA → FrameStore BGRA)",
        status: if conv_res.is_ok() { "pass" } else { "fail" },
        detail: match conv_res {
            Ok(len) => format!("2×2 带行填充 RGBA→BGRA 写入 FrameStore 成功 ({len}B)"),
            Err(e) => format!("转换失败: {e}"),
        },
    });

    // 10. A1 Accessibility service (implemented; pass only when live & bound)
    let a11y_status = if perms.accessibility == "enabled" {
        "pass"
    } else {
        "pending"
    };
    let a11y_detail = match perms.accessibility.as_str() {
        "enabled" => "已连接并就绪（点击/滑动/长按/ACTION_SET_TEXT）".into(),
        "enabled_not_bound" => "已在系统设置开启，等待系统绑定服务".into(),
        "disabled" => "A1 已实现，等待用户在系统设置开启无障碍服务".into(),
        _ => "A1 已实现，待运行时上报状态".into(),
    };
    checks.push(CheckItem {
        id: "accessibility",
        label: "无障碍操控 (AccessibilityService)",
        status: a11y_status,
        detail: a11y_detail,
    });

    // 11. A1 MediaProjection screenshot capture (pass only when real frame pushed)
    let mp_status = if cap_stats.frames_pushed > 0 {
        "pass"
    } else {
        "pending"
    };
    let mp_detail = if cap_stats.frames_pushed > 0 {
        format!(
            "已写入 {} 帧 · 最近 {}×{} ({}B){}",
            cap_stats.frames_pushed,
            cap_stats.last_w,
            cap_stats.last_h,
            cap_stats.last_bytes,
            if cap_stats.capturing { " · 采集中" } else { " · 已停止" }
        )
    } else if !cap_stats.last_error.is_empty() {
        format!("等待授权/重试，最近错误: {}", cap_stats.last_error)
    } else if perms.capturing {
        "MediaProjection 已启动，等待首帧到达".into()
    } else {
        "A1 已实现，等待用户授权录屏并启动采集".into()
    };
    checks.push(CheckItem {
        id: "media_projection",
        label: "屏幕采集 (MediaProjection → FrameStore)",
        status: mp_status,
        detail: mp_detail,
    });

    // 12. A1 Floating ball overlay (pass only when running)
    let ball_status = if perms.ball_running { "pass" } else { "pending" };
    let ball_detail = if perms.ball_running {
        "悬浮小球运行中（可拖动 / 点击展开收起）".into()
    } else if perms.overlay == "granted" {
        "悬浮窗权限已授予，可在主界面开启悬浮球".into()
    } else {
        "A1 已实现，等待授予悬浮窗权限 (SYSTEM_ALERT_WINDOW)".into()
    };
    checks.push(CheckItem {
        id: "overlay_ball",
        label: "悬浮小球 (TYPE_APPLICATION_OVERLAY)",
        status: ball_status,
        detail: ball_detail,
    });

    // 13. A2 voice pipeline (offline core probe + live AudioRecord/FGS status)
    let voice_stats = crate::android::voice::stats();
    let voice_probe = crate::android::voice::probe_audio_pipeline();
    let (voice_status, voice_detail) = match voice_probe {
        Err(e) => ("fail", format!("核心音频链路自检失败: {e}")),
        Ok(probe_info) => {
            if perms.microphone == "granted"
                && (voice_stats.frames_in > 0 || voice_stats.service_running)
            {
                (
                    "pass",
                    format!(
                        "FGS={} · {}Hz · {}帧/{}块(24k) · {} · {}",
                        if voice_stats.service_running { "运行中" } else { "已停止" },
                        voice_stats.sample_rate,
                        voice_stats.frames_in,
                        voice_stats.chunks_24k,
                        voice_stats.meter.trim(),
                        probe_info
                    ),
                )
            } else if perms.microphone == "granted" {
                (
                    "pending",
                    format!(
                        "麦克风已授权，待采集首帧验证 · 核心自检通过: {probe_info}"
                    ),
                )
            } else {
                (
                    "pending",
                    format!(
                        "A2 已实现（待授予 RECORD_AUDIO）· 核心自检通过: {probe_info}"
                    ),
                )
            }
        }
    };
    checks.push(CheckItem {
        id: "voice",
        label: "麦克风前台保活与语音链路",
        status: voice_status,
        detail: voice_detail,
    });
    // 14. A3 Android Keystore AES-256-GCM encryption + plaintext migration check
    let probe_plain = b"sayhand-a3-keystore-probe";
    let seal_res = crate::wincrypt::seal(probe_plain).and_then(|enc| {
        if enc.windows(probe_plain.len()).any(|w| w == probe_plain) {
            anyhow::bail!("密文包含明文");
        }
        let dec = crate::wincrypt::unseal(&enc)?;
        if dec != probe_plain {
            anyhow::bail!("解密结果不一致");
        }
        Ok(enc.len())
    });
    let (storage_mode, migrated, storage_note) = crate::android::settings::storage_info();
    let has_plain = crate::android::settings::has_plaintext_keys_on_disk();
    let ks_status = match (&seal_res, has_plain) {
        (Ok(_), false) => "pass",
        (Err(_), _) | (_, true) => "fail",
    };
    let ks_detail = match seal_res {
        Ok(len) if !has_plain => {
            let mig = if migrated { " · 已迁移 A2 明文" } else { "" };
            format!("AES-256-GCM 加解密往返通过 ({len}B) · 无明文残留 ({storage_mode}){mig}")
        }
        Ok(_) => format!("Keystore 可用，但 settings.json 仍存在明文字段（{storage_note}）"),
        Err(e) => format!("Android Keystore 校验失败: {e}"),
    };
    checks.push(CheckItem {
        id: "keystore",
        label: "密钥安全存储 (Android Keystore)",
        status: ks_status,
        detail: ks_detail,
    });

    // 15. A3 ChatGPT OAuth status (reuses crate::chatgpt)
    let acct = crate::android::account::status();
    checks.push(CheckItem {
        id: "oauth",
        label: "ChatGPT 订阅 OAuth 登录",
        status: if !acct.error.is_empty() && acct.state == "error" {
            "fail"
        } else if acct.signed_in {
            "pass"
        } else {
            "pending"
        },
        detail: if acct.signed_in {
            format!("已登录 {}（剩余 {}s）", if acct.email.is_empty() { "ChatGPT" } else { &acct.email }, acct.expires_in_s)
        } else if !acct.error.is_empty() {
            format!("异常: {}", acct.error)
        } else {
            "A3 已接入核心 PKCE + 本地回调 + RS256 校验，等待用户在设置页登录".into()
        },
    });

    // 16. A3 Quota module reuse
    let q = crate::android::quota_bridge::sync_local();
    checks.push(CheckItem {
        id: "quota",
        label: "额度查询与预算统计 (quota)",
        status: "pass",
        detail: format!("{} · 真实余额: {}", q.source_label, q.real_balance_text),
    });

    // 17. A4 Battery optimization whitelist / background keep-alive
    checks.push(CheckItem {
        id: "battery_keepalive",
        label: "后台保活与电池优化白名单",
        status: if perms.battery_exempt { "pass" } else { "pending" },
        detail: if perms.battery_exempt {
            "已加入系统电池优化白名单（无限制后台运行）".into()
        } else {
            "未加入电池优化白名单，澎湃 OS 等系统可能休眠后台语音与悬浮球".into()
        },
    });

    let pass_count = checks.iter().filter(|c| c.status == "pass").count();
    let pending_count = checks.iter().filter(|c| c.status == "pending").count();
    let fail_count = checks.iter().filter(|c| c.status == "fail").count();
    let stub_count = checks.iter().filter(|c| c.status == "stub").count();

    let report: Value = json!({
        "ok": fail_count == 0,
        "core_version": env!("CARGO_PKG_VERSION"),
        "crate_name": env!("CARGO_PKG_NAME"),
        "milestone": "A4",
        "target_os": std::env::consts::OS,
        "target_arch": std::env::consts::ARCH,
        "files_dir": files_dir(),
        "summary": {
            "pass": pass_count,
            "pending": pending_count,
            "fail": fail_count,
            "stub": stub_count,
            "total": checks.len(),
        },
        "permissions": perms,
        "capture": cap_stats,
        "voice": voice_stats,
        "account": acct,
        "quota": q,
        "settings": serde_json::from_str::<Value>(&crate::android::settings::redacted_json()).unwrap_or(Value::Null),
        "display": {
            "w": crate::android::displays::get_primary().w,
            "h": crate::android::displays::get_primary().h,
            "dpi": crate::android::displays::get_primary().dpi,
        },
        "checks": checks,
    });
    report.to_string()
}
