//! Shared library entrypoint for SayHand on Android (`cdylib` -> `libsayhand.so`).
//! On desktop targets (`windows` / `macos`), `src/main.rs` remains the sole binary entry so
//! upstream sync merges stay clean and desktop builds/tests are unaffected.

#![cfg_attr(target_os = "android", allow(dead_code, unused_imports))]

#[cfg(target_os = "android")]
#[derive(Clone, Debug, Default)]
pub struct Args {
    pub rest: Vec<String>,
}

#[cfg(target_os = "android")]
pub async fn run(cfg: config::Config, prompts: prompts::Prompts, _args: Args, face: Option<std::sync::Arc<app::App>>) -> anyhow::Result<()> {
    android::runtime::run_engine(cfg, prompts, face).await
}

#[cfg(target_os = "android")]
mod accounts;
#[cfg(target_os = "android")]
mod action;
#[cfg(target_os = "android")]
mod afterwards;
#[cfg(target_os = "android")]
mod agent;
#[cfg(target_os = "android")]
mod android;
#[cfg(target_os = "android")]
mod annotate;
#[cfg(target_os = "android")]
#[path = "android/annotate_window.rs"]
mod annotate_window;
#[cfg(target_os = "android")]
mod app;
#[cfg(target_os = "android")]
mod audio;
#[cfg(target_os = "android")]
mod auth;
#[cfg(target_os = "android")]
#[path = "android/ball.rs"]
mod ball;
#[cfg(target_os = "android")]
mod batch_guard;
#[cfg(target_os = "android")]
#[path = "android/capture.rs"]
mod capture;
#[cfg(target_os = "android")]
mod caret;
#[cfg(target_os = "android")]
mod chatgpt;
#[cfg(target_os = "android")]
mod chord;
#[cfg(target_os = "android")]
mod config;
#[cfg(target_os = "android")]
mod console_input;
#[cfg(target_os = "android")]
mod conversation;
#[cfg(target_os = "android")]
mod crops;
#[cfg(target_os = "android")]
mod displays;
#[cfg(target_os = "android")]
mod executor;
#[cfg(target_os = "android")]
mod fast;
#[cfg(target_os = "android")]
mod frame;
#[cfg(target_os = "android")]
mod frame_history;
#[cfg(target_os = "android")]
mod hearing;
#[cfg(target_os = "android")]
mod input;
#[cfg(target_os = "android")]
mod input_hook;
#[cfg(target_os = "android")]
mod key;
#[cfg(target_os = "android")]
mod keys;
#[cfg(target_os = "android")]
mod laps;
#[cfg(target_os = "android")]
mod ledger;
#[cfg(target_os = "android")]
mod level_meter;
#[cfg(target_os = "android")]
mod listener;
#[cfg(target_os = "android")]
mod live_rtc;
#[cfg(target_os = "android")]
mod log;
#[cfg(target_os = "android")]
mod memory;
#[cfg(target_os = "android")]
mod offers;
#[cfg(target_os = "android")]
mod overlay;
#[cfg(target_os = "android")]
mod phrases;
#[cfg(target_os = "android")]
mod pointer_lease;
#[cfg(target_os = "android")]
mod probe;
#[cfg(target_os = "android")]
mod progress;
#[cfg(target_os = "android")]
mod prompts;
#[cfg(target_os = "android")]
mod proxy;
#[cfg(target_os = "android")]
mod replay;
#[cfg(target_os = "android")]
mod services;
#[cfg(target_os = "android")]
#[path = "android/settings_window.rs"]
mod settings_window;
#[cfg(target_os = "android")]
mod sim;
#[cfg(target_os = "android")]
mod snaps;
#[cfg(target_os = "android")]
mod start_menu;
#[cfg(target_os = "android")]
mod track;
#[cfg(target_os = "android")]
mod transcriber;
#[cfg(target_os = "android")]
#[path = "android/tray.rs"]
mod tray;
#[cfg(target_os = "android")]
mod trouble;
#[cfg(target_os = "android")]
#[path = "android/type_box.rs"]
mod type_box;
#[cfg(target_os = "android")]
mod ui;
#[cfg(target_os = "android")]
mod vision;
#[cfg(target_os = "android")]
mod voice;
#[cfg(target_os = "android")]
mod voice_onset;
#[cfg(target_os = "android")]
#[path = "android/wincrypt.rs"]
mod wincrypt;
#[cfg(target_os = "android")]
mod wire;
#[cfg(target_os = "android")]
mod write_along;
