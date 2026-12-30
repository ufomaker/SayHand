//! Android quota display bridge reusing `crate::quota` and `crate::ledger::summary`.
//!
//! Honors the exact same OpenAI / DeepSeek / ChatGPT billing rules as desktop:
//! - OpenAI API has NO official remaining/grant balance API (`real_balance_available = false`, `无法获取`).
//! - With an Organization Admin Key (`api.usage.read`), official delayed spend is fetched from `/v1/organization/costs`.
//! - DeepSeek official `GET /user/balance` fetches real-time balance (`is_estimate = false`).
//! - ChatGPT plan shows subscription status with official usage link (`https://chatgpt.com/settings/usage`).

use crate::android::{settings, voice};
use crate::chatgpt;
use crate::config::{Api, AuthMode, Config, Provider};
use crate::key::Key;
use crate::ledger;
use crate::quota::{self, FetchErr, RemoteOutcome, Snapshot};
use chrono::Utc;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

struct QuotaState {
    snapshot: Snapshot,
    remote: RemoteOutcome,
    updated: Option<(String, i64)>,
    refreshing: bool,
    generation: u64,
}

impl Default for QuotaState {
    fn default() -> Self {
        Self {
            snapshot: Snapshot::default(),
            remote: RemoteOutcome {
                deepseek_balance: None,
                openai_official_usd: None,
                permission_note: None,
                transient_error: None,
            },
            updated: None,
            refreshing: false,
            generation: 0,
        }
    }
}

static STATE: OnceLock<Mutex<QuotaState>> = OnceLock::new();

fn state() -> &'static Mutex<QuotaState> {
    STATE.get_or_init(|| Mutex::new(QuotaState::default()))
}

fn costs_path() -> PathBuf {
    let base = crate::android::self_check::files_dir();
    if base.is_empty() {
        std::env::temp_dir().join("sayhand-android-logs").join("costs.jsonl")
    } else {
        PathBuf::from(base).join("logs").join("costs.jsonl")
    }
}

fn is_deepseek_url(url: &str) -> bool {
    settings::same_url(url, settings::DEEPSEEK_URL)
}

fn build_android_config(s: &settings::AndroidSettings) -> (Config, Provider) {
    let mut cfg = Config::delivered();
    let slot = settings::active_provider_slot(s);
    let use_deepseek = slot == settings::KEY_OFFICIAL_DEEPSEEK;
    cfg.provider.api = if use_deepseek { Api::DeepSeek } else { Api::OpenAi };
    cfg.provider.auth = if s.auth_mode == "chatgpt" {
        AuthMode::Chatgpt
    } else {
        AuthMode::ApiKey
    };
    cfg.provider.twice = s.twice;
    cfg.budget.daily_usd = s.budget_daily_usd.max(0.0);
    cfg.budget.total_usd = s.budget_total_usd.max(0.0);
    cfg.budget.since = s.budget_since.clone();
    cfg.budget.refresh_s = s.budget_refresh_s;
    cfg.budget.show_on_ball = s.show_on_ball;

    let url = if s.provider_url.trim().is_empty() {
        if use_deepseek {
            settings::DEEPSEEK_URL.to_string()
        } else {
            crate::config::OPENAI_URL.to_string()
        }
    } else {
        s.provider_url.trim().to_string()
    };
    let provider = Provider {
        api: cfg.provider.api,
        auth: cfg.provider.auth,
        url,
        model: s.provider_model.clone(),
        twice: s.twice,
        ..Default::default()
    };
    (cfg, provider)
}

pub fn sync_local() -> Snapshot {
    let s = settings::current();
    let (cfg, _provider) = build_android_config(&s);
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let summary = ledger::summary(&costs_path(), Some(&cfg.budget.since), &today);
    let has_plan = chatgpt::signed_in();
    let slot = settings::active_provider_slot(&s);
    let has_openai_key = slot == settings::KEY_OFFICIAL_OPENAI && !s.official_openai_key.trim().is_empty();
    let has_deepseek_key = slot == settings::KEY_OFFICIAL_DEEPSEEK && !s.official_deepseek_key.trim().is_empty();
    let has_admin_key = !s.admin_key.trim().is_empty();

    let Ok(mut st) = state().lock() else {
        return Snapshot::default();
    };
    let snap = quota::build_snapshot(
        &cfg,
        &summary,
        has_openai_key,
        has_deepseek_key,
        has_plan,
        has_admin_key,
        &st.remote,
        st.updated.clone(),
        st.refreshing,
        None,
    );
    st.snapshot = snap.clone();
    snap
}

pub fn status() -> Snapshot {
    sync_local()
}

pub fn status_json() -> String {
    serde_json::to_string(&status()).unwrap_or_else(|_| "{}".into())
}

/// Kick off an asynchronous remote quota refresh on the shared Tokio runtime.
/// Never blocks the Android UI thread.
pub fn refresh_async() -> Snapshot {
    voice::ensure_tls_provider();
    let rt = match voice::runtime() {
        Ok(r) => r,
        Err(e) => {
            if let Ok(mut st) = state().lock() {
                st.remote.transient_error = Some(settings::redact_text(&format!("{e:#}")));
            }
            return sync_local();
        }
    };

    let generation = {
        let Ok(mut st) = state().lock() else {
            return Snapshot::default();
        };
        st.generation += 1;
        st.refreshing = true;
        st.remote.transient_error = None;
        st.generation
    };

    let s = settings::current();
    let (cfg, _provider) = build_android_config(&s);
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let costs = costs_path();
    let has_plan = chatgpt::signed_in();
    let slot = settings::active_provider_slot(&s);
    let has_deepseek = slot == settings::KEY_OFFICIAL_DEEPSEEK && !s.official_deepseek_key.trim().is_empty();
    let has_openai = slot == settings::KEY_OFFICIAL_OPENAI && !s.official_openai_key.trim().is_empty();
    let has_admin = !s.admin_key.trim().is_empty();

    let snap_now = sync_local();

    rt.spawn(async move {
        let mut remote = RemoteOutcome {
            deepseek_balance: None,
            openai_official_usd: None,
            permission_note: None,
            transient_error: None,
        };

        let should_hit_net = has_deepseek || (has_openai && has_admin);
        if should_hit_net {
            match quota::http_client() {
                Ok(client) => {
                    if has_deepseek {
                        if let Ok(key) = Key::from("DEEPSEEK_API_KEY", &s.official_deepseek_key) {
                            // Always send official DeepSeek key strictly to official DeepSeek API.
                            let ds_provider = Provider {
                                api: Api::DeepSeek,
                                url: settings::DEEPSEEK_URL.into(),
                                ..Default::default()
                            };
                            match quota::fetch_deepseek_balance(&client, &ds_provider, &key).await {
                                Ok(bal) => remote.deepseek_balance = Some(bal),
                                Err(FetchErr::Permission(m)) => {
                                    remote.permission_note = Some(quota::redact_secrets(&m));
                                }
                                Err(FetchErr::Transient(m)) => {
                                    remote.transient_error = Some(quota::redact_secrets(&m));
                                }
                            }
                        }
                    } else if has_openai && has_admin {
                        if let Ok(admin_key) = Key::from(quota::ADMIN_KEY_ENV, &s.admin_key) {
                            // Always send OpenAI Admin Key strictly to official OpenAI API (never a third-party gateway).
                            let costs_provider = Provider {
                                api: Api::OpenAi,
                                url: crate::config::OPENAI_URL.into(),
                                ..Default::default()
                            };
                            match quota::fetch_openai_costs(
                                &client,
                                &costs_provider,
                                &admin_key,
                                &cfg.budget.since,
                                Utc::now(),
                            )
                            .await
                            {
                                Ok(usd) => remote.openai_official_usd = Some(usd),
                                Err(FetchErr::Permission(m)) => {
                                    remote.permission_note = Some(quota::redact_secrets(&m));
                                }
                                Err(FetchErr::Transient(m)) => {
                                    remote.transient_error = Some(quota::redact_secrets(&m));
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    remote.transient_error = Some(quota::redact_secrets(&e));
                }
            }
        }

        let summary = ledger::summary(&costs, Some(&cfg.budget.since), &today);
        let stamp_now = chrono::Local::now();
        let updated_pair = (stamp_now.format("%H:%M:%S").to_string(), stamp_now.timestamp_millis());

        if let Ok(mut st) = state().lock()
            && st.generation == generation
        {
            st.refreshing = false;
            if remote.transient_error.is_some() {
                if remote.deepseek_balance.is_none() {
                    remote.deepseek_balance = st.remote.deepseek_balance.clone();
                }
                if remote.openai_official_usd.is_none() {
                    remote.openai_official_usd = st.remote.openai_official_usd;
                }
            }
            st.remote = remote;
            st.updated = Some(updated_pair);
            st.snapshot = quota::build_snapshot(
                &cfg,
                &summary,
                has_openai,
                has_deepseek,
                has_plan,
                has_admin,
                &st.remote,
                st.updated.clone(),
                false,
                None,
            );
        }
    });

    snap_now
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_url_containing_deepseek_does_not_match_official() {
        assert!(!is_deepseek_url("https://proxy.example/deepseek/v1"));
        assert!(!is_deepseek_url("https://api.deepseek.com.evil.example"));
        assert!(is_deepseek_url("https://api.deepseek.com"));
        assert!(is_deepseek_url("https://api.deepseek.com/"));

        let s = settings::AndroidSettings {
            provider_url: "https://proxy.example/deepseek/v1".into(),
            provider_model: "deepseek-flash".into(),
            ..Default::default()
        };
        let (cfg, _) = build_android_config(&s);
        assert_eq!(cfg.provider.api, Api::OpenAi);
        assert_ne!(settings::active_provider_slot(&s), settings::KEY_OFFICIAL_DEEPSEEK);
    }
}
