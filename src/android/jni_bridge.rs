//! Clean unified JNI exports for Android SayHand (`com.ufomaker.sayhand.SayHandCore`),
//! wiring the exact upstream v0.3.0 `App` + `Agent` + `assets/settings.html`.

use crate::android::{displays, input, permissions, runtime, self_check};
use crate::{audio, ball, capture, settings_window, wincrypt};
use jni::objects::{JByteBuffer, JClass, JShortArray, JString};
use jni::sys::{jboolean, jint};
use jni::EnvUnowned;

fn init_logger() {}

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
) {
    init_logger();
    let outcome = unowned_env.with_env(|env| -> Result<(), jni::errors::Error> {
        let dir = jstr(env, &files_dir)?;
        let _ = wincrypt::init_keystore(env);
        let _ = input::init_bridge(env);
        if !dir.is_empty() {
            runtime::start(&dir);
        }
        Ok(())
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
    buf: JByteBuffer<'caller>,
    w: jint,
    h: jint,
    row_stride: jint,
    pixel_stride: jint,
) -> jboolean {
    let outcome = unowned_env.with_env(|env| -> Result<jboolean, jni::errors::Error> {
        let addr = env.get_direct_buffer_address(&buf)?;
        let cap = env.get_direct_buffer_capacity(&buf)?;
        let slice = unsafe { std::slice::from_raw_parts(addr, cap) };
        let ok = capture::push_rgba_frame(
            w.max(0) as u32,
            h.max(0) as u32,
            row_stride.max(0) as usize,
            pixel_stride.max(0) as usize,
            slice,
            0,
            0,
            0,
        )
        .is_ok();
        Ok(ok)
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
) {
    let outcome = unowned_env.with_env(|env| -> Result<(), jni::errors::Error> {
        let n = len.max(0) as usize;
        if n == 0 {
            return Ok(());
        }
        let mut buf = vec![0i16; n];
        env.get_short_array_region(&samples, 0, &mut buf)?;
        audio::android_push_pcm(&buf);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeModelSummary<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let summary = runtime::app()
            .map(|a| {
                let st = a.accounts().state(&[]);
                let work = st["work"].as_str().unwrap_or("");
                let hear = st["hear"].as_str().unwrap_or("");
                if work.is_empty() {
                    "未连接模型".to_string()
                } else {
                    format!("{work} · {hear}")
                }
            })
            .unwrap_or_else(|| "启动中…".to_string());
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
        settings_window::close();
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
