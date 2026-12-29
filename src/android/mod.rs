//! Android platform modules for SayHand (A3).
//! The 7 Windows-redirected modules (`annotate_window`, `ball`, `capture`, `settings_window`,
//! `tray`, `type_box`, `wincrypt`) are mounted at crate root via `#[cfg_attr(target_os = "android", path = "android/...")]`.

pub mod account;
pub mod agent_loop;
pub mod displays;
pub mod jni_bridge;
pub mod permissions;
pub mod quota_bridge;
pub mod self_check;
pub mod settings;
pub mod voice;
