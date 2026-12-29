//! Android A2 plaintext settings stored in app-private `<files_dir>/settings.json` (mode 0600).
//! API keys are stored in plaintext here for A2 only; A3 migrates secret storage to Android Keystore.

use crate::config::OPENAI_URL;
use crate::key::Key;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

pub const DEFAULT_PROVIDER_URL: &str = ""; // Xiaoma gateway URL is user-configured (not hardcoded in repo)
pub const DEFAULT_PROVIDER_MODEL: &str = "gpt-6.1-terra";
pub const DEFAULT_LIVE_URL: &str = OPENAI_URL;
pub const DEFAULT_LIVE_MODEL: &str = "gpt-live-1.2";
pub const DEFAULT_TRANSCRIBE_URL: &str = OPENAI_URL;
pub const DEFAULT_TRANSCRIBE_MODEL: &str = "gpt-transcribe";
pub const DEFAULT_VOICE_MODE: &str = "ptt";
pub const DEFAULT_SAMPLE_RATE: u32 = 16000;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AndroidSettings {
    /// Main model gateway base URL (defaults to empty placeholder for Xiaoma gateway; user-editable).
    pub provider_url: String,
    /// Main model name.
    pub provider_model: String,
    /// Main model / gateway API key (plaintext in app-private dir for A2; A3 -> Keystore).
    pub provider_key: String,
    /// Realtime voice Live API base URL (defaults to official OpenAI).
    pub live_url: String,
    /// Realtime voice Live model (e.g. "gpt-live-1.2"; empty = Gate + Transcriber piece mode).
    pub live_model: String,
    /// Push-to-talk transcription API base URL (defaults to official OpenAI).
    pub transcribe_url: String,
    /// Transcription model (e.g. "gpt-transcribe").
    pub transcribe_model: String,
    /// Official voice API key (plaintext in app-private dir for A2; A3 -> Keystore).
    pub voice_key: String,
    /// Default voice mode: "ptt" | "open_mic".
    pub voice_mode: String,
    /// AudioRecord capture sample rate: 16000 | 48000.
    pub sample_rate: u32,
    /// Optional HTTP proxy address (empty = direct on Android, "none" = direct).
    pub proxy: String,
}

impl Default for AndroidSettings {
    fn default() -> Self {
        Self {
            provider_url: DEFAULT_PROVIDER_URL.into(),
            provider_model: DEFAULT_PROVIDER_MODEL.into(),
            provider_key: String::new(),
            live_url: DEFAULT_LIVE_URL.into(),
            live_model: DEFAULT_LIVE_MODEL.into(),
            transcribe_url: DEFAULT_TRANSCRIBE_URL.into(),
            transcribe_model: DEFAULT_TRANSCRIBE_MODEL.into(),
            voice_key: String::new(),
            voice_mode: DEFAULT_VOICE_MODE.into(),
            sample_rate: DEFAULT_SAMPLE_RATE,
            proxy: String::new(),
        }
    }
}

static CACHE: OnceLock<Mutex<AndroidSettings>> = OnceLock::new();

fn cache() -> &'static Mutex<AndroidSettings> {
    CACHE.get_or_init(|| Mutex::new(AndroidSettings::default()))
}

fn settings_path() -> Option<PathBuf> {
    let dir = crate::android::self_check::files_dir();
    if dir.is_empty() {
        return None;
    }
    Some(PathBuf::from(dir).join("settings.json"))
}

fn valid_http_url(url: &str, allow_ws: bool) -> bool {
    url.starts_with("https://")
        || url.starts_with("http://")
        || (allow_ws && (url.starts_with("wss://") || url.starts_with("ws://")))
}

fn normalize_and_validate(mut s: AndroidSettings) -> Result<AndroidSettings> {
    s.provider_url = s.provider_url.trim().to_string();
    s.provider_model = s.provider_model.trim().to_string();
    s.provider_key = s.provider_key.trim().to_string();
    s.live_url = s.live_url.trim().to_string();
    s.live_model = s.live_model.trim().to_string();
    s.transcribe_url = s.transcribe_url.trim().to_string();
    s.transcribe_model = s.transcribe_model.trim().to_string();
    s.voice_key = s.voice_key.trim().to_string();
    s.voice_mode = s.voice_mode.trim().to_lowercase();
    s.proxy = s.proxy.trim().to_string();

    if !s.provider_url.is_empty() && !valid_http_url(&s.provider_url, false) {
        bail!("主模型 provider 地址须以 https:// 或 http:// 开头（或留空）");
    }
    if s.provider_model.is_empty() {
        s.provider_model = DEFAULT_PROVIDER_MODEL.into();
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
    let proxy_mode = crate::proxy::parse(&s.proxy).map_err(|e| anyhow::anyhow!("{e}"))?;
    crate::proxy::set(proxy_mode);
    Ok(s)
}

fn mask_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.len() <= 8 {
        return "****".into();
    }
    let tail = &trimmed[trimmed.len() - 4..];
    let head_len = trimmed.len().min(6);
    format!("{}****{tail}", &trimmed[..head_len])
}

pub fn load_from_disk() -> AndroidSettings {
    let loaded = settings_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|txt| serde_json::from_str::<AndroidSettings>(&txt).ok())
        .and_then(|s| normalize_and_validate(s).ok())
        .unwrap_or_default();
    if let Ok(mut g) = cache().lock() {
        *g = loaded.clone();
    }
    loaded
}

pub fn current() -> AndroidSettings {
    cache().lock().map(|g| g.clone()).unwrap_or_default()
}

pub fn save_json(raw_json: &str) -> Result<AndroidSettings> {
    let parsed: AndroidSettings = serde_json::from_str(raw_json).context("设置 JSON 格式无效")?;
    let validated = normalize_and_validate(parsed)?;
    let path = settings_path().context("files_dir 未初始化，无法保存设置")?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let part = path.with_extension("json.part");
    let serialized = serde_json::to_string_pretty(&validated)?;
    std::fs::write(&part, serialized.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&part, &path).context("写入 settings.json 失败")?;
    if let Ok(mut g) = cache().lock() {
        *g = validated.clone();
    }
    Ok(validated)
}

pub fn clear_keys() -> Result<AndroidSettings> {
    let mut s = current();
    s.provider_key.clear();
    s.voice_key.clear();
    let json = serde_json::to_string(&s)?;
    save_json(&json)
}

/// Returns settings with keys masked (safe for logs, self-check, and main UI summaries).
pub fn redacted_json() -> String {
    let s = current();
    let v: Value = json!({
        "provider_url": s.provider_url,
        "provider_model": s.provider_model,
        "has_provider_key": !s.provider_key.is_empty(),
        "provider_key_mask": mask_key(&s.provider_key),
        "live_url": s.live_url,
        "live_model": s.live_model,
        "transcribe_url": s.transcribe_url,
        "transcribe_model": s.transcribe_model,
        "has_voice_key": !s.voice_key.is_empty(),
        "voice_key_mask": mask_key(&s.voice_key),
        "voice_mode": s.voice_mode,
        "sample_rate": s.sample_rate,
        "proxy": s.proxy,
        "storage": "plaintext_private_dir_a2",
    });
    v.to_string()
}

/// Returns full settings JSON strictly for populating local SettingsActivity input fields.
pub fn editable_json() -> String {
    serde_json::to_string(&current()).unwrap_or_else(|_| "{}".into())
}

/// Resolves the API key to use for voice requests without leaking a custom gateway key to official OpenAI.
pub fn effective_voice_key(s: &AndroidSettings, target_url: &str) -> Result<Key> {
    if !s.voice_key.trim().is_empty() {
        return Key::from("VOICE_API_KEY", &s.voice_key);
    }
    let same_origin = !s.provider_url.is_empty()
        && target_url.trim_end_matches('/').eq_ignore_ascii_case(s.provider_url.trim_end_matches('/'));
    if same_origin && !s.provider_key.trim().is_empty() {
        return Key::from("PROVIDER_API_KEY", &s.provider_key);
    }
    bail!("未填写语音 API Key（默认语音走官方接口，请在设置页填写）")
}

pub fn redact_text(s: &str) -> String {
    let cur = current();
    let mut out = crate::quota::redact_secrets(s);
    for secret in [cur.provider_key.trim(), cur.voice_key.trim()] {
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
        assert_eq!(s.sample_rate, 16000);
        assert_eq!(s.voice_mode, "ptt");
    }

    #[test]
    fn validation_rejects_bad_urls_and_rates() {
        let mut s = AndroidSettings::default();
        s.provider_url = "ftp://bad.example".into();
        assert!(normalize_and_validate(s).is_err());

        let mut s = AndroidSettings::default();
        s.sample_rate = 22050;
        assert!(normalize_and_validate(s).is_err());

        let mut s = AndroidSettings::default();
        s.voice_mode = "invalid".into();
        assert!(normalize_and_validate(s).is_err());

        let mut s = AndroidSettings::default();
        s.provider_url = "https://gateway.example/v1".into();
        s.sample_rate = 48000;
        s.voice_mode = "open_mic".into();
        assert!(normalize_and_validate(s).is_ok());
    }

    #[test]
    fn never_leaks_gateway_key_to_official_voice_endpoint() {
        let s = AndroidSettings {
            provider_url: "https://gateway.example/v1".into(),
            provider_key: "sk-gateway-only-123456".into(),
            voice_key: String::new(),
            ..Default::default()
        };
        assert!(effective_voice_key(&s, OPENAI_URL).is_err());
        assert!(effective_voice_key(&s, "https://gateway.example/v1").is_ok());
    }

    #[test]
    fn masks_keys() {
        assert_eq!(mask_key(""), "");
        assert_eq!(mask_key("12345"), "****");
        assert_eq!(mask_key("sk-proj-1234567890abcd"), "sk-pro****abcd");
    }
}
