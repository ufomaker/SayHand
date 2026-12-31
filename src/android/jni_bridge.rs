//! Clean unified JNI exports for Android SayHand (`com.ufomaker.sayhand.SayHandCore`),
//! wiring the exact upstream v0.3.0 `App` + `Agent` + `assets/settings.html`.

use crate::android::{displays, input, permissions, runtime, self_check};
use crate::{audio, ball, capture, settings_window, wincrypt};
use jni::objects::{JByteBuffer, JClass, JShortArray, JString};
use jni::sys::{jboolean, jint};
use jni::EnvUnowned;

use std::ffi::CString;
use std::sync::Once;

unsafe extern "C" {
    fn __android_log_write(prio: i32, tag: *const std::ffi::c_char, text: *const std::ffi::c_char) -> i32;
}

pub fn log_info(msg: &str) {
    let tag = CString::new("SayHandRust").unwrap();
    let txt = CString::new(msg.replace('\0', " ")).unwrap_or_else(|_| CString::new("(bad log)").unwrap());
    unsafe { __android_log_write(4, tag.as_ptr(), txt.as_ptr()) };
}

pub fn log_error(msg: &str) {
    let tag = CString::new("SayHandRust").unwrap();
    let txt = CString::new(msg.replace('\0', " ")).unwrap_or_else(|_| CString::new("(bad log)").unwrap());
    unsafe { __android_log_write(6, tag.as_ptr(), txt.as_ptr()) };
}

fn init_logger() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            let msg = format!("PANIC: {info}");
            log_error(&msg);
            runtime::set_last_error(msg);
        }));
        log_info("init_logger installed panic hook");
    });
}

fn jstr(env: &mut jni::Env, s: &JString) -> Result<String, jni::errors::Error> {
    if s.is_null() {
        return Ok(String::new());
    }
    s.try_to_string(env)
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeInit<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    files_dir: JString<'caller>,
) -> JString<'caller> {
    init_logger();
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let dir = jstr(env, &files_dir)?;
        let _ = wincrypt::init_keystore(env);
        let _ = input::init_bridge(env);
        if !dir.is_empty() {
            runtime::start(&dir);
        }
        JString::from_str(
            env,
            serde_json::json!({ "ok": true, "version": env!("CARGO_PKG_VERSION") }).to_string(),
        )
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeCoreInfo<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let json = serde_json::json!({
            "core_version": env!("CARGO_PKG_VERSION"),
            "target_os": std::env::consts::OS,
            "target_arch": std::env::consts::ARCH,
            "tls_backend": "rustls",
        })
        .to_string();
        JString::from_str(env, json)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSelfCheck<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        JString::from_str(env, self_check::self_check_json())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSetPermissions<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    accessibility: jboolean,
    overlay: jboolean,
    record_audio: jboolean,
    media_projection: jboolean,
    battery_ignored: jboolean,
) {
    let outcome = unowned_env.with_env(|_env| -> Result<(), jni::errors::Error> {
        let capturing = capture::stats().capturing;
        permissions::update_a1_status(
            if accessibility { "enabled" } else { "disabled" }.into(),
            if media_projection { if capturing { "capturing" } else { "granted" } } else { "not_granted" }.into(),
            if overlay { "granted" } else { "not_granted" }.into(),
            overlay,
            capturing,
        );
        permissions::update_voice_status(
            if record_audio { "granted" } else { "not_granted" }.into(),
            "unknown".into(),
            false,
        );
        permissions::update_keep_alive_status(battery_ignored);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSetDisplayInfo<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    w: jint,
    h: jint,
    dpi: jint,
) {
    let outcome = unowned_env.with_env(|_env| -> Result<(), jni::errors::Error> {
        displays::set_primary(w.max(0) as u32, h.max(0) as u32, dpi.max(0) as u32);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSetInstalledApps<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    apps: JString<'caller>,
) {
    let outcome = unowned_env.with_env(|env| -> Result<(), jni::errors::Error> {
        let list = jstr(env, &apps)?;
        crate::android::input::set_installed_apps(list);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeUpdateA1Status<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    accessibility: JString<'caller>,
    media_projection: JString<'caller>,
    overlay: JString<'caller>,
    ball_running: jboolean,
    capturing: jboolean,
) {
    let outcome = unowned_env.with_env(|env| -> Result<(), jni::errors::Error> {
        let a11y = jstr(env, &accessibility)?;
        let mp = jstr(env, &media_projection)?;
        let ov = jstr(env, &overlay)?;
        permissions::update_a1_status(a11y, mp, ov, ball_running, capturing);
        capture::set_capturing(capturing);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeUpdateVoiceStatus<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    mic_permission: JString<'caller>,
    notif_permission: JString<'caller>,
    service_running: jboolean,
    _sample_rate: jint,
) {
    let outcome = unowned_env.with_env(|env| -> Result<(), jni::errors::Error> {
        let mic = jstr(env, &mic_permission)?;
        let notif = jstr(env, &notif_permission)?;
        permissions::update_voice_status(mic, notif, service_running);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeUpdateKeepAliveStatus<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    battery_exempt: jboolean,
) {
    let outcome = unowned_env.with_env(|_env| -> Result<(), jni::errors::Error> {
        permissions::update_keep_alive_status(battery_exempt);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSetCapturing<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    capturing: jboolean,
) {
    let outcome = unowned_env.with_env(|_env| -> Result<(), jni::errors::Error> {
        capture::set_capturing(capturing);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativePushRgbaFrame<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    w: jint,
    h: jint,
    row_stride: jint,
    pixel_stride: jint,
    buf: JByteBuffer<'caller>,
    offset: jint,
    display_x: jint,
    display_y: jint,
    display_index: jint,
) -> jni::sys::jlong {
    let outcome = unowned_env.with_env(|env| -> Result<jni::sys::jlong, jni::errors::Error> {
        let addr = env.get_direct_buffer_address(&buf)?;
        let cap = env.get_direct_buffer_capacity(&buf)?;
        let off = offset.max(0) as usize;
        if off >= cap {
            return Ok(-1);
        }
        let slice = unsafe { std::slice::from_raw_parts(addr.add(off), cap - off) };
        match capture::push_rgba_frame(
            w.max(0) as u32,
            h.max(0) as u32,
            row_stride.max(0) as usize,
            pixel_stride.max(0) as usize,
            slice,
            display_x,
            display_y,
            display_index.max(0) as usize,
        ) {
            Ok(count) => Ok(count as jni::sys::jlong),
            Err(_) => Ok(-1),
        }
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeCaptureStats<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        JString::from_str(env, capture::stats_json())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

// ---- Unified v0.3.0 Runtime Controls ----

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeReloadRuntime<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) {
    let outcome = unowned_env.with_env(|_env| -> Result<(), jni::errors::Error> {
        runtime::reload();
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeAgentStatus<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        JString::from_str(env, ball::status_json())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeDrainSubtitles<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        JString::from_str(env, ball::drain_subtitles_json())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSendTalk<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    down: jboolean,
) {
    let outcome = unowned_env.with_env(|_env| -> Result<(), jni::errors::Error> {
        runtime::send_talk(down);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSendText<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    text: JString<'caller>,
) {
    let outcome = unowned_env.with_env(|env| -> Result<(), jni::errors::Error> {
        let t = jstr(env, &text)?;
        runtime::send_text(&t);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSendStop<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) {
    let outcome = unowned_env.with_env(|_env| -> Result<(), jni::errors::Error> {
        runtime::send_stop();
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSendConfirm<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    yes: jboolean,
) {
    let outcome = unowned_env.with_env(|_env| -> Result<(), jni::errors::Error> {
        runtime::send_confirm(yes);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSendTakeover<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    x: jint,
    y: jint,
) {
    let outcome = unowned_env.with_env(|_env| -> Result<(), jni::errors::Error> {
        runtime::send_takeover(x, y);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativePushPcm16<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    samples: JShortArray<'caller>,
    len: jint,
    _sample_rate: jint,
) -> jni::sys::jfloat {
    let outcome = unowned_env.with_env(|env| -> Result<jni::sys::jfloat, jni::errors::Error> {
        let n = len.max(0) as usize;
        if n == 0 {
            return Ok(0.0);
        }
        let mut buf = vec![0i16; n];
        samples.get_region(env, 0, &mut buf)?;
        let sum_sq: f64 = buf.iter().map(|&s| {
            let v = s as f64 / 32768.0;
            v * v
        }).sum();
        let rms = (sum_sq / n as f64).sqrt().min(1.0) as f32;
        audio::android_push_pcm(&buf);
        Ok(rms)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeModelSummary<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let summary = match runtime::app() {
            Some(a) => {
                let st = a.accounts().state(&[]);
                let work = st["work"].as_str().unwrap_or("");
                let hear = st["hear"].as_str().unwrap_or("");
                if work.is_empty() {
                    "未连接模型".to_string()
                } else {
                    format!("{work} · {hear}")
                }
            }
            None => {
                if !runtime::last_error().is_empty() {
                    "启动失败".to_string()
                } else {
                    "启动中…".to_string()
                }
            }
        };
        JString::from_str(env, summary)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

// ---- Unified v0.3.0 WebView Settings Bridge (`assets/settings.html`) ----

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSettingsHtml<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        JString::from_str(env, settings_window::render_html())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSettingsOpen<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    page: JString<'caller>,
) {
    let outcome = unowned_env.with_env(|env| -> Result<(), jni::errors::Error> {
        let p = jstr(env, &page)?;
        settings_window::open_page_from_ui(&p);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSettingsClose<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) {
    let outcome = unowned_env.with_env(|_env| -> Result<(), jni::errors::Error> {
        settings_window::close_from_ui();
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSettingsPostMessage<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    json: JString<'caller>,
) {
    let outcome = unowned_env.with_env(|env| -> Result<(), jni::errors::Error> {
        let raw = jstr(env, &json)?;
        settings_window::handle_message(&raw);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSettingsPollMessages<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        JString::from_str(env, settings_window::poll_messages_json())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSettingsClipboardPaste<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    text: JString<'caller>,
) {
    let outcome = unowned_env.with_env(|env| -> Result<(), jni::errors::Error> {
        let t = jstr(env, &text)?;
        settings_window::clipboard_pasted(&t);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSetHotkeyLabel<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    label: JString<'caller>,
) {
    let outcome = unowned_env.with_env(|env| -> Result<(), jni::errors::Error> {
        let l = jstr(env, &label)?;
        settings_window::set_hotkey_label(&l);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}
