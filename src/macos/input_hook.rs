//! Global `CGEventTap` listener for macOS (`src/input_hook.rs` backend).

use crate::input_hook::{Core, GuardEv, Mouse};
use crate::macos::{bridge, input as mac_input, keys as mac_keys, permissions};
use crate::overlay::Press;
use anyhow::{Result, anyhow};
use std::ffi::{CStr, c_char, c_void};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::time::Instant;

struct TapCtx {
    core: Core,
    generation: Arc<AtomicU64>,
    on: Box<dyn Fn(GuardEv) + Send>,
}

struct ReadyCtx {
    tx: Sender<Result<usize>>,
}

extern "C" fn on_ready(ctx: *mut c_void, ok: bool, run_loop_ptr: usize, err: *const c_char) {
    let tx = unsafe { &*(ctx as *const ReadyCtx) }.tx.clone();
    if ok {
        let _ = tx.send(Ok(run_loop_ptr));
    } else {
        let detail = if err.is_null() {
            "未知错误".to_string()
        } else {
            unsafe { CStr::from_ptr(err).to_string_lossy().into_owned() }
        };
        let status = permissions::ensure_input_tap_permissions();
        let missing = status.missing_input_names();
        let msg = if !missing.is_empty() {
            format!(
                "无法安装 macOS 键鼠监听（CGEventTap）：缺少 {}；已触发系统授权弹窗，请在「系统设置 → 隐私与安全性」开启后点击「重试」",
                missing.join("、")
            )
        } else {
            format!("无法安装 macOS 键鼠监听（CGEventTap）：{detail}")
        };
        let _ = tx.send(Err(anyhow!("{msg}")));
    }
}

extern "C" fn on_event(ctx: *mut c_void, ev: *const bridge::ShEventData) -> bool {
    if ctx.is_null() || ev.is_null() {
        return false;
    }
    let st = unsafe { &mut *(ctx as *mut TapCtx) };
    let ev = unsafe { *ev };

    // Events replayed in the user's name pass straight through without re-entering Core.
    if ev.tag == mac_input::TAG_USERS {
        return false;
    }
    let injected = ev.tag == mac_input::TAG_EXECUTOR;
    let now = Instant::now();

    let emit = |generation: &Arc<AtomicU64>, on: &dyn Fn(GuardEv), g: GuardEv| {
        if matches!(g, GuardEv::Takeover(..) | GuardEv::Stop | GuardEv::Halt | GuardEv::Front(Press::Ball)) {
            generation.fetch_add(1, Ordering::Relaxed);
        }
        on(g);
    };

    match ev.kind {
        1 | 2 | 3 => {
            let Some(vk) = mac_keys::macos_to_vk(ev.keycode) else {
                return false;
            };
            let down = match ev.kind {
                1 => true,
                2 => false,
                _ => mac_keys::modifier_is_down(vk, ev.flags),
            };
            let held = if ev.kind == 3 {
                mac_keys::flags_to_held(mac_keys::flags_before_modifier(vk, down, ev.flags))
            } else {
                mac_keys::flags_to_held(ev.flags)
            };
            let (evs, hide, tell) = st.core.press((vk, 0), down, injected, held, now);
            for g in evs {
                emit(&st.generation, &*st.on, g);
            }
            if !tell.is_empty() {
                mac_input::tell(&tell);
            }
            hide
        }
        4 | 5 | 6 | 7 => {
            let m = match ev.kind {
                4 => Mouse::Move(ev.dx, ev.dy),
                5 => Mouse::Button(ev.button.clamp(0, 7) as u8, true),
                6 => Mouse::Button(ev.button.clamp(0, 7) as u8, false),
                _ => Mouse::Wheel,
            };
            let mut evs = st.core.clicked(m, injected, now);
            let (g, v) = st.core.mouse(m, (ev.x, ev.y), injected, now);
            if let Some(g) = g {
                evs.push(g);
            }
            for g in evs {
                emit(&st.generation, &*st.on, g);
            }
            if let Some((wx, wy)) = v.warp {
                unsafe {
                    bridge::sh_post_mouse_move(wx, wy, -1, 0, mac_input::TAG_EXECUTOR);
                }
            }
            v.hide
        }
        _ => false,
    }
}

pub struct Hooks {
    run_loop: usize,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Hooks {
    fn drop(&mut self) {
        if self.run_loop != 0 {
            unsafe { bridge::sh_tap_stop(self.run_loop) };
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

pub fn start(core: Core, generation: Arc<AtomicU64>, on: impl Fn(GuardEv) + Send + 'static) -> Result<Hooks> {
    let (tx, rx) = std::sync::mpsc::channel();
    let thread = std::thread::spawn(move || {
        let mut ctx = TapCtx {
            core,
            generation,
            on: Box::new(on),
        };
        let mut ready = ReadyCtx { tx };
        unsafe {
            bridge::sh_tap_run_on_current_thread(
                on_event,
                (&raw mut ctx).cast(),
                on_ready,
                (&raw mut ready).cast(),
            );
        }
    });
    match rx.recv()? {
        Ok(run_loop) => Ok(Hooks {
            run_loop,
            thread: Some(thread),
        }),
        Err(e) => {
            let _ = thread.join();
            Err(e)
        }
    }
}
