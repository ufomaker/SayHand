//! Android ChatGPT subscription OAuth bridge reusing `crate::chatgpt` directly.
//!
//! Flow:
//! 1. `start_login(fresh)` spawns `crate::chatgpt::login_with_callback` on the shared Tokio runtime.
//! 2. Core binds `127.0.0.1:0` for `/auth/callback`, builds the PKCE S256 authorize URL, and returns it.
//! 3. Kotlin opens the URL in the Android system browser (`Intent.ACTION_VIEW`).
//! 4. After user consent, browser redirects to `http://127.0.0.1:{port}/auth/callback?...`.
//! 5. Core exchanges the code, verifies RS256 ID token against JWKS, and seals tokens into Keystore-backed `chatgpt.dat`.

use crate::android::{settings, voice};
use crate::chatgpt;
use serde::Serialize;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::oneshot;

#[derive(Clone, Debug, Default, Serialize)]
pub struct LoginStatus {
    /// "idle" | "waiting_browser" | "signed_in" | "error" | "cancelled"
    pub state: String,
    pub signed_in: bool,
    pub email: String,
    pub client_id: String,
    pub expires_in_s: i64,
    pub has_direct_scope: bool,
    pub auth_url: String,
    pub usage_url: String,
    pub error: String,
}

struct AccountState {
    phase: String,
    auth_url: String,
    last_error: String,
    cancel_tx: Option<oneshot::Sender<()>>,
    generation: u64,
}

impl Default for AccountState {
    fn default() -> Self {
        Self {
            phase: "idle".into(),
            auth_url: String::new(),
            last_error: String::new(),
            cancel_tx: None,
            generation: 0,
        }
    }
}

static STATE: OnceLock<Mutex<AccountState>> = OnceLock::new();

fn state() -> &'static Mutex<AccountState> {
    STATE.get_or_init(|| Mutex::new(AccountState::default()))
}

pub fn status() -> LoginStatus {
    let info = chatgpt::account_info();
    let (phase, auth_url, last_error) = state()
        .lock()
        .map(|g| (g.phase.clone(), g.auth_url.clone(), g.last_error.clone()))
        .unwrap_or_else(|_| ("idle".into(), String::new(), String::new()));

    let effective_state = if phase == "waiting_browser" {
        "waiting_browser".into()
    } else if info.signed_in {
        "signed_in".into()
    } else if !last_error.is_empty() && phase == "error" {
        "error".into()
    } else if phase == "cancelled" {
        "cancelled".into()
    } else {
        "idle".into()
    };

    let err = if !last_error.is_empty() {
        last_error
    } else {
        info.error
    };

    LoginStatus {
        state: effective_state,
        signed_in: info.signed_in,
        email: info.email,
        client_id: info.client_id,
        expires_in_s: info.expires_in_s,
        has_direct_scope: info.has_direct_scope,
        auth_url,
        usage_url: chatgpt::USAGE.into(),
        error: settings::redact_text(&err),
    }
}

pub fn status_json() -> String {
    serde_json::to_string(&status()).unwrap_or_else(|_| "{}".into())
}

/// Start the core PKCE OAuth loopback flow and return the authorize URL to open in Android's browser.
pub fn start_login(fresh: bool) -> Result<String, String> {
    voice::ensure_tls_provider();
    let rt = voice::runtime().map_err(|e| settings::redact_text(&format!("{e:#}")))?;

    let (cancel_tx, cancel_rx) = oneshot::channel();
    let (url_tx, url_rx) = oneshot::channel::<Result<String, String>>();
    let (generation, prev_cancel) = {
        let Ok(mut g) = state().lock() else {
            return Err("账号状态锁异常".into());
        };
        let prev = g.cancel_tx.take();
        g.generation += 1;
        g.phase = "waiting_browser".into();
        g.auth_url.clear();
        g.last_error.clear();
        g.cancel_tx = Some(cancel_tx);
        (g.generation, prev)
    };
    if let Some(tx) = prev_cancel {
        let _ = tx.send(());
    }

    rt.spawn(async move {
        let url_sender = std::sync::Arc::new(Mutex::new(Some(url_tx)));
        let url_sender_cb = url_sender.clone();
        let res = chatgpt::login_with_callback(fresh, cancel_rx, move |url| {
            if let Ok(mut g) = state().lock()
                && g.generation == generation
            {
                g.auth_url = url.clone();
            }
            if let Ok(mut slot) = url_sender_cb.lock()
                && let Some(tx) = slot.take()
            {
                let _ = tx.send(Ok(url));
            }
        })
        .await;

        let mut early_err: Option<String> = None;
        if let Ok(mut g) = state().lock()
            && g.generation == generation
        {
            g.cancel_tx = None;
            g.auth_url.clear();
            match &res {
                Ok(_) => {
                    g.phase = "signed_in".into();
                    g.last_error.clear();
                }
                Err(e) => {
                    let msg = settings::redact_text(&format!("{e:#}"));
                    if msg.contains("已取消登录") {
                        g.phase = "cancelled".into();
                        g.last_error.clear();
                    } else {
                        g.phase = "error".into();
                        g.last_error = msg.clone();
                    }
                    early_err = Some(msg);
                }
            }
        } else if let Err(e) = &res {
            early_err = Some(settings::redact_text(&format!("{e:#}")));
        }

        if let Ok(mut slot) = url_sender.lock()
            && let Some(tx) = slot.take()
        {
            let err_msg = early_err.unwrap_or_else(|| "无法生成 ChatGPT 登录链接".into());
            let _ = tx.send(Err(err_msg));
        }

        if res.is_ok() {
            crate::android::agent_loop::invalidate_auth_cache();
            let _ = tokio::task::spawn_blocking(crate::android::quota_bridge::sync_local).await;
        }
    });

    // Block briefly (local TcpListener bind is sub-millisecond) to return the authorize URL cleanly to Kotlin.
    match rt.block_on(async { tokio::time::timeout(Duration::from_secs(5), url_rx).await }) {
        Ok(Ok(Ok(url))) => Ok(url),
        Ok(Ok(Err(err))) => Err(err),
        Ok(Err(_)) => {
            let st = status();
            Err(if st.error.is_empty() {
                "无法生成 ChatGPT 登录链接".into()
            } else {
                st.error
            })
        }
        Err(_) => {
            cancel_login();
            Err("生成 ChatGPT 登录链接超时".into())
        }
    }
}

pub fn cancel_login() -> LoginStatus {
    let prev = {
        let Ok(mut g) = state().lock() else {
            return status();
        };
        let tx = g.cancel_tx.take();
        g.generation += 1;
        g.auth_url.clear();
        if g.phase == "waiting_browser" {
            g.phase = "cancelled".into();
        }
        g.last_error.clear();
        tx
    };
    if let Some(tx) = prev {
        let _ = tx.send(());
    }
    status()
}

pub fn logout() -> Result<LoginStatus, String> {
    voice::ensure_tls_provider();
    let _ = cancel_login();
    let rt = voice::runtime().map_err(|e| settings::redact_text(&format!("{e:#}")))?;
    match rt.block_on(async { tokio::time::timeout(Duration::from_secs(10), chatgpt::logout()).await }) {
        Ok(res) => res.map_err(|e| settings::redact_text(&format!("{e:#}")))?,
        Err(_) => return Err("退出 ChatGPT 登录超时（10s），请稍后重试".into()),
    }
    if let Ok(mut g) = state().lock() {
        g.phase = "idle".into();
        g.last_error.clear();
    }
    crate::android::agent_loop::invalidate_auth_cache();
    let _ = rt.block_on(async {
        tokio::task::spawn_blocking(crate::android::quota_bridge::sync_local).await
    });
    Ok(status())
}
