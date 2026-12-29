//! Android A3 settings with Android Keystore encrypted secret storage and automatic A2 migration.
//!
//! - Non-secret settings live in `<files_dir>/settings.json` (mode 0600).
//! - Secret keys (`provider_key`, `voice_key`, `admin_key`) are encrypted via `wincrypt::seal`
//!   (Android Keystore AES-256-GCM) and stored in `<files_dir>/secrets/<name>.dat` (mode 0600).
//! - On startup, any legacy A2 plaintext keys inside `settings.json` are migrated to Keystore
//!   and stripped from `settings.json` atomically.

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
pub const DEFAULT_AUTH_MODE: &str = "api_key";
pub const DEFAULT_SAMPLE_RATE: u32 = 16000;
pub const DEFAULT_REFRESH_S: u64 = 300;

pub const KEY_PROVIDER: &str = "provider_key";
pub const KEY_VOICE: &str = "voice_key";
pub const KEY_ADMIN: &str = "admin_key";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct PersistedSettings {
    pub provider_url: String,
    pub provider_model: String,
    /// "api_key" | "chatgpt"
    pub auth_mode: String,
    pub live_url: String,
    pub live_model: String,
    pub transcribe_url: String,
    pub transcribe_model: String,
    /// Send screenshot requests twice concurrently and keep the quicker answer (costs ~2x).
    pub twice: bool,
    pub voice_mode: String,
    pub sample_rate: u32,
    pub proxy: String,
    pub budget_total_usd: f64,
    pub budget_since: String,
    pub budget_refresh_s: u64,
    pub show_on_ball: bool,
}

impl Default for PersistedSettings {
    fn default() -> Self {
        Self {
            provider_url: DEFAULT_PROVIDER_URL.into(),
            provider_model: DEFAULT_PROVIDER_MODEL.into(),
            auth_mode: DEFAULT_AUTH_MODE.into(),
            live_url: DEFAULT_LIVE_URL.into(),
            live_model: DEFAULT_LIVE_MODEL.into(),
            transcribe_url: DEFAULT_TRANSCRIBE_URL.into(),
            transcribe_model: DEFAULT_TRANSCRIBE_MODEL.into(),
            twice: false,
            voice_mode: DEFAULT_VOICE_MODE.into(),
            sample_rate: DEFAULT_SAMPLE_RATE,
            proxy: String::new(),
            budget_total_usd: 0.0,
            budget_since: String::new(),
            budget_refresh_s: DEFAULT_REFRESH_S,
            show_on_ball: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct AndroidSettings {
    pub provider_url: String,
    pub provider_model: String,
    pub provider_key: String,
    pub auth_mode: String,
    pub live_url: String,
    pub live_model: String,
    pub transcribe_url: String,
    pub transcribe_model: String,
    pub voice_key: String,
    pub admin_key: String,
    pub twice: bool,
    pub voice_mode: String,
    pub sample_rate: u32,
    pub proxy: String,
    pub budget_total_usd: f64,
    pub budget_since: String,
    pub budget_refresh_s: u64,
    pub show_on_ball: bool,
}

impl Default for AndroidSettings {
    fn default() -> Self {
        let p = PersistedSettings::default();
        Self {
            provider_url: p.provider_url,
            provider_model: p.provider_model,
            provider_key: String::new(),
            auth_mode: p.auth_mode,
            live_url: p.live_url,
            live_model: p.live_model,
            transcribe_url: p.transcribe_url,
            transcribe_model: p.transcribe_model,
            voice_key: String::new(),
            admin_key: String::new(),
            twice: p.twice,
            voice_mode: p.voice_mode,
            sample_rate: p.sample_rate,
            proxy: p.proxy,
            budget_total_usd: p.budget_total_usd,
            budget_since: p.budget_since,
            budget_refresh_s: p.budget_refresh_s,
            show_on_ball: p.show_on_ball,
        }
    }
}

impl AndroidSettings {
    fn persisted(&self) -> PersistedSettings {
        PersistedSettings {
            provider_url: self.provider_url.clone(),
            provider_model: self.provider_model.clone(),
            auth_mode: self.auth_mode.clone(),
            live_url: self.live_url.clone(),
            live_model: self.live_model.clone(),
            transcribe_url: self.transcribe_url.clone(),
            transcribe_model: self.transcribe_model.clone(),
            twice: self.twice,
            voice_mode: self.voice_mode.clone(),
            sample_rate: self.sample_rate,
            proxy: self.proxy.clone(),
            budget_total_usd: self.budget_total_usd,
            budget_since: self.budget_since.clone(),
            budget_refresh_s: self.budget_refresh_s,
            show_on_ball: self.show_on_ball,
        }
    }

    fn apply_persisted(&mut self, p: PersistedSettings) {
        self.provider_url = p.provider_url;
        self.provider_model = p.provider_model;
        self.auth_mode = p.auth_mode;
        self.live_url = p.live_url;
        self.live_model = p.live_model;
        self.transcribe_url = p.transcribe_url;
        self.transcribe_model = p.transcribe_model;
        self.twice = p.twice;
        self.voice_mode = p.voice_mode;
        self.sample_rate = p.sample_rate;
        self.proxy = p.proxy;
        self.budget_total_usd = p.budget_total_usd;
        self.budget_since = p.budget_since;
        self.budget_refresh_s = p.budget_refresh_s;
        self.show_on_ball = p.show_on_ball;
    }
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
            mode: "android_keystore_aes_gcm".into(),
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
    let sealed = crate::wincrypt::seal(trimmed.as_bytes())?;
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
    let plain = crate::wincrypt::unseal(&bytes)?;
    Ok(Some(String::from_utf8(plain).context("解密后的密钥编码无效")?))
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
    s.auth_mode = s.auth_mode.trim().to_lowercase();
    s.live_url = s.live_url.trim().to_string();
    s.live_model = s.live_model.trim().to_string();
    s.transcribe_url = s.transcribe_url.trim().to_string();
    s.transcribe_model = s.transcribe_model.trim().to_string();
    s.voice_key = s.voice_key.trim().to_string();
    s.admin_key = s.admin_key.trim().to_string();
    s.voice_mode = s.voice_mode.trim().to_lowercase();
    s.proxy = s.proxy.trim().to_string();
    s.budget_since = s.budget_since.trim().to_string();

    if !s.provider_url.is_empty() && !valid_http_url(&s.provider_url, false) {
        bail!("主模型 provider 地址须以 https:// 或 http:// 开头（或留空）");
    }
    if s.provider_model.is_empty() {
        s.provider_model = DEFAULT_PROVIDER_MODEL.into();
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
        .any(|k| obj.contains_key(*k))
}

fn write_persisted(p: &PersistedSettings) -> Result<()> {
    let path = settings_path().context("files_dir 未初始化，无法保存设置")?;
    let serialized = serde_json::to_string_pretty(p)?;
    write_atomic_private(&path, serialized.as_bytes())
}

pub fn load_from_disk() -> AndroidSettings {
    let mut s = AndroidSettings::default();
    let mut st = StorageState {
        mode: if crate::wincrypt::keystore_ready() {
            "android_keystore_aes_gcm".into()
        } else {
            "keystore_not_initialized".into()
        },
        migrated_from_a2: false,
        note: String::new(),
    };

    if let Some(path) = settings_path()
        && let Ok(txt) = std::fs::read_to_string(&path)
        && let Ok(raw_val) = serde_json::from_str::<Value>(&txt)
    {
        if let Ok(parsed) = serde_json::from_value::<PersistedSettings>(raw_val.clone()) {
            s.apply_persisted(parsed);
        }

        // Load already-encrypted secrets from `<files_dir>/secrets/*.dat`.
        for (name, slot) in [
            (KEY_PROVIDER, &mut s.provider_key),
            (KEY_VOICE, &mut s.voice_key),
            (KEY_ADMIN, &mut s.admin_key),
        ] {
            match unseal_secret(name) {
                Ok(Some(val)) => *slot = val,
                Ok(None) => {}
                Err(e) => {
                    st.note = redact_text(&format!("读取加密密钥 {name} 失败: {e:#}"));
                }
            }
        }

        // Migrate legacy A2 plaintext keys out of `settings.json` into Android Keystore.
        if has_legacy_key_fields(&raw_val) {
            let mut migrate_ok = true;
            let mut migrated_count = 0usize;
            for (name, slot) in [
                (KEY_PROVIDER, &mut s.provider_key),
                (KEY_VOICE, &mut s.voice_key),
                (KEY_ADMIN, &mut s.admin_key),
            ] {
                let legacy = raw_val
                    .get(name)
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if !legacy.is_empty() {
                    if let Err(e) = seal_secret(name, &legacy) {
                        migrate_ok = false;
                        st.mode = "migration_pending_keystore_error".into();
                        st.note = format!("A2 明文迁移失败（原文件已保留未删除）: {e:#}");
                        // Keep legacy value in memory so current session still works if needed.
                        *slot = legacy;
                    } else {
                        *slot = legacy;
                        migrated_count += 1;
                    }
                }
            }
            if migrate_ok {
                if let Ok(validated) = normalize_and_validate(s.clone()) {
                    s = validated;
                }
                if let Err(e) = write_persisted(&s.persisted()) {
                    st.mode = "migration_pending_keystore_error".into();
                    st.note = format!("迁移后重写 settings.json 失败: {e:#}");
                } else {
                    st.mode = "android_keystore_aes_gcm".into();
                    st.migrated_from_a2 = migrated_count > 0;
                    st.note = if migrated_count > 0 {
                        format!("已将 {migrated_count} 个 A2 明文 Key 迁移至 Android Keystore，并清除 settings.json 明文字段")
                    } else {
                        "已清理 settings.json 中的旧版空 Key 字段".into()
                    };
                }
            }
        }
    } else {
        // No settings.json yet, still attempt to read any encrypted secrets.
        for (name, slot) in [
            (KEY_PROVIDER, &mut s.provider_key),
            (KEY_VOICE, &mut s.voice_key),
            (KEY_ADMIN, &mut s.admin_key),
        ] {
            if let Ok(Some(val)) = unseal_secret(name) {
                *slot = val;
            }
        }
    }

    let final_s = match normalize_and_validate(s) {
        Ok(valid) => valid,
        Err(e) => {
            st.note = redact_text(&format!("已读取设置校验失败，已回退默认配置: {e:#}"));
            AndroidSettings::default()
        }
    };
    if let Ok(mut g) = cache().lock() {
        *g = final_s.clone();
    }
    if let Ok(mut g) = storage_state().lock() {
        *g = st;
    }
    final_s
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
/// - Secret fields (`provider_key`, `voice_key`, `admin_key`) are updated only when provided
///   as a non-empty string, or cleared when `clear_<name>: true` is passed.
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
    if let Some(v) = obj.get("voice_mode").and_then(Value::as_str) {
        next.voice_mode = v.into();
    }
    if let Some(v) = obj.get("sample_rate").and_then(Value::as_u64) {
        next.sample_rate = v as u32;
    }
    if let Some(v) = obj.get("proxy").and_then(Value::as_str) {
        next.proxy = v.into();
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

    let key_updates = [
        (KEY_PROVIDER, "clear_provider_key", next.provider_key.clone()),
        (KEY_VOICE, "clear_voice_key", next.voice_key.clone()),
        (KEY_ADMIN, "clear_admin_key", next.admin_key.clone()),
    ];
    let mut new_keys: [Option<String>; 3] = [None, None, None];
    for (idx, (field, clear_flag, _)) in key_updates.iter().enumerate() {
        let should_clear = obj.get(*clear_flag).and_then(Value::as_bool).unwrap_or(false);
        if should_clear {
            new_keys[idx] = Some(String::new());
        } else if let Some(v) = obj.get(*field).and_then(Value::as_str) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                new_keys[idx] = Some(trimmed.to_string());
            }
        }
    }

    if let Some(v) = &new_keys[0] {
        next.provider_key = v.clone();
    }
    if let Some(v) = &new_keys[1] {
        next.voice_key = v.clone();
    }
    if let Some(v) = &new_keys[2] {
        next.admin_key = v.clone();
    }

    let validated = normalize_and_validate(next)?;

    // Seal changed keys FIRST using Android Keystore before committing settings.json.
    for (idx, name) in [KEY_PROVIDER, KEY_VOICE, KEY_ADMIN].iter().enumerate() {
        if let Some(val) = &new_keys[idx] {
            seal_secret(name, val).with_context(|| format!("加密保存 {name} 失败"))?;
        }
    }

    write_persisted(&validated.persisted())?;

    if let Ok(mut g) = cache().lock() {
        *g = validated.clone();
    }
    if let Ok(mut g) = storage_state().lock() {
        g.mode = "android_keystore_aes_gcm".into();
        if !g.note.contains("已迁移") {
            g.note.clear();
        }
    }
    Ok(validated)
}

pub fn clear_key(name: &str) -> Result<AndroidSettings> {
    let mut s = current();
    match name {
        KEY_PROVIDER => {
            seal_secret(KEY_PROVIDER, "")?;
            s.provider_key.clear();
        }
        KEY_VOICE => {
            seal_secret(KEY_VOICE, "")?;
            s.voice_key.clear();
        }
        KEY_ADMIN => {
            seal_secret(KEY_ADMIN, "")?;
            s.admin_key.clear();
        }
        _ => bail!("未知的密钥名称: {name}"),
    }
    if let Ok(mut g) = cache().lock() {
        *g = s.clone();
    }
    Ok(s)
}

pub fn clear_keys() -> Result<AndroidSettings> {
    let mut s = current();
    for name in [KEY_PROVIDER, KEY_VOICE, KEY_ADMIN] {
        seal_secret(name, "")?;
    }
    s.provider_key.clear();
    s.voice_key.clear();
    s.admin_key.clear();
    if let Ok(mut g) = cache().lock() {
        *g = s.clone();
    }
    Ok(s)
}

/// Returns settings with keys strictly masked (safe for logs, self-check, and UI display).
pub fn redacted_json() -> String {
    let s = current();
    let (mode, migrated, note) = storage_info();
    let v: Value = json!({
        "provider_url": s.provider_url,
        "provider_model": s.provider_model,
        "auth_mode": s.auth_mode,
        "has_provider_key": !s.provider_key.is_empty(),
        "provider_key_mask": mask_key(&s.provider_key),
        "live_url": s.live_url,
        "live_model": s.live_model,
        "transcribe_url": s.transcribe_url,
        "transcribe_model": s.transcribe_model,
        "twice": s.twice,
        "has_voice_key": !s.voice_key.is_empty(),
        "voice_key_mask": mask_key(&s.voice_key),
        "has_admin_key": !s.admin_key.is_empty(),
        "admin_key_mask": mask_key(&s.admin_key),
        "voice_mode": s.voice_mode,
        "sample_rate": s.sample_rate,
        "proxy": s.proxy,
        "budget_total_usd": s.budget_total_usd,
        "budget_since": s.budget_since,
        "budget_refresh_s": s.budget_refresh_s,
        "show_on_ball": s.show_on_ball,
        "storage": mode,
        "migrated_from_a2": migrated,
        "migration_note": note,
        "plaintext_keys_on_disk": has_plaintext_keys_on_disk(),
    });
    v.to_string()
}

/// In A3, edit screen receives non-secret fields plus masked hints (never exposes plaintext keys back to UI).
pub fn editable_json() -> String {
    redacted_json()
}

/// Resolves the API key to use for voice requests without leaking a custom gateway key to official OpenAI.
pub fn effective_voice_key(s: &AndroidSettings, target_url: &str) -> Result<Key> {
    if !s.voice_key.trim().is_empty() {
        return Key::from("VOICE_API_KEY", &s.voice_key);
    }
    let same_origin = !s.provider_url.is_empty()
        && target_url
            .trim_end_matches('/')
            .eq_ignore_ascii_case(s.provider_url.trim_end_matches('/'));
    if same_origin && !s.provider_key.trim().is_empty() {
        return Key::from("PROVIDER_API_KEY", &s.provider_key);
    }
    bail!("未填写语音 API Key（默认语音走官方接口，请在设置页填写）")
}

pub fn redact_text(s: &str) -> String {
    let cur = current();
    let mut out = crate::quota::redact_secrets(s);
    for secret in [
        cur.provider_key.trim(),
        cur.voice_key.trim(),
        cur.admin_key.trim(),
    ] {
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
    fn detects_legacy_key_fields() {
        let clean = json!({"provider_url": "", "twice": true});
        assert!(!has_legacy_key_fields(&clean));
        let legacy = json!({"provider_url": "", "provider_key": "sk-old"});
        assert!(has_legacy_key_fields(&legacy));
    }
}
