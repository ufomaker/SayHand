//! Android permission and A1/A2 runtime status tracking.
//! Updated from Kotlin via `SayHandCore.nativeUpdateA1Status` and `SayHandCore.nativeUpdateVoiceStatus`.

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
    /// "granted" | "not_granted" | "unknown"
    pub microphone: String,
    /// "granted" | "not_granted" | "unknown"
    pub notifications: String,
    pub voice_service_running: bool,
    pub battery_exempt: bool,
}

impl Default for PermissionStatus {
    fn default() -> Self {
        Self {
            accessibility: "unknown".into(),
            media_projection: "unknown".into(),
            overlay: "unknown".into(),
            ball_running: false,
            capturing: false,
            microphone: "unknown".into(),
            notifications: "unknown".into(),
            voice_service_running: false,
            battery_exempt: false,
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

pub fn update_voice_status(microphone: String, notifications: String, voice_service_running: bool) {
    if let Ok(mut g) = slot().lock() {
        g.microphone = microphone;
        g.notifications = notifications;
        g.voice_service_running = voice_service_running;
    }
}

pub fn update_keep_alive_status(battery_exempt: bool) {
    if let Ok(mut g) = slot().lock() {
        g.battery_exempt = battery_exempt;
    }
}

pub fn status() -> PermissionStatus {
    slot().lock().map(|g| g.clone()).unwrap_or_default()
}
