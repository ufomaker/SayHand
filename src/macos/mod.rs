//! macOS platform modules supporting M1 (hands and feet).
//! Note: the 7 Windows-only modules redirected via `#[cfg_attr(not(windows), path = "macos/...")]`
//! in `src/main.rs` (`annotate_window`, `ball`, `capture`, `settings_window`, `tray`, `type_box`, `wincrypt`)
//! are intentionally NOT declared here to avoid duplicate module definitions.

pub mod ball;
pub mod bridge;
pub mod crypto_bridge;
pub mod displays;
pub mod input;
pub mod input_hook;
pub mod keys;
pub mod m3_accept;
pub mod omni;
pub mod permissions;
pub mod start_menu;
pub mod ui_bridge;

#[cfg(test)]
mod acceptance;
