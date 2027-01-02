//! Account balance, budget usage tracking, periodic auto-refresh, and secret-safe quota snapshots.
//!
//! Honest OpenAI billing model:
//! - OpenAI provides NO public API endpoint for remaining prepaid account balance
//!   (`/v1/dashboard/billing/credit_grants` and `/subscription` are deprecated and browser-only).
//! - OpenAI's official spend endpoint `GET /v1/organization/costs` requires an Organization
//!   Admin API Key (`OPENAI_ADMIN_KEY`, `api.usage.read` scope) and returns daily (`1d`) buckets
//!   with server-side aggregation delay.
//! - Therefore, remaining quota for OpenAI API is ALWAYS explicitly labeled as a budget estimate
//!   (`is_estimate = true`) derived from user-configured `[budget] total_usd` minus official costs
//!   (when an Admin Key works) or local `costs.jsonl` spend.
//! - DeepSeek's `GET /user/balance` returns the true real-time account balance (`is_estimate = false`).

use crate::config::{Api, AuthMode, Config, DEEPSEEK, Ear, OPENAI, Provider};
use crate::key::{Key, Safe};
use crate::ledger;
use crate::ui::t;
use chrono::{Datelike, NaiveDate, TimeZone, Utc};
use regex::Regex;
use reqwest::{Client, StatusCode};
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};
use tokio::sync::Notify;

pub const ADMIN_KEY_ENV: &str = "OPENAI_ADMIN_KEY";
const BACKOFF_S: [u64; 5] = [15, 30, 60, 120, 300];
const MAX_COST_PAGES: usize = 12;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BallQuota {
    pub text: String,
    pub warn: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PlanWindow {
    pub used_percent: f64,
    pub remaining_percent: f64,
    pub window_mins: u64,
    pub resets_at: Option<i64>,
    pub resets_at_text: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct PlanQuota {
    pub plan_type: String,
    pub source: String,
    pub primary: Option<PlanWindow>,
    pub secondary: Option<PlanWindow>,
    pub limit_reached: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Snapshot {
    pub provider: String,
    pub mode: String,
    pub is_estimate: bool,
    pub delayed: bool,
    pub delay_note: String,
    pub real_balance_available: bool,
    pub real_balance_text: String,
    pub real_balance_reason: String,
    pub plan_quota_available: bool,
    pub plan_quota_status: String,
    pub plan_quota_reason: String,
    pub plan_quota: Option<PlanQuota>,
    pub currency: String,
    pub total: Option<f64>,
    pub used: Option<f64>,
    pub official_used: Option<f64>,
    pub local_used: f64,
    pub today_used: f64,
    pub remaining: Option<f64>,
    pub over_budget: bool,
    pub over_amount: f64,
    pub official_balance_text: Option<String>,
    pub deepseek_balance_text: Option<String>,
    pub deepseek_granted_text: Option<String>,
    pub deepseek_balance_low: bool,
    pub source_label: String,
    pub notice: String,
    pub has_admin_key: bool,
    pub since: String,
    pub refresh_s: u64,
    pub show_on_ball: bool,
    pub updated_at: Option<String>,
    pub updated_epoch_ms: Option<i64>,
    pub refreshing: bool,
    pub last_error: Option<String>,
    pub retry_in_s: Option<u64>,
    pub ball: Option<BallQuota>,
    pub usage: ledger::UsageBreakdown,
}

/// Strip API keys, bearer headers, and JWT tokens from any external/error text before logging or display.
pub fn redact_secrets(s: &str) -> String {
    static SK_RE: OnceLock<Regex> = OnceLock::new();
    static BEARER_RE: OnceLock<Regex> = OnceLock::new();
    static JWT_RE: OnceLock<Regex> = OnceLock::new();

    let s = SK_RE
        .get_or_init(|| Regex::new(r"sk-[A-Za-z0-9_\-*.]+").unwrap())
        .replace_all(s, "[key]");
    let s = BEARER_RE
        .get_or_init(|| Regex::new(r"(?i)bearer\s+\S+").unwrap())
        .replace_all(&s, "Bearer [key]");
    JWT_RE
        .get_or_init(|| Regex::new(r"eyJ[A-Za-z0-9_\-.]{16,}").unwrap())
        .replace_all(&s, "[token]")
        .into_owned()
}

#[derive(Clone, Debug, PartialEq)]
pub enum FetchErr {
    Permission(String),
    Transient(String),
}

impl FetchErr {
    #[cfg(test)]
    fn message(&self) -> &str {
        match self {
            Self::Permission(m) | Self::Transient(m) => m,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeepSeekBalance {
    pub currency: String,
    pub amount: f64,
    pub granted: Option<f64>,
    pub display: String,
}

#[derive(Clone, Debug, PartialEq)]
enum CodexQuotaErr {
    NotInstalled(String),
    NotSignedIn(String),
    NotChatgpt(String),
    AccountMismatch(String),
    Transient(String),
}

impl CodexQuotaErr {
    fn message(&self) -> &str {
        match self {
            Self::NotInstalled(m)
            | Self::NotSignedIn(m)
            | Self::NotChatgpt(m)
            | Self::AccountMismatch(m)
            | Self::Transient(m) => m,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct RemoteOutcome {
    deepseek_balance: Option<DeepSeekBalance>,
    openai_official_usd: Option<f64>,
    plan_quota: Option<PlanQuota>,
    codex_note: Option<String>,
    permission_note: Option<String>,
    transient_error: Option<String>,
}

fn find_codex_binary() -> Option<PathBuf> {
    if let Ok(custom) = std::env::var("SAYHAND_CODEX_BIN") {
        let p = PathBuf::from(custom.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    let name = if cfg!(windows) { "codex.exe" } else { "codex" };
    let mut candidates = Vec::new();
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let h = PathBuf::from(home);
        candidates.push(h.join(".local").join("bin").join(name));
        candidates.push(h.join(".npm-global").join("bin").join(name));
        candidates.push(h.join(".cargo").join("bin").join(name));
    }
    if !cfg!(windows) {
        candidates.push(PathBuf::from("/opt/homebrew/bin").join(name));
        candidates.push(PathBuf::from("/usr/local/bin").join(name));
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            candidates.push(dir.join(name));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn format_reset_ts(ts: i64, now_local: chrono::DateTime<chrono::Local>) -> Option<String> {
    let dt = chrono::DateTime::from_timestamp(ts, 0)?.with_timezone(&chrono::Local);
    if dt.date_naive() == now_local.date_naive() {
        Some(dt.format("%H:%M").to_string())
    } else {
        Some(dt.format("%m-%d %H:%M").to_string())
    }
}

fn parse_plan_window(v: &Value, now_local: chrono::DateTime<chrono::Local>) -> Option<PlanWindow> {
    if !v.is_object() {
        return None;
    }
    let raw_used = v.get("usedPercent").map(parse_amount_value)?;
    let used_percent = raw_used.clamp(0.0, 100.0);
    let remaining_percent = (100.0 - used_percent).clamp(0.0, 100.0);
    let window_mins = v["windowDurationMins"].as_u64().unwrap_or(0);
    let resets_at = v["resetsAt"].as_i64().filter(|ts| *ts > 0);
    let resets_at_text = resets_at.and_then(|ts| format_reset_ts(ts, now_local));
    Some(PlanWindow { used_percent, remaining_percent, window_mins, resets_at, resets_at_text })
}

fn parse_codex_rpc_result(
    account_resp: &Value,
    limits_resp: &Value,
    sayhand_mail: Option<&str>,
    now_local: chrono::DateTime<chrono::Local>,
) -> Result<PlanQuota, CodexQuotaErr> {
    let account = &account_resp["result"]["account"];
    let Some(acct_type) = account["type"].as_str().filter(|s| !s.is_empty()) else {
        return Err(CodexQuotaErr::NotSignedIn(
            t(
                "本机 Codex CLI 尚未登录 ChatGPT 账号，无法同步实时额度".into(),
                "Local Codex CLI is not signed in to a ChatGPT account".into(),
            ),
        ));
    };
    if !acct_type.eq_ignore_ascii_case("chatgpt") {
        return Err(CodexQuotaErr::NotChatgpt(
            t(
                "本机 Codex CLI 当前未使用 ChatGPT 订阅登录，无法同步订阅额度".into(),
                "Local Codex CLI is not using ChatGPT subscription auth".into(),
            ),
        ));
    }
    let codex_mail = account["email"].as_str().map(str::trim).filter(|s| !s.is_empty());
    if let (Some(sh), Some(cx)) = (sayhand_mail.map(str::trim).filter(|s| !s.is_empty()), codex_mail)
        && !sh.eq_ignore_ascii_case(cx)
    {
        return Err(CodexQuotaErr::AccountMismatch(t(
            format!("本机 Codex CLI 登录账号（{cx}）与 SayHand 当前账号（{sh}）不一致，已跳过同步以避免混淆"),
            format!("Local Codex CLI account ({cx}) does not match SayHand account ({sh}); skipped sync"),
        )));
    }

    let result = &limits_resp["result"];
    let limits = if result["rateLimits"].is_object() {
        &result["rateLimits"]
    } else if result["rateLimitsByLimitId"]["codex"].is_object() {
        &result["rateLimitsByLimitId"]["codex"]
    } else {
        return Err(CodexQuotaErr::Transient(
            t(
                "Codex CLI 返回的额度数据格式不完整".into(),
                "Codex CLI returned incomplete rate-limit data".into(),
            ),
        ));
    };

    let primary = parse_plan_window(&limits["primary"], now_local);
    let secondary = parse_plan_window(&limits["secondary"], now_local);
    if primary.is_none() && secondary.is_none() {
        return Err(CodexQuotaErr::Transient(
            t(
                "Codex CLI 未返回 5 小时或每周限额窗口数据".into(),
                "Codex CLI returned no 5h or weekly limit windows".into(),
            ),
        ));
    }
    let plan_type = limits["planType"]
        .as_str()
        .or_else(|| account["planType"].as_str())
        .unwrap_or("")
        .to_string();
    let ordinary_allowed = result["ordinaryUsageAllowed"].as_bool().unwrap_or(true);
    let reached_type = limits["rateLimitReachedType"].as_str().is_some_and(|s| !s.is_empty());
    let window_zero = primary.as_ref().is_some_and(|w| w.remaining_percent <= 0.0)
        || secondary.as_ref().is_some_and(|w| w.remaining_percent <= 0.0);
    let limit_reached = !ordinary_allowed || reached_type || window_zero;

    Ok(PlanQuota {
        plan_type,
        source: "codex_app_server".into(),
        primary,
        secondary,
        limit_reached,
    })
}

async fn fetch_codex_plan_quota(sayhand_mail: Option<&str>) -> Result<PlanQuota, CodexQuotaErr> {
    let Some(bin) = find_codex_binary() else {
        return Err(CodexQuotaErr::NotInstalled(
            t(
                "未检测到本机 Codex CLI，无法免跳转同步 5 小时/每周剩余额度".into(),
                "Local Codex CLI not found; cannot sync live 5h/weekly limits".into(),
            ),
        ));
    };
    let mail = sayhand_mail.map(str::to_string);
    tokio::task::spawn_blocking(move || fetch_codex_plan_quota_sync(&bin, mail.as_deref()))
        .await
        .map_err(|e| CodexQuotaErr::Transient(redact_secrets(&format!("Codex 额度同步任务异常：{e}"))))?
}

fn fetch_codex_plan_quota_sync(bin: &Path, sayhand_mail: Option<&str>) -> Result<PlanQuota, CodexQuotaErr> {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};

    let mut child = Command::new(bin)
        .arg("app-server")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| CodexQuotaErr::Transient(redact_secrets(&format!("启动 Codex CLI 失败：{e}"))))?;

    let mut stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let (tx, rx) = std::sync::mpsc::channel::<Value>();
    if let Some(out) = stdout {
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str::<Value>(&line)
                    && tx.send(v).is_err()
                {
                    break;
                }
            }
        });
    }

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let send = |stdin: &mut Option<std::process::ChildStdin>, v: Value| -> Result<(), CodexQuotaErr> {
        let s = stdin.as_mut().ok_or_else(|| CodexQuotaErr::Transient("Codex CLI stdin 不可用".into()))?;
        writeln!(s, "{v}")
            .and_then(|_| s.flush())
            .map_err(|e| CodexQuotaErr::Transient(redact_secrets(&format!("写入 Codex CLI 失败：{e}"))))
    };
    let wait_id = |target: i64| -> Result<Value, CodexQuotaErr> {
        loop {
            let rem = deadline.saturating_duration_since(std::time::Instant::now());
            if rem.is_zero() {
                return Err(CodexQuotaErr::Transient(
                    t("读取 Codex CLI 实时额度超时".into(), "Timed out reading live Codex CLI limits".into()),
                ));
            }
            match rx.recv_timeout(rem) {
                Ok(v) if v["id"].as_i64() == Some(target) => {
                    if v.get("error").is_some_and(|e| !e.is_null()) {
                        let msg = redact_secrets(&v["error"].to_string());
                        return Err(CodexQuotaErr::Transient(t(
                            format!("Codex CLI 返回错误：{msg}"),
                            format!("Codex CLI RPC error: {msg}"),
                        )));
                    }
                    return Ok(v);
                }
                Ok(_) => continue,
                Err(_) => {
                    return Err(CodexQuotaErr::Transient(
                        t("读取 Codex CLI 实时额度超时或连接中断".into(), "Codex CLI RPC closed or timed out".into()),
                    ));
                }
            }
        }
    };

    let res = (|| {
        send(
            &mut stdin,
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "clientInfo": {
                        "name": "sayhand",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }
            }),
        )?;
        let _ = wait_id(1)?;
        send(&mut stdin, serde_json::json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}))?;
        send(&mut stdin, serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "account/read", "params": {}}))?;
        let account_resp = wait_id(2)?;
        send(&mut stdin, serde_json::json!({"jsonrpc": "2.0", "id": 3, "method": "account/rateLimits/read", "params": {}}))?;
        let limits_resp = wait_id(3)?;
        parse_codex_rpc_result(&account_resp, &limits_resp, sayhand_mail, chrono::Local::now())
    })();

    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    res
}

fn http_client() -> Result<Client, String> {
    crate::proxy::client()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| redact_secrets(&format!("{e:#}")))
}

fn start_unix_for_since(since: &str, now_utc: chrono::DateTime<Utc>) -> i64 {
    let trimmed = since.trim();
    if let Ok(date) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
        && let Some(dt) = date.and_hms_opt(0, 0, 0)
    {
        return Utc.from_utc_datetime(&dt).timestamp();
    }
    let first = NaiveDate::from_ymd_opt(now_utc.year(), now_utc.month(), 1)
        .unwrap_or_else(|| now_utc.date_naive());
    Utc.from_utc_datetime(&first.and_hms_opt(0, 0, 0).unwrap()).timestamp()
}

fn parse_amount_value(v: &Value) -> f64 {
    if let Some(n) = v.as_f64() {
        return if n.is_finite() { n } else { 0.0 };
    }
    if let Some(s) = v.as_str() {
        return s.trim().parse::<f64>().ok().filter(|n| n.is_finite()).unwrap_or(0.0);
    }
    0.0
}

fn sum_costs_page(v: &Value) -> f64 {
    let mut sum = 0.0;
    let Some(buckets) = v["data"].as_array() else {
        return 0.0;
    };
    for bucket in buckets {
        let Some(results) = bucket["results"].as_array() else { continue };
        for r in results {
            sum += parse_amount_value(&r["amount"]["value"]);
        }
    }
    sum
}

pub async fn fetch_openai_costs(
    client: &Client,
    provider: &Provider,
    admin_key: &Key,
    since: &str,
    now_utc: chrono::DateTime<Utc>,
) -> Result<f64, FetchErr> {
    let start_time = start_unix_for_since(since, now_utc);
    let endpoint = provider.at("organization/costs");
    let mut total = 0.0;
    let mut page: Option<String> = None;

    for _ in 0..MAX_COST_PAGES {
        let mut params = vec![
            ("start_time", start_time.to_string()),
            ("bucket_width", "1d".to_string()),
            ("limit", "31".to_string()),
        ];
        if let Some(p) = &page {
            params.push(("page", p.clone()));
        }
        let req_url = reqwest::Url::parse_with_params(&endpoint, &params)
            .map_err(|_| FetchErr::Transient(t("OpenAI Costs URL 无效", "Invalid OpenAI Costs URL").to_string()))?;
        let resp = client
            .get(req_url)
            .header("authorization", admin_key.bearer())
            .send()
            .await
            .map_err(|e| FetchErr::Transient(admin_key.redact(&redact_secrets(&format!("OpenAI Costs 请求失败：{e}")))))?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            let detail = admin_key.redact(&redact_secrets(&body));
            let msg = if detail.contains("api.usage.read") || status == StatusCode::FORBIDDEN {
                t(
                    "OpenAI Admin Key 权限不足（需要 Organization Admin Key 且含 api.usage.read 权限），已回退本地预算估算",
                    "OpenAI Admin Key lacks api.usage.read permission; falling back to local budget estimate",
                )
                .to_string()
            } else {
                t(
                    "OpenAI Admin Key 无效或已失效，已回退本地预算估算",
                    "OpenAI Admin Key is invalid; falling back to local budget estimate",
                )
                .to_string()
            };
            return Err(FetchErr::Permission(msg));
        }
        if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() || !status.is_success() {
            return Err(FetchErr::Transient(t(
                format!("OpenAI Costs 接口暂不可用（HTTP {}）", status.as_u16()),
                format!("OpenAI Costs endpoint error (HTTP {})", status.as_u16()),
            )));
        }
        let v: Value = serde_json::from_str(&body).map_err(|_| {
            FetchErr::Transient(t("OpenAI Costs 响应格式无法解析", "Failed to parse OpenAI Costs response").to_string())
        })?;
        total += sum_costs_page(&v);
        if v["has_more"].as_bool() == Some(true)
            && let Some(next) = v["next_page"].as_str().filter(|s| !s.is_empty())
        {
            page = Some(next.to_string());
            continue;
        }
        break;
    }
    Ok(total)
}

pub fn parse_deepseek_balance(v: &Value) -> Option<DeepSeekBalance> {
    let infos = v["balance_infos"].as_array()?;
    let chosen = infos
        .iter()
        .find(|b| b["currency"] == "CNY")
        .or_else(|| infos.iter().find(|b| b["currency"] == "USD"))
        .or_else(|| infos.first())?;
    let currency = chosen["currency"].as_str().filter(|s| !s.is_empty()).unwrap_or("CNY").to_string();
    let amount = parse_amount_value(&chosen["total_balance"]);
    let granted = chosen.get("granted_balance").filter(|x| !x.is_null()).map(parse_amount_value);
    let sym = if currency == "CNY" { "¥" } else { "$" };
    let display = chosen["total_balance"]
        .as_str()
        .map(|s| format!("{sym}{}", s.trim()))
        .unwrap_or_else(|| format!("{sym}{amount:.2}"));
    Some(DeepSeekBalance { currency, amount, granted, display })
}

pub async fn fetch_deepseek_balance(client: &Client, provider: &Provider, key: &Key) -> Result<DeepSeekBalance, FetchErr> {
    let resp = client
        .get(provider.at("user/balance"))
        .header("authorization", key.bearer())
        .send()
        .await
        .map_err(|e| FetchErr::Transient(key.redact(&redact_secrets(&format!("DeepSeek 余额请求失败：{e}")))))?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return Err(FetchErr::Permission(
            t("DeepSeek API Key 无效或无权读取余额", "DeepSeek API key cannot read balance").to_string(),
        ));
    }
    if !status.is_success() {
        return Err(FetchErr::Transient(t(
            format!("DeepSeek 余额接口暂不可用（HTTP {}）", status.as_u16()),
            format!("DeepSeek balance endpoint error (HTTP {})", status.as_u16()),
        )));
    }
    let v: Value = serde_json::from_str(&body).map_err(|_| {
        FetchErr::Transient(t("DeepSeek 余额响应格式无法解析", "Failed to parse DeepSeek balance response").to_string())
    })?;
    parse_deepseek_balance(&v).ok_or_else(|| {
        FetchErr::Transient(t("DeepSeek 余额响应缺少 balance_infos", "DeepSeek balance response missing balance_infos").to_string())
    })
}

fn load_admin_key(env_file: &Path) -> Option<Key> {
    if let Some(s) = Safe::usual()
        && let Some(val) = s.get(ADMIN_KEY_ENV)
    {
        return if val.is_empty() { None } else { Key::from(ADMIN_KEY_ENV, &val).ok() };
    }
    if let Ok(val) = std::env::var(ADMIN_KEY_ENV)
        && !val.trim().is_empty()
    {
        return Key::from(ADMIN_KEY_ENV, &val).ok();
    }
    if env_file.exists()
        && let Ok(text) = crate::prompts::read_text(env_file)
    {
        for line in text.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
            if let Some((k, v)) = line.strip_prefix("export ").unwrap_or(line).split_once('=')
                && k.trim() == ADMIN_KEY_ENV
            {
                let v = v.trim();
                let v = ['"', '\''].iter().find_map(|q| v.strip_prefix(*q)?.strip_suffix(*q)).unwrap_or(v);
                return Key::from(ADMIN_KEY_ENV, v).ok();
            }
        }
    }
    None
}

fn fmt_money(amount: f64, currency: &str) -> String {
    let sym = if currency == "CNY" { "¥" } else { "$" };
    format!("{sym}{amount:.2}")
}

fn short_time(updated_at: Option<&str>) -> Option<&str> {
    let s = updated_at?.trim();
    if s.len() >= 5 && s.is_char_boundary(5) {
        Some(&s[..5])
    } else if !s.is_empty() {
        Some(s)
    } else {
        None
    }
}

fn with_time(text: String, updated_at: Option<&str>) -> String {
    match short_time(updated_at) {
        Some(hhmm) => format!("{text} · {hhmm}"),
        None => text,
    }
}

fn build_ball_quota(snap: &Snapshot, show_on_ball: bool, has_openai_key: bool) -> Option<BallQuota> {
    if !show_on_ball {
        return None;
    }
    let updated = snap.updated_at.as_deref();
    if snap.provider == "chatgpt_plan"
        && let Some(pq) = &snap.plan_quota
    {
        let mut parts = Vec::new();
        if let Some(p) = &pq.primary {
            parts.push(format!("5h {:.0}%", p.remaining_percent.round()));
        }
        if let Some(s) = &pq.secondary {
            parts.push(t(
                format!("周 {:.0}%", s.remaining_percent.round()),
                format!("Wk {:.0}%", s.remaining_percent.round()),
            ));
        }
        let warn = pq.limit_reached
            || pq.primary.as_ref().is_some_and(|w| w.remaining_percent <= 15.0)
            || pq.secondary.as_ref().is_some_and(|w| w.remaining_percent <= 10.0)
            || snap.deepseek_balance_low;
        let base = if let Some(ds_bal) = &snap.deepseek_balance_text {
            format!("{} · DS {ds_bal}", parts.join(" · "))
        } else {
            t(format!("订阅 {}", parts.join(" · ")), format!("Plan {}", parts.join(" · ")))
        };
        return Some(BallQuota { text: with_time(base, updated), warn });
    }
    if snap.provider == "chatgpt_plan"
        && let Some(ds_bal) = &snap.deepseek_balance_text
    {
        return Some(BallQuota {
            text: with_time(t(format!("DeepSeek 余额 {ds_bal}"), format!("DeepSeek {ds_bal}")), updated),
            warn: snap.deepseek_balance_low,
        });
    }
    let show_openai = snap.provider == "openai_api" || (snap.provider == "chatgpt_plan" && has_openai_key);
    if show_openai {
        let prefix = if snap.provider == "chatgpt_plan" { "OpenAI API " } else { "" };
        if let Some(total) = snap.total {
            let used = snap.used.unwrap_or(0.0);
            if snap.over_budget {
                return Some(BallQuota {
                    text: with_time(
                        t(
                            format!("{prefix}预算估算超支 ${:.2}", snap.over_amount),
                            format!("{prefix}budget over ${:.2}", snap.over_amount),
                        ),
                        updated,
                    ),
                    warn: true,
                });
            }
            let rem = (total - used).max(0.0);
            let warn = rem <= total * 0.10;
            return Some(BallQuota {
                text: with_time(
                    t(
                        format!("{prefix}预算估算余 ${rem:.2}"),
                        format!("{prefix}budget est. ${rem:.2}"),
                    ),
                    updated,
                ),
                warn,
            });
        }
        if let Some(off) = snap.official_used {
            return Some(BallQuota {
                text: with_time(
                    t(
                        format!("{prefix}余额无法获取 · 官用 ${off:.2}"),
                        format!("{prefix}no bal API · Costs ${off:.2}"),
                    ),
                    updated,
                ),
                warn: false,
            });
        }
        if snap.local_used > 0.0 {
            return Some(BallQuota {
                text: with_time(
                    t(
                        format!("{prefix}余额无法获取 · 本地用 ${:.2}", snap.local_used),
                        format!("{prefix}no bal API · Local ${:.2}", snap.local_used),
                    ),
                    updated,
                ),
                warn: false,
            });
        }
        return Some(BallQuota {
            text: with_time(
                t(format!("{prefix}真实余额无法获取"), format!("{prefix}real bal unavailable")),
                updated,
            ),
            warn: false,
        });
    }
    if snap.provider == "deepseek" {
        if snap.real_balance_available
            && let Some(bal) = &snap.official_balance_text
        {
            return Some(BallQuota {
                text: with_time(t(format!("真实余额 {bal}"), format!("Balance {bal}")), updated),
                warn: snap.deepseek_balance_low,
            });
        }
        if let Some(total) = snap.total {
            let used = snap.used.unwrap_or(0.0);
            if snap.over_budget {
                return Some(BallQuota {
                    text: with_time(
                        t(format!("预算估算超支 ${:.2}", snap.over_amount), format!("Budget over ${:.2}", snap.over_amount)),
                        updated,
                    ),
                    warn: true,
                });
            }
            let rem = (total - used).max(0.0);
            return Some(BallQuota {
                text: with_time(
                    t(format!("预算估算余 ${rem:.2}"), format!("Budget est. ${rem:.2}")),
                    updated,
                ),
                warn: rem <= total * 0.10,
            });
        }
        return Some(BallQuota {
            text: with_time(t("余额无法获取".into(), "Bal unavailable".into()), updated),
            warn: false,
        });
    }
    None
}

fn build_snapshot(
    cfg: &Config,
    summary: &ledger::Summary,
    has_openai_key: bool,
    has_deepseek_key: bool,
    has_plan: bool,
    has_admin_key: bool,
    remote: &RemoteOutcome,
    updated: Option<(String, i64)>,
    refreshing: bool,
    retry_in_s: Option<u64>,
) -> Snapshot {
    let provider_kind = match (cfg.provider.api, cfg.provider.auth) {
        (Api::DeepSeek, _) if has_deepseek_key => "deepseek",
        (Api::OpenAi, AuthMode::ApiKey) if has_openai_key => "openai_api",
        (Api::OpenAi, AuthMode::Chatgpt) if has_plan => "chatgpt_plan",
        _ if has_openai_key => "openai_api",
        _ if has_deepseek_key => "deepseek",
        _ if has_plan => "chatgpt_plan",
        _ => "none",
    };

    let total = (cfg.budget.total_usd > 0.0).then_some(cfg.budget.total_usd);
    let since = cfg.budget.since.trim().to_string();
    let refresh_s = cfg.budget.effective_refresh_s();
    let show_on_ball = cfg.budget.show_on_ball;

    let mut snap = Snapshot {
        provider: provider_kind.into(),
        currency: "USD".into(),
        total,
        since,
        refresh_s,
        show_on_ball,
        has_admin_key,
        updated_at: updated.as_ref().map(|u| u.0.clone()),
        updated_epoch_ms: updated.as_ref().map(|u| u.1),
        refreshing,
        last_error: remote.transient_error.clone(),
        retry_in_s,
        ..Snapshot::default()
    };

    if let Some(bal) = &remote.deepseek_balance {
        snap.deepseek_balance_text = Some(bal.display.clone());
        snap.deepseek_granted_text = bal.granted.filter(|g| *g > 0.0).map(|g| fmt_money(g, &bal.currency));
        snap.deepseek_balance_low = bal.amount <= 1.0;
    }

    match provider_kind {
        "deepseek" => {
            snap.local_used = summary.deepseek_usd;
            snap.today_used = summary.deepseek_today_usd;
            if let Some(bal) = &remote.deepseek_balance {
                snap.mode = "official_balance".into();
                snap.is_estimate = false;
                snap.delayed = false;
                snap.real_balance_available = true;
                snap.real_balance_text = bal.display.clone();
                let base_reason = t(
                    "DeepSeek 官方余额接口实时读取（含赠送与充值余额）".to_string(),
                    "Fetched live from DeepSeek official balance API (incl. granted & topped-up)".to_string(),
                );
                snap.real_balance_reason = match bal.granted.filter(|g| *g > 0.0) {
                    Some(g) => {
                        let gs = fmt_money(g, &bal.currency);
                        t(format!("{base_reason}，含赠送 {gs}"), format!("{base_reason}, incl. grant {gs}"))
                    }
                    None => base_reason,
                };
                snap.currency = bal.currency.clone();
                snap.remaining = Some(bal.amount);
                snap.official_balance_text = Some(bal.display.clone());
                snap.used = Some(summary.deepseek_usd);
                snap.source_label = t("真实账户余额", "Real account balance").into();
                snap.notice = t(
                    "已通过 DeepSeek 官方余额接口实时读取。".to_string(),
                    "Fetched directly from DeepSeek official balance API.".to_string(),
                );
            } else {
                snap.mode = "local_budget".into();
                snap.is_estimate = true;
                snap.delayed = false;
                snap.real_balance_available = false;
                snap.real_balance_text = t("无法获取", "Unavailable").into();
                snap.real_balance_reason = remote.permission_note.clone().unwrap_or_else(|| {
                    t(
                        "暂未获取到 DeepSeek 官方实时余额".to_string(),
                        "DeepSeek live balance currently unavailable".to_string(),
                    )
                });
                snap.used = Some(summary.deepseek_usd);
                if let Some(tot) = total {
                    let rem = tot - summary.deepseek_usd;
                    snap.over_budget = rem < 0.0;
                    snap.over_amount = (-rem).max(0.0);
                    snap.remaining = Some(rem.max(0.0));
                }
                snap.source_label = t("本地预算估算", "Local budget estimate").into();
                snap.notice = t(
                    "下方已用与剩余金额为根据本地账本计算的预算估算值，非账户真实余额。".to_string(),
                    "Used and remaining values below are budget estimates from local ledger, not real account balance.".to_string(),
                );
            }
        }
        "openai_api" => {
            snap.local_used = summary.openai_usd;
            snap.today_used = summary.openai_today_usd;
            snap.real_balance_available = false;
            snap.real_balance_text = t("无法获取", "Unavailable").into();
            if let Some(official_used) = remote.openai_official_usd {
                snap.mode = "official_costs_budget".into();
                snap.is_estimate = true;
                snap.delayed = true;
                snap.official_used = Some(official_used);
                snap.delay_note = t(
                    "OpenAI 官方 Costs 接口按天汇总，数据存在服务端延迟，非实时余额。",
                    "OpenAI official Costs API aggregates daily; server data may be delayed.",
                )
                .into();
                snap.real_balance_reason = t(
                    "OpenAI 官方未提供剩余额度/赠送额度接口；下方仅同步官方已用金额".to_string(),
                    "OpenAI has no official remaining/grant balance API; only official spend is synced below".to_string(),
                );
                snap.used = Some(official_used);
                if let Some(tot) = total {
                    let rem = tot - official_used;
                    snap.over_budget = rem < 0.0;
                    snap.over_amount = (-rem).max(0.0);
                    snap.remaining = Some(rem.max(0.0));
                }
                snap.source_label = t("官方用量 · 预算估算", "Official costs · estimate").into();
                snap.notice = t(
                    "已用取自官方 Costs 接口（按天汇总有延迟），剩余按总预算估算，非真实余额。".to_string(),
                    "Used spend is from official Costs API (daily delayed); remaining is a budget estimate, not real balance.".to_string(),
                );
            } else {
                snap.mode = "local_budget".into();
                snap.is_estimate = true;
                snap.delayed = false;
                snap.real_balance_reason = remote.permission_note.clone().unwrap_or_else(|| {
                    t(
                        "OpenAI 官方未提供剩余额度/赠送额度查询接口，普通 API Key 亦无账单权限".to_string(),
                        "OpenAI has no official remaining/grant balance API; standard API keys lack billing scope".to_string(),
                    )
                });
                snap.used = Some(summary.openai_usd);
                if let Some(tot) = total {
                    let rem = tot - summary.openai_usd;
                    snap.over_budget = rem < 0.0;
                    snap.over_amount = (-rem).max(0.0);
                    snap.remaining = Some(rem.max(0.0));
                }
                snap.source_label = t("本地预算估算", "Local budget estimate").into();
                snap.notice = t(
                    "旧 /dashboard/billing 接口已弃用且仅限网页端，本程序不调用非官方接口。配置具 api.usage.read 的 Admin Key 可同步官方已用（有延迟）；剩余始终为预算估算。".to_string(),
                    "Legacy /dashboard/billing endpoints are deprecated and web-only; unofficial APIs are never used. An Admin Key with api.usage.read syncs delayed official spend; remaining is always a budget estimate.".to_string(),
                );
            }
        }
        "chatgpt_plan" => {
            snap.mode = "subscription".into();
            snap.is_estimate = false;
            snap.delayed = false;
            snap.real_balance_available = false;
            snap.local_used = summary.openai_usd;
            snap.today_used = summary.openai_today_usd;
            snap.used = if has_openai_key { Some(summary.openai_usd) } else { None };
            if has_openai_key && let Some(tot) = total {
                let rem = tot - summary.openai_usd;
                snap.over_budget = rem < 0.0;
                snap.over_amount = (-rem).max(0.0);
                snap.remaining = Some(rem.max(0.0));
                snap.is_estimate = true;
            }
            if let Some(pq) = &remote.plan_quota {
                snap.plan_quota_available = true;
                snap.plan_quota = Some(pq.clone());
                let mut status_parts = Vec::new();
                if let Some(p) = &pq.primary {
                    status_parts.push(t(
                        format!("5h 剩 {:.0}%", p.remaining_percent.round()),
                        format!("5h {:.0}% left", p.remaining_percent.round()),
                    ));
                }
                if let Some(s) = &pq.secondary {
                    status_parts.push(t(
                        format!("每周剩 {:.0}%", s.remaining_percent.round()),
                        format!("Weekly {:.0}% left", s.remaining_percent.round()),
                    ));
                }
                let joined = status_parts.join(" · ");
                snap.plan_quota_status = if pq.limit_reached {
                    t(format!("{joined}（已达上限）"), format!("{joined} (limit reached)"))
                } else {
                    joined
                };
                snap.plan_quota_reason = t(
                    "通过本机官方 Codex CLI 实时同步（同一 ChatGPT 账号共享池，无需跳转网页；单应用上限仍以官网为准）。",
                    "Synced live via local official Codex CLI (shared pool for the same ChatGPT account; per-app limits remain on ChatGPT web).",
                )
                .into();
                snap.real_balance_text = snap.plan_quota_status.clone();
                snap.real_balance_reason = snap.plan_quota_reason.clone();
                snap.source_label = t("ChatGPT 订阅 · 实时同步", "ChatGPT plan · Live").into();
                snap.notice = t(
                    "上方 5 小时/每周剩余额度通过本机官方 Codex CLI 实时同步；下方美元数仅为 API 等价估算（非实际扣费）。",
                    "5h/weekly remaining limits above are synced live via local official Codex CLI; dollar figures below are API-equivalent estimates (not actual billing).",
                )
                .into();
            } else {
                snap.plan_quota_available = false;
                snap.plan_quota = None;
                snap.plan_quota_status = t(
                    "5 小时 / 每周剩余额度及重置时间：无法获取",
                    "5h / weekly remaining quota & reset time: Unavailable",
                )
                .into();
                let base_reason = t(
                    "OpenAI 官方「使用 ChatGPT 登录」(SIWC) 接口暂未提供 5 小时/每周剩余限额与重置时间；本程序不以 API 美元估算限额，也不调用非官方接口，请前往 ChatGPT 官网查看实时限额。",
                    "OpenAI's official Sign in with ChatGPT (SIWC) API does not expose 5-hour/weekly remaining limits or reset times. Limits are never estimated from API dollars and unofficial endpoints are never called; check your live allowance on ChatGPT.",
                );
                snap.plan_quota_reason = match &remote.codex_note {
                    Some(note) => format!("{note}。{base_reason}"),
                    None => base_reason.into(),
                };
                snap.real_balance_text = t("5 小时/每周限额无法获取（见官网）", "5h/weekly limits unavailable (web only)").into();
                snap.real_balance_reason = snap.plan_quota_reason.clone();
                snap.source_label = t("ChatGPT 订阅", "ChatGPT plan").into();
                snap.notice = t(
                    "当前使用 ChatGPT 订阅（不按 API 扣费）；5 小时/每周剩余限额及重置时间无法通过官方接口获取，美元数仅为 API 等价估算（非实际扣费），请前往 ChatGPT 官网查看实时限额。",
                    "Using ChatGPT plan (not billed as API). 5h/weekly remaining quota and reset times are unavailable via official API; any dollar figure is an API-equivalent estimate (not actual billing). Check ChatGPT web for live limits.",
                )
                .into();
            }
        }
        _ => {
            snap.mode = "unconfigured".into();
            snap.real_balance_available = false;
            snap.real_balance_text = t("未连接账号", "No account").into();
            snap.real_balance_reason = String::new();
            snap.source_label = t("未连接账号", "No account").into();
            snap.notice = t(
                "请先连接 DeepSeek 或 OpenAI API Key。".to_string(),
                "Connect a DeepSeek or OpenAI API key first.".to_string(),
            );
        }
    }

    snap.ball = build_ball_quota(&snap, show_on_ball, has_openai_key);
    snap
}

type Listener = Box<dyn Fn(&Snapshot) + Send + Sync>;

struct Inner {
    folder: PathBuf,
    snapshot: Snapshot,
    remote: RemoteOutcome,
    updated: Option<(String, i64)>,
    last_mtime: Option<SystemTime>,
    consecutive_errors: usize,
    perm_blocked: bool,
    retry_at: Option<tokio::time::Instant>,
    listeners: Vec<Listener>,
}

pub struct Tracker {
    inner: Mutex<Inner>,
    inflight: tokio::sync::Mutex<()>,
    wake: Notify,
}

impl Tracker {
    pub fn new(folder: PathBuf) -> Arc<Self> {
        let tracker = Arc::new(Self {
            inner: Mutex::new(Inner {
                folder,
                snapshot: Snapshot::default(),
                remote: RemoteOutcome {
                    deepseek_balance: None,
                    openai_official_usd: None,
                    plan_quota: None,
                    codex_note: None,
                    permission_note: None,
                    transient_error: None,
                },
                updated: None,
                last_mtime: None,
                consecutive_errors: 0,
                perm_blocked: false,
                retry_at: None,
                listeners: vec![],
            }),
            inflight: tokio::sync::Mutex::new(()),
            wake: Notify::new(),
        });
        tracker.sync_local();
        tracker
    }

    pub fn subscribe(&self, f: impl Fn(&Snapshot) + Send + Sync + 'static) {
        self.inner.lock().unwrap().listeners.push(Box::new(f));
    }

    pub fn snapshot(&self) -> Snapshot {
        self.inner.lock().unwrap().snapshot.clone()
    }

    fn load_context(folder: &Path) -> (Config, PathBuf, bool, bool, bool, Option<String>, Option<Key>) {
        let home = crate::prompts::Home(folder.to_path_buf());
        let cfg = Config::load(&home.settings(), None, None)
            .unwrap_or_else(|_| Config::delivered())
            .beside(folder);
        let costs = PathBuf::from(&cfg.log.dir).join("costs.jsonl");
        let has_openai = cfg.named(OPENAI).is_ok_and(|p| cfg.key(&p.key_env, &p.url).is_ok());
        let has_deepseek = cfg.named(DEEPSEEK).is_ok_and(|p| cfg.key(&p.key_env, &p.url).is_ok());
        let has_plan = crate::chatgpt::signed_in();
        let plan_mail = has_plan.then(crate::chatgpt::mail).flatten();
        let admin_key = load_admin_key(&cfg.env_file);
        (cfg, costs, has_openai, has_deepseek, has_plan, plan_mail, admin_key)
    }

    fn broadcast(&self, snap: &Snapshot) {
        let snap_clone = snap.clone();
        // Copy out listeners only? Listeners are Fn(&Snapshot) + Send + Sync behind Mutex:
        // keep lock scope minimal by invoking while holding guard only if fast (channels/atomics).
        let guard = self.inner.lock().unwrap();
        for f in &guard.listeners {
            f(&snap_clone);
        }
    }

    /// Recalculate local spend/budget immediately without hitting the network.
    pub fn sync_local(&self) {
        let folder = self.inner.lock().unwrap().folder.clone();
        let (cfg, costs, has_openai, has_deepseek, has_plan, _plan_mail, admin_key) = Self::load_context(&folder);
        let now_local = chrono::Local::now().naive_local();
        let today = now_local.format("%Y-%m-%d").to_string();
        let summary = ledger::summary(&costs, Some(&cfg.budget.since), &today);
        let usage = ledger::summarize_usage_at(&costs, now_local);
        let mtime = costs.metadata().ok().and_then(|m| m.modified().ok());
        let snap = {
            let mut st = self.inner.lock().unwrap();
            st.last_mtime = mtime;
            let retry_in_s = st.retry_at.map(|t| t.saturating_duration_since(tokio::time::Instant::now()).as_secs());
            let mut snap = build_snapshot(
                &cfg,
                &summary,
                has_openai,
                has_deepseek,
                has_plan,
                admin_key.is_some(),
                &st.remote,
                st.updated.clone(),
                st.snapshot.refreshing,
                retry_in_s,
            );
            snap.usage = usage;
            st.snapshot = snap.clone();
            snap
        };
        self.broadcast(&snap);
    }

    /// Force an immediate remote + local refresh, resetting transient retry backoff.
    pub async fn refresh_now(self: &Arc<Self>) -> Snapshot {
        {
            let mut st = self.inner.lock().unwrap();
            st.consecutive_errors = 0;
            st.perm_blocked = false;
            st.retry_at = None;
        }
        self.do_refresh(true).await
    }

    async fn do_refresh(self: &Arc<Self>, manual: bool) -> Snapshot {
        let _guard = self.inflight.lock().await;
        let folder = {
            let mut st = self.inner.lock().unwrap();
            st.snapshot.refreshing = true;
            let snap = st.snapshot.clone();
            drop(st);
            self.broadcast(&snap);
            self.inner.lock().unwrap().folder.clone()
        };

        let (cfg, costs, has_openai, has_deepseek, has_plan, plan_mail, admin_key) = Self::load_context(&folder);
        let now_local = chrono::Local::now().naive_local();
        let today = now_local.format("%Y-%m-%d").to_string();
        let summary = ledger::summary(&costs, Some(&cfg.budget.since), &today);
        let usage = ledger::summarize_usage_at(&costs, now_local);
        let mtime = costs.metadata().ok().and_then(|m| m.modified().ok());
        let now_utc = Utc::now();

        let mut remote = RemoteOutcome {
            deepseek_balance: None,
            openai_official_usd: None,
            plan_quota: None,
            codex_note: None,
            permission_note: None,
            transient_error: None,
        };
        let mut got_perm_error = false;
        let mut got_transient = false;
        let mut preserve_plan_quota = false;

        let active_is_deepseek = cfg.provider.api == Api::DeepSeek && has_deepseek;
        let deepseek_in_use = has_deepseek && (active_is_deepseek || cfg.ear == Some(Ear::DeepSeek) || manual);
        let active_is_openai = (cfg.provider.api == Api::OpenAi && cfg.provider.auth == AuthMode::ApiKey && has_openai)
            || (!active_is_deepseek && has_openai);
        let active_is_plan = (cfg.provider.api == Api::OpenAi && cfg.provider.auth == AuthMode::Chatgpt && has_plan)
            || (!active_is_deepseek && !active_is_openai && has_plan);

        if active_is_plan {
            match fetch_codex_plan_quota(plan_mail.as_deref()).await {
                Ok(pq) => {
                    remote.plan_quota = Some(pq);
                }
                Err(CodexQuotaErr::Transient(m)) => {
                    got_transient = true;
                    preserve_plan_quota = true;
                    remote.transient_error = Some(redact_secrets(&m));
                }
                Err(other) => {
                    // Non-transient states (not installed / signed out / mismatched account)
                    // must clear any stale cached plan quota rather than showing wrong data.
                    remote.codex_note = Some(redact_secrets(other.message()));
                }
            }
        }

        if let Ok(client) = http_client() {
            if deepseek_in_use
                && let Ok(p) = cfg.named(DEEPSEEK)
                && let Ok(key) = cfg.key(&p.key_env, &p.url)
            {
                match fetch_deepseek_balance(&client, &p, &key).await {
                    Ok(bal) => remote.deepseek_balance = Some(bal),
                    Err(FetchErr::Permission(m)) => {
                        got_perm_error = true;
                        remote.permission_note = Some(redact_secrets(&m));
                    }
                    Err(FetchErr::Transient(m)) => {
                        got_transient = true;
                        remote.transient_error = Some(redact_secrets(&m));
                    }
                }
            }
            if active_is_openai
                && let Some(ak) = &admin_key
                && let Ok(p) = cfg.named(OPENAI)
            {
                match fetch_openai_costs(&client, &p, ak, &cfg.budget.since, now_utc).await {
                    Ok(usd) => remote.openai_official_usd = Some(usd),
                    Err(FetchErr::Permission(m)) => {
                        got_perm_error = true;
                        remote.permission_note = Some(redact_secrets(&m));
                    }
                    Err(FetchErr::Transient(m)) => {
                        got_transient = true;
                        remote.transient_error = Some(redact_secrets(&m));
                    }
                }
            }
        } else if deepseek_in_use || (active_is_openai && admin_key.is_some()) {
            got_transient = true;
            remote.transient_error = Some(t("无法创建 HTTP 客户端", "Failed to build HTTP client").into());
        }

        let stamp_now = chrono::Local::now();
        let updated_pair = (stamp_now.format("%H:%M:%S").to_string(), stamp_now.timestamp_millis());
        let snap = {
            let mut st = self.inner.lock().unwrap();
            st.last_mtime = mtime;
            if got_transient {
                let idx = st.consecutive_errors.min(BACKOFF_S.len() - 1);
                let delay = BACKOFF_S[idx];
                st.consecutive_errors += 1;
                if st.consecutive_errors <= BACKOFF_S.len() {
                    st.retry_at = Some(tokio::time::Instant::now() + Duration::from_secs(delay));
                } else {
                    st.retry_at = None;
                }
                // Preserve previous good remote value on transient hiccup.
                if remote.deepseek_balance.is_none() {
                    remote.deepseek_balance = st.remote.deepseek_balance.clone();
                }
                if remote.openai_official_usd.is_none() {
                    remote.openai_official_usd = st.remote.openai_official_usd;
                }
                if preserve_plan_quota && remote.plan_quota.is_none() {
                    remote.plan_quota = st.remote.plan_quota.clone();
                }
            } else {
                st.consecutive_errors = 0;
                st.retry_at = None;
            }
            st.perm_blocked = got_perm_error;
            st.remote = remote.clone();
            if !got_transient || manual || st.updated.is_none() {
                st.updated = Some(updated_pair);
            }
            let retry_in_s = st.retry_at.map(|t| t.saturating_duration_since(tokio::time::Instant::now()).as_secs());
            let mut snap = build_snapshot(
                &cfg,
                &summary,
                has_openai,
                has_deepseek,
                has_plan,
                admin_key.is_some(),
                &st.remote,
                st.updated.clone(),
                false,
                retry_in_s,
            );
            snap.usage = usage;
            st.snapshot = snap.clone();
            snap
        };
        self.broadcast(&snap);
        self.wake.notify_one();
        snap
    }

    /// Wake the background loop after config or key changes so new intervals/keys apply promptly.
    pub fn poke(&self) {
        self.sync_local();
        self.wake.notify_one();
    }

    /// Spawn periodic auto-refresh + 2-second local `costs.jsonl` mtime watcher.
    pub fn start_background(self: &Arc<Self>, handle: &tokio::runtime::Handle) {
        let me = self.clone();
        handle.spawn(async move {
            let _ = me.do_refresh(false).await;
            let mut last_remote = tokio::time::Instant::now();
            loop {
                let (folder, retry_at, perm_blocked) = {
                    let st = me.inner.lock().unwrap();
                    (st.folder.clone(), st.retry_at, st.perm_blocked)
                };
                let (cfg, costs, ..) = Self::load_context(&folder);
                let interval_s = cfg.budget.effective_refresh_s();
                let wait = if let Some(rt) = retry_at {
                    rt.saturating_duration_since(tokio::time::Instant::now()).min(Duration::from_secs(2))
                } else {
                    Duration::from_secs(2)
                };
                tokio::select! {
                    _ = tokio::time::sleep(wait) => {}
                    _ = me.wake.notified() => {}
                }

                // Check local costs.jsonl mtime for instant post-call updates.
                let now_mtime = costs.metadata().ok().and_then(|m| m.modified().ok());
                let mtime_changed = me.inner.lock().unwrap().last_mtime != now_mtime;
                if mtime_changed {
                    me.sync_local();
                }

                let now = tokio::time::Instant::now();
                let due_after_call = mtime_changed && now.duration_since(last_remote) >= Duration::from_secs(15);
                let due_retry = !perm_blocked && me.inner.lock().unwrap().retry_at.is_some_and(|t| now >= t);
                let due_periodic = interval_s > 0 && now.duration_since(last_remote) >= Duration::from_secs(interval_s);
                if due_after_call || due_retry || due_periodic {
                    last_remote = now;
                    let _ = me.do_refresh(false).await;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn mock_server(handler: impl Fn(&str, &str) -> (u16, String) + Send + Sync + 'static) -> String {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1", l.local_addr().unwrap());
        let h = Arc::new(handler);
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let h = h.clone();
                tokio::spawn(async move {
                    let mut buf = vec![];
                    let end = loop {
                        if s.read_buf(&mut buf).await.unwrap_or(0) == 0 {
                            return;
                        }
                        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break p;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..end]).to_string();
                    let first = head.lines().next().unwrap_or("");
                    let (st, body) = h(first, &head);
                    let resp = format!("HTTP/1.1 {st} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });
        url
    }

    #[test]
    fn openai_local_budget_is_always_honest_estimate() {
        let mut cfg = Config::delivered();
        cfg.budget.total_usd = 20.0;
        let summary = ledger::Summary { openai_usd: 1.58, openai_today_usd: 0.42, ..Default::default() };
        let remote = RemoteOutcome {
            deepseek_balance: None,
            openai_official_usd: None,
            plan_quota: None,
            codex_note: None,
            permission_note: None,
            transient_error: None,
        };
        let snap = build_snapshot(&cfg, &summary, true, false, false, false, &remote, Some(("19:00:12".into(), 1)), false, None);
        assert_eq!(snap.mode, "local_budget");
        assert!(snap.is_estimate);
        assert!(!snap.delayed);
        assert!(!snap.real_balance_available);
        assert_eq!(snap.real_balance_text, "无法获取");
        assert!(snap.real_balance_reason.contains("赠送额度"));
        assert_eq!(snap.official_used, None);
        assert!((snap.local_used - 1.58).abs() < 1e-6);
        assert!((snap.remaining.unwrap() - 18.42).abs() < 1e-6);
        assert!(!snap.over_budget);
        assert_eq!(snap.ball.as_ref().unwrap().text, "预算估算余 $18.42 · 19:00");
        assert!(!snap.ball.as_ref().unwrap().warn);

        // Low remaining (< 10%) warns
        let low = ledger::Summary { openai_usd: 19.2, ..Default::default() };
        let low_snap = build_snapshot(&cfg, &low, true, false, false, false, &remote, None, false, None);
        assert!(low_snap.ball.as_ref().unwrap().warn);

        // Over budget warns and clamps remaining to 0
        let over = ledger::Summary { openai_usd: 22.5, ..Default::default() };
        let over_snap = build_snapshot(&cfg, &over, true, false, false, false, &remote, Some(("19:00:12".into(), 1)), false, None);
        assert!(over_snap.over_budget);
        assert_eq!(over_snap.remaining, Some(0.0));
        assert!((over_snap.over_amount - 2.5).abs() < 1e-6);
        assert_eq!(over_snap.ball.as_ref().unwrap().text, "预算估算超支 $2.50 · 19:00");
        assert!(over_snap.ball.as_ref().unwrap().warn);

        // Unset budget shows explicit unavailability + local used
        cfg.budget.total_usd = 0.0;
        let unset = build_snapshot(&cfg, &summary, true, false, false, false, &remote, Some(("19:00:12".into(), 1)), false, None);
        assert_eq!(unset.ball.as_ref().unwrap().text, "余额无法获取 · 本地用 $1.58 · 19:00");

        // Unset budget with zero local spend
        let empty = build_snapshot(&cfg, &ledger::Summary::default(), true, false, false, false, &remote, Some(("19:00:12".into(), 1)), false, None);
        assert_eq!(empty.ball.as_ref().unwrap().text, "真实余额无法获取 · 19:00");

        // show_on_ball = false hides ball quota
        cfg.budget.show_on_ball = false;
        let hidden = build_snapshot(&cfg, &summary, true, false, false, false, &remote, None, false, None);
        assert_eq!(hidden.ball, None);
    }

    #[tokio::test]
    async fn openai_costs_paginates_and_marks_delayed() {
        let url = mock_server(|first, head| {
            assert!(head.to_lowercase().contains("authorization: bearer sk-admin-test"));
            if first.contains("page=p2") {
                (200, r#"{"data":[{"results":[{"amount":{"value":"2.50"}}]}],"has_more":false}"#.into())
            } else {
                (200, r#"{"data":[{"results":[{"amount":{"value":1.25}},{"amount":{"value":0.75}}]}],"has_more":true,"next_page":"p2"}"#.into())
            }
        })
        .await;
        let p = Provider { api: Api::OpenAi, url, ..Default::default() };
        let key = Key::from(ADMIN_KEY_ENV, "sk-admin-test").unwrap();
        let usd = fetch_openai_costs(&http_client().unwrap(), &p, &key, "2026-12-01", Utc::now()).await.unwrap();
        assert!((usd - 4.50).abs() < 1e-9);

        let mut cfg = Config::delivered();
        cfg.budget.total_usd = 10.0;
        let remote = RemoteOutcome { deepseek_balance: None, openai_official_usd: Some(usd), plan_quota: None, codex_note: None, permission_note: None, transient_error: None };
        let snap = build_snapshot(&cfg, &ledger::Summary::default(), true, false, false, true, &remote, Some(("19:00:12".into(), 1)), false, None);
        assert_eq!(snap.mode, "official_costs_budget");
        assert!(snap.is_estimate);
        assert!(snap.delayed);
        assert!(!snap.real_balance_available);
        assert_eq!(snap.real_balance_text, "无法获取");
        assert!(snap.real_balance_reason.contains("赠送额度"));
        assert_eq!(snap.official_used, Some(4.50));
        assert!(!snap.delay_note.is_empty());
        assert!((snap.remaining.unwrap() - 5.50).abs() < 1e-6);

        // Without total budget, floating ball reports unavailable balance + official spend
        cfg.budget.total_usd = 0.0;
        let no_budget = build_snapshot(&cfg, &ledger::Summary::default(), true, false, false, true, &remote, Some(("19:00:12".into(), 1)), false, None);
        assert_eq!(no_budget.ball.as_ref().unwrap().text, "余额无法获取 · 官用 $4.50 · 19:00");
    }

    #[tokio::test]
    async fn openai_costs_403_falls_back_without_leaking_key() {
        let secret = "sk-admin-SUPERSECRET123456";
        let secret_copy = secret.to_string();
        let url = mock_server(move |_, _| {
            (403, format!(r#"{{"error":{{"message":"Missing scopes: api.usage.read for {secret_copy}"}}}}"#))
        })
        .await;
        let p = Provider { api: Api::OpenAi, url, ..Default::default() };
        let key = Key::from(ADMIN_KEY_ENV, secret).unwrap();
        let err = fetch_openai_costs(&http_client().unwrap(), &p, &key, "", Utc::now()).await.unwrap_err();
        assert!(matches!(err, FetchErr::Permission(_)));
        assert!(!err.message().contains("SUPERSECRET"));
        assert!(err.message().contains("api.usage.read"));
    }

    #[tokio::test]
    async fn deepseek_balance_reports_real_account_balance() {
        let url = mock_server(|_, _| {
            (200, r#"{"is_available":true,"balance_infos":[{"currency":"CNY","total_balance":"48.90","granted_balance":"10.00","topped_up_balance":"38.90"}]}"#.into())
        })
        .await;
        let p = Provider { api: Api::DeepSeek, url, ..Default::default() };
        let key = Key::from("DEEPSEEK_API_KEY", "sk-ds-test").unwrap();
        let bal = fetch_deepseek_balance(&http_client().unwrap(), &p, &key).await.unwrap();
        assert_eq!(bal.display, "¥48.90");
        assert_eq!(bal.currency, "CNY");
        assert_eq!(bal.granted, Some(10.0));

        let mut cfg = Config::delivered();
        cfg.provider.api = Api::DeepSeek;
        let remote = RemoteOutcome { deepseek_balance: Some(bal), openai_official_usd: None, plan_quota: None, codex_note: None, permission_note: None, transient_error: None };
        let snap = build_snapshot(&cfg, &ledger::Summary::default(), false, true, false, false, &remote, Some(("19:00:12".into(), 1)), false, None);
        assert_eq!(snap.mode, "official_balance");
        assert!(!snap.is_estimate);
        assert!(!snap.delayed);
        assert!(snap.real_balance_available);
        assert_eq!(snap.real_balance_text, "¥48.90");
        assert!(snap.real_balance_reason.contains("含赠送 ¥10.00"));
        assert_eq!(snap.deepseek_balance_text.as_deref(), Some("¥48.90"));
        assert_eq!(snap.deepseek_granted_text.as_deref(), Some("¥10.00"));
        assert!(!snap.deepseek_balance_low);
        assert_eq!(snap.ball.as_ref().unwrap().text, "真实余额 ¥48.90 · 19:00");
        assert_eq!(snap.official_used, None);
    }

    #[test]
    fn hybrid_chatgpt_plan_with_deepseek_ear_shows_real_deepseek_balance() {
        let mut cfg = Config::delivered();
        cfg.provider.api = Api::OpenAi;
        cfg.provider.auth = AuthMode::Chatgpt;
        cfg.ear = Some(Ear::DeepSeek);
        let bal = DeepSeekBalance { currency: "CNY".into(), amount: 0.85, granted: Some(0.50), display: "¥0.85".into() };
        let remote = RemoteOutcome { deepseek_balance: Some(bal), openai_official_usd: None, plan_quota: None, codex_note: None, permission_note: None, transient_error: None };
        let snap = build_snapshot(&cfg, &ledger::Summary::default(), true, true, true, false, &remote, Some(("18:30:05".into(), 1)), false, None);
        assert_eq!(snap.provider, "chatgpt_plan");
        assert_eq!(snap.deepseek_balance_text.as_deref(), Some("¥0.85"));
        assert_eq!(snap.deepseek_granted_text.as_deref(), Some("¥0.50"));
        assert!(snap.deepseek_balance_low);
        let ball = snap.ball.as_ref().unwrap();
        assert_eq!(ball.text, "DeepSeek 余额 ¥0.85 · 18:30");
        assert!(ball.warn);
    }

    #[test]
    fn chatgpt_plan_explicitly_marks_5h_and_weekly_limits_unavailable() {
        let mut cfg = Config::delivered();
        cfg.provider.api = Api::OpenAi;
        cfg.provider.auth = AuthMode::Chatgpt;
        let remote = RemoteOutcome {
            deepseek_balance: None,
            openai_official_usd: None,
            plan_quota: None,
            codex_note: None,
            permission_note: None,
            transient_error: None,
        };
        let snap = build_snapshot(&cfg, &ledger::Summary::default(), false, false, true, false, &remote, Some(("18:30:05".into(), 1)), false, None);
        assert_eq!(snap.provider, "chatgpt_plan");
        assert_eq!(snap.mode, "subscription");
        assert!(!snap.plan_quota_available);
        assert!(!snap.real_balance_available);
        assert!(snap.plan_quota_status.contains("5 小时"));
        assert!(snap.plan_quota_status.contains("每周"));
        assert!(snap.plan_quota_status.contains("无法获取"));
        assert!(snap.plan_quota_reason.contains("SIWC"));
        assert!(snap.plan_quota_reason.contains("非官方"));
        assert!(snap.notice.contains("API 等价估算（非实际扣费）"));
        assert_eq!(snap.used, None);
        assert_eq!(snap.remaining, None);
        assert_eq!(snap.ball, None);
    }

    #[test]
    fn chatgpt_plan_with_openai_key_prefixes_ball_as_openai_api() {
        let mut cfg = Config::delivered();
        cfg.provider.api = Api::OpenAi;
        cfg.provider.auth = AuthMode::Chatgpt;
        cfg.budget.total_usd = 10.0;
        let summary = ledger::Summary { openai_usd: 2.5, openai_today_usd: 0.5, ..Default::default() };
        let remote = RemoteOutcome {
            deepseek_balance: None,
            openai_official_usd: None,
            plan_quota: None,
            codex_note: None,
            permission_note: None,
            transient_error: None,
        };
        let snap = build_snapshot(&cfg, &summary, true, false, true, false, &remote, Some(("18:30:05".into(), 1)), false, None);
        assert_eq!(snap.ball.as_ref().unwrap().text, "OpenAI API 预算估算余 $7.50 · 18:30");

        cfg.budget.total_usd = 0.0;
        let no_budget = build_snapshot(&cfg, &ledger::Summary::default(), true, false, true, false, &remote, Some(("18:30:05".into(), 1)), false, None);
        assert_eq!(no_budget.ball.as_ref().unwrap().text, "OpenAI API 真实余额无法获取 · 18:30");
    }

    #[test]
    fn parse_codex_rpc_result_parses_matching_account_5h_and_weekly_windows() {
        let now_local = chrono::Local::now();
        let reset_5h = now_local.timestamp() + 3600;
        let reset_wk = now_local.timestamp() + 86400 * 3;
        let acct = serde_json::json!({
            "result": { "account": { "type": "chatgpt", "email": "User@Example.com", "planType": "team" } }
        });
        let limits = serde_json::json!({
            "result": {
                "ordinaryUsageAllowed": true,
                "rateLimits": {
                    "planType": "team",
                    "primary": { "usedPercent": 9, "windowDurationMins": 300, "resetsAt": reset_5h },
                    "secondary": { "usedPercent": 3, "windowDurationMins": 10080, "resetsAt": reset_wk },
                    "rateLimitReachedType": null
                }
            }
        });
        let pq = parse_codex_rpc_result(&acct, &limits, Some("user@example.com"), now_local).unwrap();
        assert_eq!(pq.plan_type, "team");
        assert_eq!(pq.source, "codex_app_server");
        assert!(!pq.limit_reached);
        let p = pq.primary.unwrap();
        assert!((p.used_percent - 9.0).abs() < 1e-9);
        assert!((p.remaining_percent - 91.0).abs() < 1e-9);
        assert_eq!(p.window_mins, 300);
        assert!(p.resets_at_text.is_some());
        let s = pq.secondary.unwrap();
        assert!((s.remaining_percent - 97.0).abs() < 1e-9);
        assert_eq!(s.window_mins, 10080);
        assert!(s.resets_at_text.is_some());
    }

    #[test]
    fn parse_codex_rpc_result_rejects_mismatched_email_and_non_chatgpt() {
        let now_local = chrono::Local::now();
        let limits = serde_json::json!({
            "result": {
                "rateLimits": {
                    "primary": { "usedPercent": 20, "windowDurationMins": 300 }
                }
            }
        });
        let mismatch = serde_json::json!({
            "result": { "account": { "type": "chatgpt", "email": "other@example.com" } }
        });
        let err = parse_codex_rpc_result(&mismatch, &limits, Some("mine@example.com"), now_local).unwrap_err();
        assert!(matches!(err, CodexQuotaErr::AccountMismatch(_)));
        assert!(err.message().contains("other@example.com"));

        let apikey = serde_json::json!({
            "result": { "account": { "type": "apiKey" } }
        });
        let err2 = parse_codex_rpc_result(&apikey, &limits, Some("mine@example.com"), now_local).unwrap_err();
        assert!(matches!(err2, CodexQuotaErr::NotChatgpt(_)));
    }

    #[test]
    fn parse_codex_rpc_result_handles_weekly_only_pro_plan() {
        let now_local = chrono::Local::now();
        let acct = serde_json::json!({
            "result": { "account": { "type": "chatgpt", "email": "pro@example.com", "planType": "pro" } }
        });
        let limits = serde_json::json!({
            "result": {
                "ordinaryUsageAllowed": true,
                "rateLimitsByLimitId": {
                    "codex": {
                        "planType": "pro",
                        "primary": null,
                        "secondary": { "usedPercent": 100, "windowDurationMins": 10080, "resetsAt": now_local.timestamp() + 7200 }
                    }
                }
            }
        });
        let pq = parse_codex_rpc_result(&acct, &limits, Some("pro@example.com"), now_local).unwrap();
        assert_eq!(pq.plan_type, "pro");
        assert!(pq.primary.is_none());
        assert_eq!(pq.secondary.as_ref().unwrap().remaining_percent, 0.0);
        assert!(pq.limit_reached);
    }

    #[test]
    fn chatgpt_plan_with_live_codex_quota_populates_snapshot_and_ball() {
        let mut cfg = Config::delivered();
        cfg.provider.api = Api::OpenAi;
        cfg.provider.auth = AuthMode::Chatgpt;
        let pq = PlanQuota {
            plan_type: "team".into(),
            source: "codex_app_server".into(),
            primary: Some(PlanWindow { used_percent: 9.0, remaining_percent: 91.0, window_mins: 300, resets_at: None, resets_at_text: Some("16:00".into()) }),
            secondary: Some(PlanWindow { used_percent: 3.0, remaining_percent: 97.0, window_mins: 10080, resets_at: None, resets_at_text: Some("01-09 05:00".into()) }),
            limit_reached: false,
        };
        let remote = RemoteOutcome {
            deepseek_balance: None,
            openai_official_usd: None,
            plan_quota: Some(pq.clone()),
            codex_note: None,
            permission_note: None,
            transient_error: None,
        };
        let snap = build_snapshot(&cfg, &ledger::Summary::default(), false, false, true, false, &remote, Some(("11:30:00".into(), 1)), false, None);
        assert!(snap.plan_quota_available);
        assert_eq!(snap.plan_quota.as_ref().unwrap().plan_type, "team");
        assert_eq!(snap.plan_quota_status, "5h 剩 91% · 每周剩 97%");
        assert_eq!(snap.ball.as_ref().unwrap().text, "订阅 5h 91% · 周 97% · 11:30");
        assert!(!snap.ball.as_ref().unwrap().warn);

        // Hybrid mode with DeepSeek ear shows live plan % + DS balance
        let ds = DeepSeekBalance { currency: "CNY".into(), amount: 48.9, granted: None, display: "¥48.90".into() };
        let hybrid_remote = RemoteOutcome { deepseek_balance: Some(ds), ..remote };
        let hybrid = build_snapshot(&cfg, &ledger::Summary::default(), false, true, true, false, &hybrid_remote, Some(("11:30:00".into(), 1)), false, None);
        assert_eq!(hybrid.ball.as_ref().unwrap().text, "5h 91% · 周 97% · DS ¥48.90 · 11:30");
        assert!(!hybrid.ball.as_ref().unwrap().warn);

        // Low 5h remaining triggers warning flag on ball
        let low_pq = PlanQuota {
            primary: Some(PlanWindow { used_percent: 90.0, remaining_percent: 10.0, window_mins: 300, resets_at: None, resets_at_text: None }),
            ..pq
        };
        let low_remote = RemoteOutcome { deepseek_balance: None, openai_official_usd: None, plan_quota: Some(low_pq), codex_note: None, permission_note: None, transient_error: None };
        let low_snap = build_snapshot(&cfg, &ledger::Summary::default(), false, false, true, false, &low_remote, Some(("11:30:00".into(), 1)), false, None);
        assert!(low_snap.ball.as_ref().unwrap().warn);
    }

    #[test]
    fn redact_secrets_strips_keys_bearers_and_jwts() {
        let raw = "err sk-proj-AbC_123456 and sk-admin-ZzZ98765 and Bearer mytoken123 and eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjMifQ.sig";
        let clean = redact_secrets(raw);
        for leak in ["sk-proj-", "sk-admin-", "mytoken123", "eyJhbGci"] {
            assert!(!clean.contains(leak), "leaked {leak}: {clean}");
        }
        assert_eq!(BACKOFF_S, [15, 30, 60, 120, 300]);
    }
}
