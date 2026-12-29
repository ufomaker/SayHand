//! Android permission and A1 runtime status tracking.
//! Updated from Kotlin via `SayHandCore.nativeUpdateA1Status`.

use serde::Serialize;
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, Serialize)]
pub struct PermissionStatus {
    /// "enabled" | "enabled_not_bound" | "disabled" | "unknown"
    pub accessibility: String,
    /// "capturing" | "granted" | "not_granted" | "unknown"
    pub media_projection: String,
    /// "running" | "granted" | "not_granted" | "unknown"
    pub overlay: String,
    pub ball_running: bool,
    pub capturing: bool,
    pub microphone: &'static str,
    pub notifications: &'static str,
}

impl Default for PermissionStatus {
    fn default() -> Self {
        Self {
            accessibility: "unknown".into(),
            media_projection: "unknown".into(),
            overlay: "unknown".into(),
            ball_running: false,
            capturing: false,
            microphone: "pending_a2",
            notifications: "pending_a2",
        }
    }
}

static STATE: OnceLock<Mutex<PermissionStatus>> = OnceLock::new();

fn slot() -> &'static Mutex<PermissionStatus> {
    STATE.get_or_init(|| Mutex::new(PermissionStatus::default()))
}

pub fn update_a1_status(
    accessibility: String,
    media_projection: String,
    overlay: String,
    ball_running: bool,
    capturing: bool,
) {
    if let Ok(mut g) = slot().lock() {
        g.accessibility = accessibility;
        g.media_projection = media_projection;
        g.overlay = overlay;
        g.ball_running = ball_running;
        g.capturing = capturing;
    }
}

pub fn status() -> PermissionStatus {
    slot().lock().map(|g| g.clone()).unwrap_or_default()
}
