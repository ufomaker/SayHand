//! Android permission status stub (A0). Runtime checks/guidance land in A1/A2/A4.

use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct PermissionStatus {
    pub accessibility: &'static str,
    pub media_projection: &'static str,
    pub overlay: &'static str,
    pub microphone: &'static str,
    pub notifications: &'static str,
}

pub fn status() -> PermissionStatus {
    PermissionStatus {
        accessibility: "pending_a1",
        media_projection: "pending_a1",
        overlay: "pending_a1",
        microphone: "pending_a2",
        notifications: "pending_a2",
    }
}
