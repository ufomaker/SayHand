//! Android settings with per-preset Android Keystore encrypted secret storage and migration.
//!
//! - Non-secret settings live in `<files_dir>/settings.json` (mode 0600).
//! - Each model/voice key slot is encrypted with its OWN dedicated Android Keystore AES-256-GCM
//!   alias via `wincrypt::seal_slot` and stored in its own file `<files_dir>/secrets/<slot>.dat`:
//!     - `xiaoma_key`            -> `sayhand_key_xiaoma_v1`
//!     - `official_openai_key`   -> `sayhand_key_official_openai_v1`
//!     - `official_deepseek_key` -> `sayhand_key_official_deepseek_v1`
//!     - `custom_key`            -> `sayhand_key_custom_v1`
//!     - `voice_openai_key`      -> `sayhand_key_voice_openai_v1`
//!     - `voice_deepseek_key`    -> `sayhand_key_voice_deepseek_v1`
//!     - `admin_key`             -> `sayhand_key_admin_v1`
//! - Switching presets automatically uses the matching slot and never mixes keys across providers.
//! - On startup, legacy A2 plaintext keys in `settings.json` and legacy A3 shared
//!   `provider_key.dat` / `voice_key.dat` are migrated to per-slot Keystore storage atomically.

use crate::config::OPENAI_URL;
use crate::key::Key;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub const DEEPSEEK_URL: &str = "https://api.deepseek.com";
pub const MINICPM_URL: &str = "wss://api.modelbest.cn/v1/realtime";
pub const MINICPM_MODEL: &str = "minicpm-o-5.5";
pub const MINICPM_OMNI_MODEL: &str = "minicpm-o-5.5-omni";
pub const MINICPM_HYBRID_MODEL: &str = "minicpm-o-5.5-hybrid";
pub const GEMINI_LIVE_URL: &str = crate::gemini_live::GEMINI_LIVE_WS_URL;
pub const GEMINI_LIVE_MODEL: &str = crate::gemini_live::GEMINI_LIVE_ID;
pub const GEMINI_LIVE_HYBRID_MODEL: &str = crate::gemini_live::GEMINI_LIVE_HYBRID_ID;

pub fn is_minicpm_model(model: &str) -> bool {
    crate::minicpm_duplex::is_minicpm_model(model)
}

pub fn is_minicpm_omni_model(model: &str) -> bool {
    crate::minicpm_duplex::is_omni_model(model)
}

pub fn is_minicpm_hybrid_model(model: &str) -> bool {
    crate::minicpm_duplex::is_hybrid_model(model)
}

pub fn is_gemini_live_model(model: &str) -> bool {
    crate::gemini_live::is_gemini_live_model(model)
}

pub fn is_gemini_hybrid_model(model: &str) -> bool {
    crate::gemini_live::is_gemini_hybrid_model(model)
}

pub const DEFAULT_PROVIDER_URL: &str = ""; // Xiaoma gateway URL is user-configured (not hardcoded in repo)
pub const DEFAULT_PROVIDER_MODEL: &str = "gpt-6.1-terra";
pub const DEFAULT_LIVE_URL: &str = OPENAI_URL;
pub const DEFAULT_LIVE_MODEL: &str = "gpt-live-1.2";
pub const DEFAULT_TRANSCRIBE_URL: &str = OPENAI_URL;
pub const DEFAULT_TRANSCRIBE_MODEL: &str = "gpt-transcribe";
pub const DEFAULT_VOICE_MODE: &str = "ptt";
pub const DEFAULT_AUTH_MODE: &str = "api_key";
pub const DEFAULT_SAMPLE_RATE: u32 = 16000;
pub const DEFAULT_REFRESH_S: u64 = 300;

/// Per-preset isolated secret slots (each backed by its own Keystore alias and `.dat` file).
pub const KEY_XIAOMA: &str = "xiaoma_key";
pub const KEY_OFFICIAL_OPENAI: &str = "official_openai_key";
pub const KEY_OFFICIAL_DEEPSEEK: &str = "official_deepseek_key";
pub const KEY_CUSTOM: &str = "custom_key";
pub const KEY_VOICE_OPENAI: &str = "voice_openai_key";
pub const KEY_VOICE_DEEPSEEK: &str = "voice_deepseek_key";
pub const KEY_MINICPM: &str = "minicpm_key";
pub const KEY_GEMINI: &str = "gemini_key";
pub const KEY_ADMIN: &str = "admin_key";

/// Legacy shared key field/file names kept strictly for one-time migration and backward-compat input.
pub const KEY_PROVIDER: &str = "provider_key";
pub const KEY_VOICE: &str = "voice_key";

pub const ALL_KEY_SLOTS: [&str; 9] = [
    KEY_XIAOMA,
    KEY_OFFICIAL_OPENAI,
    KEY_OFFICIAL_DEEPSEEK,
    KEY_CUSTOM,
    KEY_VOICE_OPENAI,
    KEY_VOICE_DEEPSEEK,
    KEY_MINICPM,
    KEY_GEMINI,
    KEY_ADMIN,
];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct PersistedSettings {
    pub provider_url: String,
    pub provider_model: String,
    /// Remembered Xiaoma gateway URL so switching Official -> Xiaoma restores it automatically.
    pub xiaoma_url: String,
    /// "api_key" | "chatgpt"
    pub auth_mode: String,
    pub live_url: String,
    pub live_model: String,
    pub transcribe_url: String,
    pub transcribe_model: String,
    /// Send screenshot requests twice concurrently and keep the quicker answer (costs ~2x).
    pub twice: bool,
    /// Enlarge the target area and verify before every tap (upstream `dab3b09`, off by default).
    pub precise_click: bool,
    pub voice_mode: String,
    pub sample_rate: u32,
    pub proxy: String,
    pub budget_daily_usd: f64,
    pub budget_total_usd: f64,
    pub budget_since: String,
    pub budget_refresh_s: u64,
    pub show_on_ball: bool,
    /// Opt-in MiniCPM omni direct-control mode (0.45 credits/min). Default false = audio-only (0.30/min).
    pub minicpm_omni_enabled: bool,
}

impl Default for PersistedSettings {
    fn default() -> Self {
        Self {
            provider_url: DEFAULT_PROVIDER_URL.into(),
            provider_model: DEFAULT_PROVIDER_MODEL.into(),
            xiaoma_url: String::new(),
            auth_mode: DEFAULT_AUTH_MODE.into(),
            live_url: DEFAULT_LIVE_URL.into(),
            live_model: DEFAULT_LIVE_MODEL.into(),
            transcribe_url: DEFAULT_TRANSCRIBE_URL.into(),
            transcribe_model: DEFAULT_TRANSCRIBE_MODEL.into(),
            twice: false,
            precise_click: false,
            voice_mode: DEFAULT_VOICE_MODE.into(),
            sample_rate: DEFAULT_SAMPLE_RATE,
            proxy: String::new(),
            budget_daily_usd: 0.0,
            budget_total_usd: 0.0,
            budget_since: String::new(),
            budget_refresh_s: DEFAULT_REFRESH_S,
            show_on_ball: true,
            minicpm_omni_enabled: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct AndroidSettings {
    pub provider_url: String,
    pub provider_model: String,
    pub xiaoma_url: String,
    pub xiaoma_key: String,
    pub official_openai_key: String,
    pub official_deepseek_key: String,
    pub custom_key: String,
    pub auth_mode: String,
    pub live_url: String,
    pub live_model: String,
    pub transcribe_url: String,
    pub transcribe_model: String,
    pub voice_openai_key: String,
    pub voice_deepseek_key: String,
    pub minicpm_key: String,
    pub gemini_key: String,
    pub admin_key: String,
    pub twice: bool,
    pub precise_click: bool,
    pub voice_mode: String,
    pub sample_rate: u32,
    pub proxy: String,
    pub budget_daily_usd: f64,
    pub budget_total_usd: f64,
    pub budget_since: String,
    pub budget_refresh_s: u64,
    pub show_on_ball: bool,
    pub minicpm_omni_enabled: bool,
}

impl Default for AndroidSettings {
    fn default() -> Self {
        let p = PersistedSettings::default();
        Self {
            provider_url: p.provider_url,
            provider_model: p.provider_model,
            xiaoma_url: p.xiaoma_url,
            xiaoma_key: String::new(),
            official_openai_key: String::new(),
            official_deepseek_key: String::new(),
            custom_key: String::new(),
            auth_mode: p.auth_mode,
            live_url: p.live_url,
            live_model: p.live_model,
            transcribe_url: p.transcribe_url,
            transcribe_model: p.transcribe_model,
            voice_openai_key: String::new(),
            voice_deepseek_key: String::new(),
            minicpm_key: String::new(),
            gemini_key: String::new(),
            admin_key: String::new(),
            twice: p.twice,
            precise_click: p.precise_click,
            voice_mode: p.voice_mode,
            sample_rate: p.sample_rate,
            proxy: p.proxy,
            budget_daily_usd: p.budget_daily_usd,
            budget_total_usd: p.budget_total_usd,
            budget_since: p.budget_since,
            budget_refresh_s: p.budget_refresh_s,
            show_on_ball: p.show_on_ball,
            minicpm_omni_enabled: p.minicpm_omni_enabled,
        }
    }
}

impl AndroidSettings {
    fn persisted(&self) -> PersistedSettings {
        PersistedSettings {
            provider_url: self.provider_url.clone(),
            provider_model: self.provider_model.clone(),
            xiaoma_url: self.xiaoma_url.clone(),
            auth_mode: self.auth_mode.clone(),
            live_url: self.live_url.clone(),
            live_model: self.live_model.clone(),
            transcribe_url: self.transcribe_url.clone(),
            transcribe_model: self.transcribe_model.clone(),
            twice: self.twice,
            precise_click: self.precise_click,
            voice_mode: self.voice_mode.clone(),
            sample_rate: self.sample_rate,
            proxy: self.proxy.clone(),
            budget_daily_usd: self.budget_daily_usd,
            budget_total_usd: self.budget_total_usd,
            budget_since: self.budget_since.clone(),
            budget_refresh_s: self.budget_refresh_s,
            show_on_ball: self.show_on_ball,
            minicpm_omni_enabled: self.minicpm_omni_enabled,
        }
    }

    fn apply_persisted(&mut self, p: PersistedSettings) {
        self.provider_url = p.provider_url;
        self.provider_model = p.provider_model;
        self.xiaoma_url = p.xiaoma_url;
        self.auth_mode = p.auth_mode;
        self.live_url = p.live_url;
        self.live_model = p.live_model;
        self.transcribe_url = p.transcribe_url;
        self.transcribe_model = p.transcribe_model;
        self.twice = p.twice;
        self.precise_click = p.precise_click;
        self.voice_mode = p.voice_mode;
        self.sample_rate = p.sample_rate;
        self.proxy = p.proxy;
        self.budget_daily_usd = p.budget_daily_usd;
        self.budget_total_usd = p.budget_total_usd;
        self.budget_since = p.budget_since;
        self.budget_refresh_s = p.budget_refresh_s;
        self.show_on_ball = p.show_on_ball;
        self.minicpm_omni_enabled = p.minicpm_omni_enabled;
    }

    pub fn key_slot(&self, slot: &str) -> &str {
        match slot {
            KEY_XIAOMA => &self.xiaoma_key,
            KEY_OFFICIAL_OPENAI => &self.official_openai_key,
            KEY_OFFICIAL_DEEPSEEK => &self.official_deepseek_key,
            KEY_CUSTOM => &self.custom_key,
            KEY_VOICE_OPENAI => &self.voice_openai_key,
            KEY_VOICE_DEEPSEEK => &self.voice_deepseek_key,
            KEY_MINICPM => &self.minicpm_key,
            KEY_GEMINI => &self.gemini_key,
            KEY_ADMIN => &self.admin_key,
            _ => "",
        }
    }

    fn key_slot_mut(&mut self, slot: &str) -> Option<&mut String> {
        match slot {
            KEY_XIAOMA => Some(&mut self.xiaoma_key),
            KEY_OFFICIAL_OPENAI => Some(&mut self.official_openai_key),
            KEY_OFFICIAL_DEEPSEEK => Some(&mut self.official_deepseek_key),
            KEY_CUSTOM => Some(&mut self.custom_key),
            KEY_VOICE_OPENAI => Some(&mut self.voice_openai_key),
            KEY_VOICE_DEEPSEEK => Some(&mut self.voice_deepseek_key),
            KEY_MINICPM => Some(&mut self.minicpm_key),
            KEY_GEMINI => Some(&mut self.gemini_key),
            KEY_ADMIN => Some(&mut self.admin_key),
            _ => None,
        }
    }
}

pub fn same_url(a: &str, b: &str) -> bool {
    a.trim()
        .trim_end_matches('/')
        .eq_ignore_ascii_case(b.trim().trim_end_matches('/'))
}

/// Mirrors Kotlin `ModelPresets.detectModelPreset`.
pub fn detect_model_preset(url: &str, model: &str) -> &'static str {
    let m = model.trim();
    let u = url.trim();
    if same_url(u, OPENAI_URL) {
        "official_gpt"
    } else if same_url(u, DEEPSEEK_URL) {
        "official_ds"
    } else if m == "codex/gpt-6.1-terra" {
        "xiaoma_gpt"
    } else if m == "auto/deepseek-v4.1-flash" {
        "xiaoma_ds"
    } else if u.is_empty() && m == "gpt-6.1-terra" {
        "xiaoma_gpt"
    } else {
        "custom"
    }
}

pub fn detect_model_preset_with_auth(url: &str, model: &str, auth_mode: &str) -> &'static str {
    if auth_mode.trim().eq_ignore_ascii_case("chatgpt") {
        return "chatgpt_plan";
    }
    detect_model_preset(url, model)
}

pub fn preset_key_slot(preset: &str) -> &'static str {
    match preset {
        "xiaoma_gpt" | "xiaoma_ds" => KEY_XIAOMA,
        "chatgpt_plan" | "official_gpt" => KEY_OFFICIAL_OPENAI,
        "official_ds" => KEY_OFFICIAL_DEEPSEEK,
        _ => KEY_CUSTOM,
    }
}

pub fn slot_display_label(slot: &str) -> &'static str {
    match slot {
        KEY_XIAOMA => "小马网关 API Key",
        KEY_OFFICIAL_OPENAI => "官方 OpenAI API Key",
        KEY_OFFICIAL_DEEPSEEK => "官方 DeepSeek API Key",
        KEY_CUSTOM => "自定义主模型 API Key",
        KEY_VOICE_OPENAI => "官方 OpenAI 语音 Key",
        KEY_VOICE_DEEPSEEK => "官方 DeepSeek 语音 Key",
        KEY_MINICPM => "面壁 MiniCPM-o 5.5 API Key",
        KEY_GEMINI => "Gemini API Key",
        KEY_ADMIN => "OpenAI Admin Key",
        _ => "API Key",
    }
}

pub fn active_provider_slot(s: &AndroidSettings) -> &'static str {
    preset_key_slot(detect_model_preset(&s.provider_url, &s.provider_model))
}

/// Strictly returns the API key bound to the currently selected main model preset.
/// Never falls back to a different preset's key.
pub fn effective_provider_key(s: &AndroidSettings) -> Result<Key> {
    let slot = active_provider_slot(s);
    let val = s.key_slot(slot).trim();
    if val.is_empty() {
        bail!("未填写{}（请在设置页对应预设下填写）", slot_display_label(slot));
    }
    Key::from(slot, val)
}

pub fn is_modelbest_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.contains("api.modelbest.cn") || lower.contains("api.modelbest.ai")
}

pub fn is_gemini_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.contains("generativelanguage.googleapis.com")
}

pub fn active_voice_slot_for_url(url: &str) -> Option<&'static str> {
    if is_gemini_url(url) {
        Some(KEY_GEMINI)
    } else if is_modelbest_url(url) {
        Some(KEY_MINICPM)
    } else if same_url(url, OPENAI_URL) {
        Some(KEY_VOICE_OPENAI)
    } else if same_url(url, DEEPSEEK_URL) {
        Some(KEY_VOICE_DEEPSEEK)
    } else {
        None
    }
}

fn active_voice_target_url(s: &AndroidSettings) -> &str {
    if !s.live_model.trim().is_empty() {
        &s.live_url
    } else {
        &s.transcribe_url
    }
}

fn effective_voice_key_raw<'a>(s: &'a AndroidSettings, target_url: &str) -> Option<(&'static str, &'a str, bool)> {
    if is_gemini_url(target_url) {
        let dedicated = s.gemini_key.trim();
        if !dedicated.is_empty() {
            return Some((KEY_GEMINI, dedicated, false));
        }
        return None;
    }
    if is_modelbest_url(target_url) {
        let dedicated = s.minicpm_key.trim();
        if !dedicated.is_empty() {
            return Some((KEY_MINICPM, dedicated, false));
        }
        return None;
    }
    if same_url(target_url, OPENAI_URL) {
        let dedicated = s.voice_openai_key.trim();
        if !dedicated.is_empty() {
            return Some((KEY_VOICE_OPENAI, dedicated, false));
        }
        let main_official = s.official_openai_key.trim();
        if !main_official.is_empty() {
            return Some((KEY_OFFICIAL_OPENAI, main_official, true));
        }
        return None;
    }
    if same_url(target_url, DEEPSEEK_URL) {
        let dedicated = s.voice_deepseek_key.trim();
        if !dedicated.is_empty() {
            return Some((KEY_VOICE_DEEPSEEK, dedicated, false));
        }
        let main_ds = s.official_deepseek_key.trim();
        if !main_ds.is_empty() {
            return Some((KEY_OFFICIAL_DEEPSEEK, main_ds, true));
        }
        return None;
    }
    let same_origin = !s.provider_url.is_empty() && same_url(target_url, &s.provider_url);
    if same_origin {
        let slot = active_provider_slot(s);
        let main_val = s.key_slot(slot).trim();
        if !main_val.is_empty() {
            return Some((slot, main_val, true));
        }
    }
    None
}

#[derive(Clone, Debug, Default)]
struct StorageState {
    mode: String,
    migrated_from_a2: bool,
    note: String,
}

static CACHE: OnceLock<Mutex<AndroidSettings>> = OnceLock::new();
static STORAGE: OnceLock<Mutex<StorageState>> = OnceLock::new();

fn cache() -> &'static Mutex<AndroidSettings> {
    CACHE.get_or_init(|| Mutex::new(AndroidSettings::default()))
}

fn storage_state() -> &'static Mutex<StorageState> {
    STORAGE.get_or_init(|| {
        Mutex::new(StorageState {
            mode: "android_keystore_per_preset".into(),
            migrated_from_a2: false,
            note: String::new(),
        })
    })
}

fn settings_path() -> Option<PathBuf> {
    let dir = crate::android::self_check::files_dir();
    if dir.is_empty() {
        return None;
    }
    Some(PathBuf::from(dir).join("settings.json"))
}

fn secrets_dir() -> Option<PathBuf> {
    let dir = crate::android::self_check::files_dir();
    if dir.is_empty() {
        return None;
    }
    Some(PathBuf::from(dir).join("secrets"))
}

fn secret_path(name: &str) -> Option<PathBuf> {
    Some(secrets_dir()?.join(format!("{name}.dat")))
}

fn set_mode_0600(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
}

fn write_atomic_private(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let part = path.with_extension("part");
    std::fs::write(&part, bytes)?;
    set_mode_0600(&part);
    std::fs::rename(&part, path).with_context(|| format!("写入 {} 失败", path.display()))?;
    set_mode_0600(path);
    Ok(())
}

fn seal_secret(name: &str, value: &str) -> Result<()> {
    let path = secret_path(name).context("files_dir 未初始化，无法保存密钥")?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        let _ = std::fs::remove_file(&path);
        return Ok(());
    }
    let sealed = crate::wincrypt::seal_slot(name, trimmed.as_bytes())?;
    write_atomic_private(&path, &sealed)
}

fn unseal_secret(name: &str) -> Result<Option<String>> {
    let Some(path) = secret_path(name) else {
        return Ok(None);
    };
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    match crate::wincrypt::unseal_slot(name, &bytes) {
        Ok(plain) => Ok(Some(String::from_utf8(plain).context("解密后的密钥编码无效")?)),
        Err(slot_err) => {
            // Backward compatibility: older `admin_key.dat` was sealed under `sayhand_master_key_v1`.
            if name == KEY_ADMIN
                && let Ok(plain) = crate::wincrypt::unseal(&bytes)
            {
                let text = String::from_utf8(plain).context("解密后的旧密钥编码无效")?;
                let _ = seal_secret(name, &text);
                return Ok(Some(text));
            }
            Err(slot_err)
        }
    }
}

fn unseal_legacy_secret(name: &str) -> Result<Option<String>> {
    let Some(path) = secret_path(name) else {
        return Ok(None);
    };
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let plain = crate::wincrypt::unseal(&bytes)?;
    Ok(Some(String::from_utf8(plain).context("解密后的旧密钥编码无效")?))
}

fn remove_legacy_secret(name: &str) {
    if let Some(path) = secret_path(name) {
        let _ = std::fs::remove_file(path);
    }
}

fn valid_http_url(url: &str, allow_ws: bool) -> bool {
    url.starts_with("https://")
        || url.starts_with("http://")
        || (allow_ws && (url.starts_with("wss://") || url.starts_with("ws://")))
}

fn normalize_and_validate(mut s: AndroidSettings) -> Result<AndroidSettings> {
    s.provider_url = s.provider_url.trim().to_string();
    s.provider_model = s.provider_model.trim().to_string();
    s.xiaoma_url = s.xiaoma_url.trim().to_string();
    for slot in ALL_KEY_SLOTS {
        if let Some(field) = s.key_slot_mut(slot) {
            *field = field.trim().to_string();
        }
    }
    s.auth_mode = s.auth_mode.trim().to_lowercase();
    s.live_url = s.live_url.trim().to_string();
    s.live_model = s.live_model.trim().to_string();
    s.transcribe_url = s.transcribe_url.trim().to_string();
    s.transcribe_model = s.transcribe_model.trim().to_string();
    s.voice_mode = s.voice_mode.trim().to_lowercase();
    s.proxy = s.proxy.trim().to_string();
    s.budget_since = s.budget_since.trim().to_string();

    if !s.provider_url.is_empty() && !valid_http_url(&s.provider_url, false) {
        bail!("主模型 provider 地址须以 https:// 或 http:// 开头（或留空）");
    }
    if !s.xiaoma_url.is_empty() && !valid_http_url(&s.xiaoma_url, false) {
        bail!("小马网关地址须以 https:// 或 http:// 开头（或留空）");
    }
    if s.provider_model.is_empty() {
        s.provider_model = DEFAULT_PROVIDER_MODEL.into();
    }
    if !s.provider_url.is_empty()
        && !same_url(&s.provider_url, OPENAI_URL)
        && !same_url(&s.provider_url, DEEPSEEK_URL)
        && matches!(
            detect_model_preset(&s.provider_url, &s.provider_model),
            "xiaoma_gpt" | "xiaoma_ds"
        )
    {
        s.xiaoma_url = s.provider_url.clone();
    }
    if s.auth_mode != "api_key" && s.auth_mode != "chatgpt" {
        s.auth_mode = DEFAULT_AUTH_MODE.into();
    }
    if s.live_url.is_empty() {
        s.live_url = DEFAULT_LIVE_URL.into();
    }
    if !valid_http_url(&s.live_url, true) {
        bail!("live_url 须以 https://、http://、wss:// 或 ws:// 开头");
    }
    if s.transcribe_url.is_empty() {
        s.transcribe_url = DEFAULT_TRANSCRIBE_URL.into();
    }
    if !valid_http_url(&s.transcribe_url, false) {
        bail!("转写地址须以 https:// 或 http:// 开头");
    }
    if s.transcribe_model.is_empty() {
        s.transcribe_model = DEFAULT_TRANSCRIBE_MODEL.into();
    }
    if s.voice_mode != "ptt" && s.voice_mode != "open_mic" {
        bail!("voice_mode 仅支持 ptt 或 open_mic");
    }
    if s.sample_rate != 16000 && s.sample_rate != 48000 {
        bail!("采样率仅支持 16000 或 48000 Hz");
    }
    if !s.budget_daily_usd.is_finite() || s.budget_daily_usd < 0.0 {
        bail!("每日预算上限须为非负数");
    }
    if !s.budget_total_usd.is_finite() || s.budget_total_usd < 0.0 {
        bail!("预算总金额须为非负数");
    }
    if !s.budget_since.is_empty()
        && chrono::NaiveDate::parse_from_str(&s.budget_since, "%Y-%m-%d").is_err()
    {
        bail!("预算起始日期须为 YYYY-MM-DD 格式（或留空）");
    }
    if s.budget_refresh_s != 0 && !(30..=3600).contains(&s.budget_refresh_s) {
        bail!("自动刷新间隔仅支持 0（关闭）或 30~3600 秒");
    }
    let proxy_mode = crate::proxy::parse(&s.proxy).map_err(|e| anyhow::anyhow!("{e}"))?;
    crate::proxy::set(proxy_mode);
    Ok(s)
}

/// Safe masked key tail for UI badges (never exposes full key).
pub fn key_tail(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 4 {
        "****".into()
    } else if chars.len() <= 8 {
        let tail: String = chars[chars.len() - 2..].iter().collect();
        format!("···{tail}")
    } else {
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("····{tail}")
    }
}

fn mask_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return key_tail(trimmed);
    }
    let head: String = chars[..chars.len().min(6)].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}****{tail}")
}

/// Returns true if `settings.json` on disk still contains any legacy plaintext key field.
pub fn has_plaintext_keys_on_disk() -> bool {
    let Some(path) = settings_path() else {
        return false;
    };
    let Ok(txt) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(val) = serde_json::from_str::<Value>(&txt) else {
        return false;
    };
    has_legacy_key_fields(&val)
}

fn has_legacy_key_fields(val: &Value) -> bool {
    let Some(obj) = val.as_object() else {
        return false;
    };
    [KEY_PROVIDER, KEY_VOICE, KEY_ADMIN]
        .iter()
        .chain(ALL_KEY_SLOTS.iter())
        .any(|k| obj.contains_key(*k))
}

fn write_persisted(p: &PersistedSettings) -> Result<()> {
    let path = settings_path().context("files_dir 未初始化，无法保存设置")?;
    let serialized = serde_json::to_string_pretty(p)?;
    write_atomic_private(&path, serialized.as_bytes())
}

fn migrate_legacy_slot_files(s: &mut AndroidSettings, st: &mut StorageState) {
    // 1. Legacy single `provider_key.dat` -> slot matching current preset (only if target slot is empty).
    if let Ok(Some(legacy_val)) = unseal_legacy_secret(KEY_PROVIDER) {
        let trimmed = legacy_val.trim();
        let target_slot = active_provider_slot(s);
        if !trimmed.is_empty() && s.key_slot(target_slot).trim().is_empty() {
            match seal_secret(target_slot, trimmed) {
                Ok(()) => {
                    if let Some(slot_ref) = s.key_slot_mut(target_slot) {
                        *slot_ref = trimmed.to_string();
                    }
                    remove_legacy_secret(KEY_PROVIDER);
                    st.migrated_from_a2 = true;
                    st.note = format!(
                        "已将旧版 provider_key 迁移至独立槽位 {target_slot}（独立 Keystore 别名）"
                    );
                }
                Err(e) => {
                    st.note = redact_text(&format!("迁移旧版 provider_key 失败: {e:#}"));
                }
            }
        } else {
            remove_legacy_secret(KEY_PROVIDER);
        }
    }

    // 2. Legacy single `voice_key.dat` -> official OpenAI / DeepSeek voice slot if matching URL.
    if let Ok(Some(legacy_val)) = unseal_legacy_secret(KEY_VOICE) {
        let trimmed = legacy_val.trim();
        if let Some(voice_slot) = active_voice_slot_for_url(&s.live_url) {
            if !trimmed.is_empty() && s.key_slot(voice_slot).trim().is_empty() {
                match seal_secret(voice_slot, trimmed) {
                    Ok(()) => {
                        if let Some(slot_ref) = s.key_slot_mut(voice_slot) {
                            *slot_ref = trimmed.to_string();
                        }
                        remove_legacy_secret(KEY_VOICE);
                        st.migrated_from_a2 = true;
                    }
                    Err(e) => {
                        st.note = redact_text(&format!("迁移旧版 voice_key 失败: {e:#}"));
                    }
                }
            } else {
                remove_legacy_secret(KEY_VOICE);
            }
        } else {
            // Unknown/custom URL: preserve legacy `voice_key.dat` so user doesn't lose an unmigrated secret.
            st.note = "检测到旧版 voice_key.dat，但当前语音地址无匹配槽位，已保留待迁移".into();
        }
    }
}

/// Sanitizes non-secret fields individually on load so a single invalid field never wipes
/// valid settings or any of the 8 decrypted Android Keystore API keys.
fn sanitize_loaded_settings(s: &mut AndroidSettings, notes: &mut Vec<String>) {
    let def = AndroidSettings::default();
    s.provider_url = s.provider_url.trim().to_string();
    if !s.provider_url.is_empty() && !valid_http_url(&s.provider_url, false) {
        notes.push("provider_url 无效已清空".into());
        s.provider_url.clear();
    }
    s.xiaoma_url = s.xiaoma_url.trim().to_string();
    if !s.xiaoma_url.is_empty() && !valid_http_url(&s.xiaoma_url, false) {
        notes.push("xiaoma_url 无效已清空".into());
        s.xiaoma_url.clear();
    }
    s.provider_model = s.provider_model.trim().to_string();
    if s.provider_model.is_empty() {
        s.provider_model = def.provider_model;
    }
    s.auth_mode = s.auth_mode.trim().to_lowercase();
    if s.auth_mode != "api_key" && s.auth_mode != "chatgpt" {
        s.auth_mode = def.auth_mode;
    }
    s.live_url = s.live_url.trim().to_string();
    if s.live_url.is_empty() || !valid_http_url(&s.live_url, true) {
        if !s.live_url.is_empty() {
            notes.push("live_url 无效已重置".into());
        }
        s.live_url = def.live_url;
    }
    s.live_model = s.live_model.trim().to_string();
    s.transcribe_url = s.transcribe_url.trim().to_string();
    if s.transcribe_url.is_empty() || !valid_http_url(&s.transcribe_url, false) {
        if !s.transcribe_url.is_empty() {
            notes.push("transcribe_url 无效已重置".into());
        }
        s.transcribe_url = def.transcribe_url;
    }
    s.transcribe_model = s.transcribe_model.trim().to_string();
    if s.transcribe_model.is_empty() {
        s.transcribe_model = def.transcribe_model;
    }
    s.voice_mode = s.voice_mode.trim().to_lowercase();
    if s.voice_mode != "ptt" && s.voice_mode != "open_mic" {
        notes.push("voice_mode 无效已重置".into());
        s.voice_mode = def.voice_mode;
    }
    if s.sample_rate != 16000 && s.sample_rate != 48000 {
        notes.push("sample_rate 无效已重置".into());
        s.sample_rate = def.sample_rate;
    }
    if !s.budget_daily_usd.is_finite() || s.budget_daily_usd < 0.0 {
        notes.push("budget_daily_usd 无效已重置".into());
        s.budget_daily_usd = 0.0;
    }
    if !s.budget_total_usd.is_finite() || s.budget_total_usd < 0.0 {
        notes.push("budget_total_usd 无效已重置".into());
        s.budget_total_usd = 0.0;
    }
    s.budget_since = s.budget_since.trim().to_string();
    if !s.budget_since.is_empty()
        && chrono::NaiveDate::parse_from_str(&s.budget_since, "%Y-%m-%d").is_err()
    {
        notes.push("budget_since 无效已清空".into());
        s.budget_since.clear();
    }
    if s.budget_refresh_s != 0 && !(30..=3600).contains(&s.budget_refresh_s) {
        notes.push("budget_refresh_s 无效已重置".into());
        s.budget_refresh_s = def.budget_refresh_s;
    }
    s.proxy = s.proxy.trim().to_string();
    match crate::proxy::parse(&s.proxy) {
        Ok(mode) => crate::proxy::set(mode),
        Err(e) => {
            notes.push(format!("proxy 无效已重置: {e}"));
            s.proxy.clear();
            if let Ok(mode) = crate::proxy::parse("") {
                crate::proxy::set(mode);
            }
        }
    }
}

pub fn load_from_disk() -> AndroidSettings {
    let mut s = AndroidSettings::default();
    let mut st = StorageState {
        mode: if crate::wincrypt::keystore_ready() {
            "android_keystore_per_preset".into()
        } else {
            let err = crate::wincrypt::last_init_error().unwrap_or_default();
            if err.is_empty() {
                "keystore_not_initialized".into()
            } else {
                format!("keystore_error: {}", redact_text(&err))
            }
        },
        migrated_from_a2: false,
        note: String::new(),
    };
    let mut notes: Vec<String> = Vec::new();

    if let Some(path) = settings_path() {
        match std::fs::read_to_string(&path) {
            Ok(txt) => match serde_json::from_str::<Value>(&txt) {
                Ok(raw_val) => {
                    match serde_json::from_value::<PersistedSettings>(raw_val.clone()) {
                        Ok(parsed) => s.apply_persisted(parsed),
                        Err(e) => {
                            let msg = format!("settings.json 字段解析失败（已保留默认值与加密密钥）: {e}");
                            eprintln!("[SayHand] {}", redact_text(&msg));
                            notes.push(msg);
                        }
                    }

                    // Load each isolated key slot from `<files_dir>/secrets/<slot>.dat`.
                    for slot in ALL_KEY_SLOTS {
                        match unseal_secret(slot) {
                            Ok(Some(val)) => {
                                if let Some(target) = s.key_slot_mut(slot) {
                                    *target = val;
                                }
                            }
                            Ok(None) => {}
                            Err(e) => {
                                notes.push(format!("读取独立加密槽位 {slot} 失败: {e:#}"));
                            }
                        }
                    }

                    // Migrate any legacy A2 plaintext keys inside `settings.json` into per-preset Keystore slots.
                    if has_legacy_key_fields(&raw_val) {
                        let mut migrate_ok = true;
                        let mut migrated_count = 0usize;
                        let active_slot = active_provider_slot(&s);
                        let voice_slot = active_voice_slot_for_url(&s.live_url).unwrap_or(KEY_VOICE_OPENAI);
                        let mappings: [(&str, &str); 3] = [
                            (KEY_PROVIDER, active_slot),
                            (KEY_VOICE, voice_slot),
                            (KEY_ADMIN, KEY_ADMIN),
                        ];
                        for (legacy_field, target_slot) in mappings {
                            let legacy = raw_val
                                .get(legacy_field)
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            if !legacy.is_empty() && s.key_slot(target_slot).trim().is_empty() {
                                if let Err(e) = seal_secret(target_slot, &legacy) {
                                    migrate_ok = false;
                                    st.mode = "migration_pending_keystore_error".into();
                                    notes.push(redact_text(&format!(
                                        "A2 明文迁移失败（原文件已保留未删除）: {e:#}"
                                    )));
                                } else {
                                    if let Some(slot_ref) = s.key_slot_mut(target_slot) {
                                        *slot_ref = legacy;
                                    }
                                    migrated_count += 1;
                                }
                            }
                        }
                        for slot in ALL_KEY_SLOTS {
                            let legacy = raw_val
                                .get(slot)
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .trim()
                                .to_string();
                            if !legacy.is_empty() && s.key_slot(slot).trim().is_empty() {
                                if let Err(e) = seal_secret(slot, &legacy) {
                                    migrate_ok = false;
                                    st.mode = "migration_pending_keystore_error".into();
                                    notes.push(redact_text(&format!("明文槽位迁移失败: {e:#}")));
                                } else {
                                    if let Some(slot_ref) = s.key_slot_mut(slot) {
                                        *slot_ref = legacy;
                                    }
                                    migrated_count += 1;
                                }
                            }
                        }
                        if migrate_ok {
                            sanitize_loaded_settings(&mut s, &mut notes);
                            if let Err(e) = write_persisted(&s.persisted()) {
                                st.mode = "migration_pending_keystore_error".into();
                                notes.push(redact_text(&format!("迁移后重写 settings.json 失败: {e:#}")));
                            } else {
                                st.mode = "android_keystore_per_preset".into();
                                st.migrated_from_a2 = migrated_count > 0;
                                notes.push(if migrated_count > 0 {
                                    format!("已将 {migrated_count} 个明文 Key 迁移至独立 Keystore 槽位")
                                } else {
                                    "已清理 settings.json 中的旧版 Key 字段".into()
                                });
                            }
                        }
                    }

                    // Migrate legacy A3 shared `provider_key.dat` / `voice_key.dat` into per-preset slots.
                    migrate_legacy_slot_files(&mut s, &mut st);
                }
                Err(e) => {
                    let msg = format!("settings.json JSON 解析失败（已保留加密密钥）: {e}");
                    eprintln!("[SayHand] {}", redact_text(&msg));
                    notes.push(msg);
                    for slot in ALL_KEY_SLOTS {
                        if let Ok(Some(val)) = unseal_secret(slot)
                            && let Some(target) = s.key_slot_mut(slot)
                        {
                            *target = val;
                        }
                    }
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                for slot in ALL_KEY_SLOTS {
                    if let Ok(Some(val)) = unseal_secret(slot)
                        && let Some(target) = s.key_slot_mut(slot)
                    {
                        *target = val;
                    }
                }
            }
            Err(e) => {
                let msg = format!("读取 settings.json 失败（已保留加密密钥）: {e}");
                eprintln!("[SayHand] {}", redact_text(&msg));
                notes.push(msg);
                for slot in ALL_KEY_SLOTS {
                    if let Ok(Some(val)) = unseal_secret(slot)
                        && let Some(target) = s.key_slot_mut(slot)
                    {
                        *target = val;
                    }
                }
            }
        }
    } else {
        for slot in ALL_KEY_SLOTS {
            if let Ok(Some(val)) = unseal_secret(slot)
                && let Some(target) = s.key_slot_mut(slot)
            {
                *target = val;
            }
        }
    }

    sanitize_loaded_settings(&mut s, &mut notes);
    if !notes.is_empty() {
        let joined = redact_text(&notes.join("；"));
        if st.note.is_empty() {
            st.note = joined;
        } else {
            st.note = redact_text(&format!("{}；{joined}", st.note));
        }
    }
    if let Ok(mut g) = cache().lock() {
        *g = s.clone();
    }
    if let Ok(mut g) = storage_state().lock() {
        *g = st;
    }
    s
}

pub fn current() -> AndroidSettings {
    cache().lock().map(|g| g.clone()).unwrap_or_default()
}

pub fn storage_info() -> (String, bool, String) {
    storage_state()
        .lock()
        .map(|g| (g.mode.clone(), g.migrated_from_a2, g.note.clone()))
        .unwrap_or_else(|_| ("unknown".into(), false, String::new()))
}

/// Save settings JSON:
/// - Non-secret fields are written to `settings.json` (zero plaintext keys).
/// - Each secret slot (`xiaoma_key`, `official_openai_key`, `official_deepseek_key`, `custom_key`,
///   `voice_openai_key`, `voice_deepseek_key`, `admin_key`) is encrypted into its OWN Keystore alias
///   and `.dat` file ONLY when supplied as non-empty, or deleted when `clear_<slot>: true` is set.
/// - Legacy fields `provider_key` / `voice_key` are routed strictly to the active preset's slot.
pub fn save_json(raw_json: &str) -> Result<AndroidSettings> {
    let val: Value = serde_json::from_str(raw_json).context("设置 JSON 格式无效")?;
    let obj = val.as_object().context("设置 JSON 必须为对象")?;

    let mut next = current();

    if let Some(v) = obj.get("provider_url").and_then(Value::as_str) {
        next.provider_url = v.into();
    }
    if let Some(v) = obj.get("provider_model").and_then(Value::as_str) {
        next.provider_model = v.into();
    }
    if let Some(v) = obj.get("xiaoma_url").and_then(Value::as_str) {
        next.xiaoma_url = v.into();
    }
    if let Some(v) = obj.get("auth_mode").and_then(Value::as_str) {
        next.auth_mode = v.into();
    }
    if let Some(v) = obj.get("live_url").and_then(Value::as_str) {
        next.live_url = v.into();
    }
    if let Some(v) = obj.get("live_model").and_then(Value::as_str) {
        next.live_model = v.into();
    }
    if let Some(v) = obj.get("transcribe_url").and_then(Value::as_str) {
        next.transcribe_url = v.into();
    }
    if let Some(v) = obj.get("transcribe_model").and_then(Value::as_str) {
        next.transcribe_model = v.into();
    }
    if let Some(v) = obj.get("twice").and_then(Value::as_bool) {
        next.twice = v;
    }
    if let Some(v) = obj.get("precise_click").and_then(Value::as_bool) {
        next.precise_click = v;
    }
    if let Some(v) = obj.get("voice_mode").and_then(Value::as_str) {
        next.voice_mode = v.into();
    }
    if let Some(v) = obj.get("sample_rate").and_then(Value::as_u64) {
        next.sample_rate = v as u32;
    }
    if let Some(v) = obj.get("proxy").and_then(Value::as_str) {
        next.proxy = v.into();
    }
    if let Some(v) = obj.get("budget_daily_usd") {
        if let Some(n) = v.as_f64() {
            next.budget_daily_usd = n;
        } else if let Some(s) = v.as_str() {
            next.budget_daily_usd = if s.trim().is_empty() {
                0.0
            } else {
                s.trim().parse::<f64>().context("每日预算上限格式无效")?
            };
        }
    }
    if let Some(v) = obj.get("budget_total_usd") {
        if let Some(n) = v.as_f64() {
            next.budget_total_usd = n;
        } else if let Some(s) = v.as_str() {
            next.budget_total_usd = if s.trim().is_empty() {
                0.0
            } else {
                s.trim().parse::<f64>().context("预算总金额格式无效")?
            };
        }
    }
    if let Some(v) = obj.get("budget_since").and_then(Value::as_str) {
        next.budget_since = v.into();
    }
    if let Some(v) = obj.get("budget_refresh_s").and_then(Value::as_u64) {
        next.budget_refresh_s = v;
    }
    if let Some(v) = obj.get("show_on_ball").and_then(Value::as_bool) {
        next.show_on_ball = v;
    }
    if let Some(v) = obj.get("minicpm_omni_enabled").and_then(Value::as_bool) {
        next.minicpm_omni_enabled = v;
    }
    if is_minicpm_omni_model(&next.live_model) {
        next.minicpm_omni_enabled = true;
    } else if next.live_model.eq_ignore_ascii_case(MINICPM_MODEL)
        && obj.get("live_model").is_some()
        && obj.get("minicpm_omni_enabled").and_then(Value::as_bool) != Some(true)
    {
        next.minicpm_omni_enabled = false;
    }

    let mut pending_updates: Vec<(&'static str, String)> = Vec::new();
    let mut explicitly_touched: Vec<&'static str> = Vec::new();

    for slot in ALL_KEY_SLOTS {
        let clear_flag = format!("clear_{slot}");
        let should_clear = obj.get(&clear_flag).and_then(Value::as_bool).unwrap_or(false);
        if should_clear {
            pending_updates.push((slot, String::new()));
            explicitly_touched.push(slot);
        } else if let Some(v) = obj.get(slot).and_then(Value::as_str) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                Key::from(slot, trimmed)?;
                pending_updates.push((slot, trimmed.to_string()));
                explicitly_touched.push(slot);
            }
        }
    }

    // Backward-compatible legacy `provider_key` routes strictly to the active preset's slot.
    let active_slot = active_provider_slot(&next);
    if !explicitly_touched.contains(&active_slot) {
        let should_clear = obj
            .get("clear_provider_key")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if should_clear {
            pending_updates.push((active_slot, String::new()));
        } else if let Some(v) = obj.get(KEY_PROVIDER).and_then(Value::as_str) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                Key::from(active_slot, trimmed)?;
                pending_updates.push((active_slot, trimmed.to_string()));
            }
        }
    }

    // Backward-compatible legacy `voice_key` routes strictly to the active voice slot.
    let target_voice_url = active_voice_target_url(&next).to_string();
    if let Some(v_slot) = active_voice_slot_for_url(&target_voice_url)
        && !explicitly_touched.contains(&v_slot)
    {
        let should_clear = obj
            .get("clear_voice_key")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if should_clear {
            pending_updates.push((v_slot, String::new()));
        } else if let Some(v) = obj.get(KEY_VOICE).and_then(Value::as_str) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                Key::from(v_slot, trimmed)?;
                pending_updates.push((v_slot, trimmed.to_string()));
            }
        }
    }

    for (slot, val) in &pending_updates {
        if let Some(field) = next.key_slot_mut(slot) {
            *field = val.clone();
        }
    }

    let validated = normalize_and_validate(next)?;

    // Seal changed keys FIRST using each slot's own Android Keystore alias before committing settings.json.
    for (slot, val) in &pending_updates {
        seal_secret(slot, val).with_context(|| format!("加密保存 {slot} 失败"))?;
    }

    write_persisted(&validated.persisted())?;

    if let Ok(mut g) = cache().lock() {
        *g = validated.clone();
    }
    if let Ok(mut g) = storage_state().lock() {
        g.mode = "android_keystore_per_preset".into();
        if !g.note.contains("已将") {
            g.note.clear();
        }
    }
    Ok(validated)
}

pub fn clear_key(name: &str) -> Result<AndroidSettings> {
    let mut s = current();
    let target_slot = match name {
        KEY_PROVIDER => active_provider_slot(&s),
        KEY_VOICE => active_voice_slot_for_url(active_voice_target_url(&s))
            .context("当前语音地址没有匹配的独立 Key 槽位，未删除任何密钥")?,
        other if ALL_KEY_SLOTS.contains(&other) => {
            ALL_KEY_SLOTS.iter().copied().find(|k| *k == other).unwrap()
        }
        _ => bail!("未知的密钥名称: {name}"),
    };
    seal_secret(target_slot, "")?;
    if let Some(field) = s.key_slot_mut(target_slot) {
        field.clear();
    }
    if let Ok(mut g) = cache().lock() {
        *g = s.clone();
    }
    Ok(s)
}

pub fn clear_keys() -> Result<AndroidSettings> {
    let mut s = current();
    for slot in ALL_KEY_SLOTS {
        seal_secret(slot, "")?;
        if let Some(field) = s.key_slot_mut(slot) {
            field.clear();
        }
    }
    remove_legacy_secret(KEY_PROVIDER);
    remove_legacy_secret(KEY_VOICE);
    if let Ok(mut g) = cache().lock() {
        *g = s.clone();
    }
    Ok(s)
}

fn slot_status_json(s: &AndroidSettings, slot: &str) -> Value {
    let raw = s.key_slot(slot);
    json!({
        "has": !raw.is_empty(),
        "mask": mask_key(raw),
        "tail": key_tail(raw),
    })
}

/// Returns settings with all keys strictly masked (safe for logs, self-check, and UI display).
pub fn redacted_json() -> String {
    let s = current();
    let (mode, migrated, note) = storage_info();
    let preset_id = detect_model_preset_with_auth(&s.provider_url, &s.provider_model, &s.auth_mode);
    let key_preset_id = detect_model_preset(&s.provider_url, &s.provider_model);
    let active_slot = preset_key_slot(key_preset_id);
    let active_key_raw = s.key_slot(active_slot);

    let voice_target = active_voice_target_url(&s);
    let (voice_slot_used, voice_key_raw, voice_reused) =
        match effective_voice_key_raw(&s, voice_target) {
            Some((slot, raw, reused)) => (slot, raw, reused),
            None => (
                active_voice_slot_for_url(voice_target).unwrap_or(active_slot),
                "",
                false,
            ),
        };

    let mut keys_obj = serde_json::Map::new();
    for slot in ALL_KEY_SLOTS {
        keys_obj.insert(slot.to_string(), slot_status_json(&s, slot));
    }

    let v: Value = json!({
        "preset_id": preset_id,
        "is_subscription": s.auth_mode == "chatgpt",
        "active_key_slot": active_slot,
        "provider_url": s.provider_url,
        "provider_model": s.provider_model,
        "xiaoma_url": s.xiaoma_url,
        "auth_mode": s.auth_mode,
        "has_provider_key": !active_key_raw.is_empty(),
        "provider_key_mask": mask_key(active_key_raw),
        "provider_key_tail": key_tail(active_key_raw),
        "live_url": s.live_url,
        "live_model": s.live_model,
        "transcribe_url": s.transcribe_url,
        "transcribe_model": s.transcribe_model,
        "twice": s.twice,
        "precise_click": s.precise_click,
        "active_voice_key_slot": voice_slot_used,
        "has_voice_key": !voice_key_raw.is_empty(),
        "voice_key_reused": voice_reused,
        "voice_key_mask": mask_key(voice_key_raw),
        "voice_key_tail": key_tail(voice_key_raw),
        "has_admin_key": !s.admin_key.is_empty(),
        "admin_key_mask": mask_key(&s.admin_key),
        "admin_key_tail": key_tail(&s.admin_key),
        "keys": Value::Object(keys_obj),
        "voice_mode": s.voice_mode,
        "sample_rate": s.sample_rate,
        "proxy": s.proxy,
        "budget_daily_usd": s.budget_daily_usd,
        "budget_total_usd": s.budget_total_usd,
        "budget_since": s.budget_since,
        "budget_refresh_s": s.budget_refresh_s,
        "show_on_ball": s.show_on_ball,
        "minicpm_omni_enabled": s.minicpm_omni_enabled || is_minicpm_omni_model(&s.live_model),
        "minicpm_hybrid_enabled": is_minicpm_hybrid_model(&s.live_model),
        "gemini_live_enabled": is_gemini_live_model(&s.live_model) || is_gemini_url(&s.live_url),
        "gemini_live_hybrid_enabled": is_gemini_hybrid_model(&s.live_model),
        "storage": mode,
        "migrated_from_a2": migrated,
        "migration_note": note,
        "plaintext_keys_on_disk": has_plaintext_keys_on_disk(),
    });
    v.to_string()
}

/// Edit screen receives non-secret fields plus masked tails (never exposes plaintext keys back to UI).
pub fn editable_json() -> String {
    redacted_json()
}

/// Resolves the API key for voice requests strictly matching the target endpoint's provider.
/// Never leaks a gateway key to official OpenAI/DeepSeek, or an official key to a gateway.
pub fn effective_voice_key(s: &AndroidSettings, target_url: &str) -> Result<Key> {
    if let Some((slot, raw, _)) = effective_voice_key_raw(s, target_url) {
        return Key::from(slot, raw);
    }
    if is_gemini_url(target_url) {
        bail!("未填写 Gemini API Key（请在设置页 Gemini Live 语音选项下填写）");
    }
    if is_modelbest_url(target_url) {
        bail!("未填写面壁 MiniCPM-o 5.5 API Key（请在设置页 MiniCPM 语音选项下填写）");
    } else if same_url(target_url, OPENAI_URL) {
        bail!("未填写官方 OpenAI 语音/主模型 API Key（请在设置页填写）");
    } else if same_url(target_url, DEEPSEEK_URL) {
        bail!("未填写官方 DeepSeek 语音/主模型 API Key（请在设置页填写）");
    } else {
        bail!("未填写对应网关 API Key（不会向自定义地址发送官方 Key）");
    }
}

pub fn redact_text(s: &str) -> String {
    let cur = current();
    let mut out = crate::quota::redact_secrets(s);
    for slot in ALL_KEY_SLOTS {
        let secret = cur.key_slot(slot).trim();
        if !secret.is_empty() {
            out = out.replace(secret, "[key]");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_use_official_voice_and_editable_provider() {
        let s = AndroidSettings::default();
        assert_eq!(s.provider_url, "");
        assert_eq!(s.live_url, OPENAI_URL);
        assert_eq!(s.transcribe_url, OPENAI_URL);
        assert_eq!(s.live_model, "gpt-live-1.2");
        assert_eq!(s.transcribe_model, "gpt-transcribe");
        assert!(!s.twice);
        assert_eq!(s.sample_rate, 16000);
        assert_eq!(s.voice_mode, "ptt");
        assert_eq!(s.auth_mode, "api_key");
    }

    #[test]
    fn validation_rejects_bad_urls_rates_and_budget() {
        let mut s = AndroidSettings::default();
        s.provider_url = "ftp://bad.example".into();
        assert!(normalize_and_validate(s).is_err());

        let mut s = AndroidSettings::default();
        s.budget_since = "2026/12/01".into();
        assert!(normalize_and_validate(s).is_err());

        let mut s = AndroidSettings::default();
        s.budget_refresh_s = 10;
        assert!(normalize_and_validate(s).is_err());

        let mut s = AndroidSettings::default();
        s.twice = true;
        s.budget_since = "2026-12-01".into();
        s.budget_refresh_s = 300;
        assert!(normalize_and_validate(s).is_ok());
    }

    #[test]
    fn per_preset_provider_keys_never_cross_contaminate() {
        let mut s = AndroidSettings {
            provider_url: "http://192.168.1.41:3425/v1".into(),
            provider_model: "codex/gpt-6.1-terra".into(),
            xiaoma_key: "xm-secret-1111".into(),
            official_openai_key: "sk-proj-openai-2222".into(),
            official_deepseek_key: "sk-deepseek-3333".into(),
            custom_key: "custom-4444".into(),
            ..Default::default()
        };
        assert_eq!(active_provider_slot(&s), KEY_XIAOMA);
        assert_eq!(
            effective_provider_key(&s).unwrap().bearer().to_str().unwrap(),
            "Bearer xm-secret-1111"
        );

        s.provider_model = "auto/deepseek-v4.1-flash".into();
        assert_eq!(active_provider_slot(&s), KEY_XIAOMA);
        assert_eq!(
            effective_provider_key(&s).unwrap().bearer().to_str().unwrap(),
            "Bearer xm-secret-1111"
        );

        s.provider_url = OPENAI_URL.into();
        s.provider_model = "gpt-6.1-terra".into();
        assert_eq!(active_provider_slot(&s), KEY_OFFICIAL_OPENAI);
        assert_eq!(
            effective_provider_key(&s).unwrap().bearer().to_str().unwrap(),
            "Bearer sk-proj-openai-2222"
        );

        s.provider_url = DEEPSEEK_URL.into();
        s.provider_model = "deepseek-flash".into();
        assert_eq!(active_provider_slot(&s), KEY_OFFICIAL_DEEPSEEK);
        assert_eq!(
            effective_provider_key(&s).unwrap().bearer().to_str().unwrap(),
            "Bearer sk-deepseek-3333"
        );

        // If official DeepSeek key is missing, NEVER fall back to Xiaoma or OpenAI key.
        s.official_deepseek_key.clear();
        assert!(effective_provider_key(&s).is_err());

        s.provider_url = "https://other.example/v1".into();
        s.provider_model = "other-model".into();
        assert_eq!(active_provider_slot(&s), KEY_CUSTOM);
        assert_eq!(
            effective_provider_key(&s).unwrap().bearer().to_str().unwrap(),
            "Bearer custom-4444"
        );
    }

    #[test]
    fn never_leaks_keys_across_voice_endpoints() {
        let s = AndroidSettings {
            provider_url: "https://gateway.example/v1".into(),
            provider_model: "codex/gpt-6.1-terra".into(),
            xiaoma_key: "xm-gateway-only-123456".into(),
            official_openai_key: "sk-proj-official-987654".into(),
            official_deepseek_key: "sk-ds-official-555555".into(),
            ..Default::default()
        };
        assert_eq!(
            effective_voice_key(&s, OPENAI_URL).unwrap().bearer().to_str().unwrap(),
            "Bearer sk-proj-official-987654"
        );
        assert_eq!(
            effective_voice_key(&s, DEEPSEEK_URL).unwrap().bearer().to_str().unwrap(),
            "Bearer sk-ds-official-555555"
        );
        assert_eq!(
            effective_voice_key(&s, "https://gateway.example/v1")
                .unwrap()
                .bearer()
                .to_str()
                .unwrap(),
            "Bearer xm-gateway-only-123456"
        );
        // Official key must never leak to an unknown third-party URL.
        assert!(effective_voice_key(&s, "https://evil.example/v1").is_err());

        // Xiaoma key must never leak to official OpenAI when official key is missing.
        let s_no_official = AndroidSettings {
            provider_url: "https://gateway.example/v1".into(),
            provider_model: "codex/gpt-6.1-terra".into(),
            xiaoma_key: "xm-gateway-only-123456".into(),
            ..Default::default()
        };
        assert!(effective_voice_key(&s_no_official, OPENAI_URL).is_err());
        assert!(effective_voice_key(&s_no_official, DEEPSEEK_URL).is_err());
    }

    #[test]
    fn key_tail_masks_safely() {
        assert_eq!(key_tail(""), "");
        assert_eq!(key_tail("abcd"), "****");
        assert_eq!(key_tail("12345"), "···45");
        assert_eq!(key_tail("sk-proj-1234567890ABCD"), "····ABCD");
    }

    #[test]
    fn detects_legacy_key_fields() {
        let clean = json!({"provider_url": "", "twice": true});
        assert!(!has_legacy_key_fields(&clean));
        let legacy = json!({"provider_url": "", "provider_key": "sk-old"});
        assert!(has_legacy_key_fields(&legacy));
        let legacy_slot = json!({"provider_url": "", "official_openai_key": "sk-old"});
        assert!(has_legacy_key_fields(&legacy_slot));
    }

    #[test]
    fn detects_chatgpt_subscription_vs_official_api_preset() {
        assert_eq!(
            detect_model_preset_with_auth(OPENAI_URL, "gpt-6.1-terra", "chatgpt"),
            "chatgpt_plan"
        );
        assert_eq!(
            detect_model_preset_with_auth(OPENAI_URL, "gpt-6.1-terra", "api_key"),
            "official_gpt"
        );
        assert_eq!(
            detect_model_preset_with_auth("http://192.168.1.41:3425/v1", "codex/gpt-6.1-terra", "chatgpt"),
            "chatgpt_plan"
        );
        assert_eq!(preset_key_slot("chatgpt_plan"), KEY_OFFICIAL_OPENAI);
    }
}
