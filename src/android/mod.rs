//! Android platform modules for SayHand (v0.3.0 1:1 Windows parity).
//! The 7 Windows-redirected modules (`annotate_window`, `ball`, `capture`, `settings_window`,
//! `tray`, `type_box`, `wincrypt`) are mounted at crate root via `#[cfg_attr(target_os = "android", path = "android/...")]`.

pub mod displays;
pub mod input;
pub mod jni_bridge;
pub mod permissions;
pub mod runtime;
pub mod self_check;
