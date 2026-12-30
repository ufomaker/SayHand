//! JNI entrypoints for `com.ufomaker.sayhand.SayHandCore`.

use crate::android::{account, agent_loop, displays, permissions, quota_bridge, self_check, settings, voice};
use crate::{capture, wincrypt};
use jni::EnvUnowned;
use jni::objects::{JByteBuffer, JClass, JShortArray, JString};
use jni::sys::{jboolean, jfloat, jint, jlong};

fn jstr_opt(env: &jni::Env, s: &JString) -> Result<String, jni::errors::Error> {
    if s.is_null() {
        Ok(String::new())
    } else {
        s.try_to_string(env)
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeCoreInfo<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let json = self_check::core_info_json();
        JString::from_str(env, json)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeInit<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    files_dir: JString<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let dir = jstr_opt(env, &files_dir)?;
        self_check::set_files_dir(dir);
        let _ = wincrypt::init_keystore(env);
        voice::ensure_tls_provider();
        let _ = settings::load_from_disk();
        let _ = quota_bridge::sync_local();
        let json = self_check::core_info_json();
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
        let json = self_check::run_all();
        JString::from_str(env, json)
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
        if w > 0 && h > 0 {
            displays::set_primary(w as u32, h as u32, dpi.max(0) as u32);
        }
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
        let acc = jstr_opt(env, &accessibility)?;
        let mp = jstr_opt(env, &media_projection)?;
        let ov = jstr_opt(env, &overlay)?;
        capture::set_capturing(capturing);
        permissions::update_a1_status(acc, mp, ov, ball_running, capturing);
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
    buffer: JByteBuffer<'caller>,
    offset: jint,
    display_x: jint,
    display_y: jint,
    display_index: jint,
) -> jlong {
    let outcome = unowned_env.with_env(|env| -> Result<jlong, jni::errors::Error> {
        if w <= 0 || h <= 0 || row_stride <= 0 || pixel_stride <= 0 || offset < 0 {
            capture::set_last_error(format!(
                "invalid frame args: {w}x{h} row={row_stride} px={pixel_stride} off={offset}"
            ));
            return Ok(-1);
        }
        let ptr = match env.get_direct_buffer_address(&buffer) {
            Ok(p) if !p.is_null() => p,
            Ok(_) => {
                capture::set_last_error("direct ByteBuffer address is null".into());
                return Ok(-1);
            }
            Err(e) => {
                capture::set_last_error(format!("buffer is not direct: {e}"));
                return Ok(-1);
            }
        };
        let cap = match env.get_direct_buffer_capacity(&buffer) {
            Ok(c) => c,
            Err(e) => {
                capture::set_last_error(format!("cannot read direct buffer capacity: {e}"));
                return Ok(-1);
            }
        };
        let off = offset as usize;
        if off >= cap {
            capture::set_last_error(format!("buffer offset {off} >= capacity {cap}"));
            return Ok(-1);
        }
        let slice = unsafe { std::slice::from_raw_parts(ptr.add(off), cap - off) };
        match capture::push_rgba_frame(
            w as u32,
            h as u32,
            row_stride as usize,
            pixel_stride as usize,
            slice,
            display_x,
            display_y,
            display_index.max(0) as usize,
        ) {
            Ok(count) => Ok(count as jlong),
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
        let json = capture::stats_json();
        JString::from_str(env, json)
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
    sample_rate: jint,
) {
    let outcome = unowned_env.with_env(|env| -> Result<(), jni::errors::Error> {
        let mic = jstr_opt(env, &mic_permission)?;
        let notif = jstr_opt(env, &notif_permission)?;
        let sr = sample_rate.max(0) as u32;
        permissions::update_voice_status(mic.clone(), notif.clone(), service_running);
        voice::update_permissions(mic, notif, service_running, sr);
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
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSetLaunchableApps<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    apps_json: JString<'caller>,
) {
    let outcome = unowned_env.with_env(|env| -> Result<(), jni::errors::Error> {
        let json = jstr_opt(env, &apps_json)?;
        voice::set_launchable_apps(&json);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeStartVoiceSession<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    mode: JString<'caller>,
    sample_rate: jint,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let mode_str = jstr_opt(env, &mode)?;
        let sr = sample_rate.max(0) as u32;
        let st = voice::start_session(&mode_str, sr);
        let json = serde_json::to_string(&st).unwrap_or_else(|_| "{}".into());
        JString::from_str(env, json)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeStopVoiceSession<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let st = voice::stop_session();
        let json = serde_json::to_string(&st).unwrap_or_else(|_| "{}".into());
        JString::from_str(env, json)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativePushPcm16<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    samples: JShortArray<'caller>,
    count: jint,
    sample_rate: jint,
) -> jfloat {
    let outcome = unowned_env.with_env(|env| -> Result<jfloat, jni::errors::Error> {
        if count <= 0 || samples.is_null() {
            return Ok(0.0);
        }
        let n = count as usize;
        let len = samples.len(env)?;
        if n > len || n > 480_000 {
            return Ok(-1.0);
        }
        let mut buf = vec![0i16; n];
        if samples.get_region(env, 0, &mut buf).is_err() {
            return Ok(-1.0);
        }
        let sr = sample_rate.max(0) as u32;
        Ok(voice::push_pcm16(&buf, sr))
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeVoiceStatus<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let json = voice::stats_json();
        JString::from_str(env, json)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeLoadSettings<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let _ = settings::load_from_disk();
        JString::from_str(env, settings::redacted_json())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeLoadSettingsForEdit<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let _ = settings::load_from_disk();
        JString::from_str(env, settings::editable_json())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSaveSettings<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    raw_json: JString<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let txt = jstr_opt(env, &raw_json)?;
        let resp = match settings::save_json(&txt) {
            Ok(_) => {
                let _ = quota_bridge::sync_local();
                serde_json::json!({
                    "ok": true,
                    "settings": serde_json::from_str::<serde_json::Value>(&settings::redacted_json()).unwrap_or(serde_json::Value::Null),
                })
            }
            Err(e) => serde_json::json!({
                "ok": false,
                "error": settings::redact_text(&format!("{e:#}")),
            }),
        };
        JString::from_str(env, resp.to_string())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeClearKeys<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let resp = match settings::clear_keys() {
            Ok(_) => {
                let _ = quota_bridge::sync_local();
                serde_json::json!({"ok": true})
            }
            Err(e) => serde_json::json!({"ok": false, "error": settings::redact_text(&format!("{e:#}"))}),
        };
        JString::from_str(env, resp.to_string())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeClearKey<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    name: JString<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let key_name = jstr_opt(env, &name)?;
        let resp = match settings::clear_key(&key_name) {
            Ok(_) => {
                let _ = quota_bridge::sync_local();
                serde_json::json!({"ok": true})
            }
            Err(e) => serde_json::json!({"ok": false, "error": settings::redact_text(&format!("{e:#}"))}),
        };
        JString::from_str(env, resp.to_string())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeStartChatGptLogin<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    fresh: jboolean,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let resp = match account::start_login(fresh) {
            Ok(url) => serde_json::json!({"ok": true, "url": url}),
            Err(e) => serde_json::json!({"ok": false, "error": settings::redact_text(&e)}),
        };
        JString::from_str(env, resp.to_string())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeCancelChatGptLogin<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let st = account::cancel_login();
        JString::from_str(env, serde_json::to_string(&st).unwrap_or_else(|_| "{}".into()))
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeChatGptLogout<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let resp = match account::logout() {
            Ok(st) => serde_json::json!({"ok": true, "account": st}),
            Err(e) => serde_json::json!({"ok": false, "error": settings::redact_text(&e)}),
        };
        JString::from_str(env, resp.to_string())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeChatGptStatus<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        JString::from_str(env, account::status_json())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeQuotaStatus<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        JString::from_str(env, quota_bridge::status_json())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeCancelTranscribe<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let st = voice::cancel_transcribe();
        let json = serde_json::to_string(&st).unwrap_or_else(|_| "{}".into());
        JString::from_str(env, json)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeRetryTranscribe<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let st = voice::retry_transcribe();
        let json = serde_json::to_string(&st).unwrap_or_else(|_| "{}".into());
        JString::from_str(env, json)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativePlanAgentStep<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    task: JString<'caller>,
    step: jint,
    max_steps: jint,
    history_json: JString<'caller>,
    screen_w: jint,
    screen_h: jint,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let task_str = jstr_opt(env, &task)?;
        let hist_str = jstr_opt(env, &history_json)?;
        let resp = agent_loop::plan_step_blocking(
            &task_str,
            step.max(1) as u32,
            max_steps.max(1) as u32,
            &hist_str,
            screen_w.max(0) as u32,
            screen_h.max(0) as u32,
        );
        let json = serde_json::to_string(&resp).unwrap_or_else(|_| r#"{"ok":false,"error":"serialize failed"}"#.into());
        JString::from_str(env, json)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativePlanAgentStepExt<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    task: JString<'caller>,
    step: jint,
    max_steps: jint,
    history_json: JString<'caller>,
    screen_w: jint,
    screen_h: jint,
    ui_tree_text: JString<'caller>,
    meanwhile_note: JString<'caller>,
    prev_unmoved: jboolean,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let task_str = jstr_opt(env, &task)?;
        let hist_str = jstr_opt(env, &history_json)?;
        let tree_str = jstr_opt(env, &ui_tree_text)?;
        let note_str = jstr_opt(env, &meanwhile_note)?;
        let resp = agent_loop::plan_step_blocking_ext(
            &task_str,
            step.max(1) as u32,
            max_steps.max(1) as u32,
            &hist_str,
            screen_w.max(0) as u32,
            screen_h.max(0) as u32,
            &tree_str,
            &note_str,
            prev_unmoved,
        );
        let json = serde_json::to_string(&resp).unwrap_or_else(|_| r#"{"ok":false,"error":"serialize failed"}"#.into());
        JString::from_str(env, json)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeBeginAgentTask<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) {
    let outcome = unowned_env.with_env(|_env| -> Result<(), jni::errors::Error> {
        agent_loop::begin_new_task_session();
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeStartAgentStepExt<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    task: JString<'caller>,
    step: jint,
    max_steps: jint,
    history_json: JString<'caller>,
    screen_w: jint,
    screen_h: jint,
    ui_tree_text: JString<'caller>,
    meanwhile_note: JString<'caller>,
    prev_unmoved: jboolean,
) -> jlong {
    let outcome = unowned_env.with_env(|env| -> Result<jlong, jni::errors::Error> {
        let task_str = jstr_opt(env, &task)?;
        let hist_str = jstr_opt(env, &history_json)?;
        let tree_str = jstr_opt(env, &ui_tree_text)?;
        let note_str = jstr_opt(env, &meanwhile_note)?;
        let step_gen = agent_loop::start_step_async_ext(
            &task_str,
            step.max(1) as u32,
            max_steps.max(1) as u32,
            &hist_str,
            screen_w.max(0) as u32,
            screen_h.max(0) as u32,
            &tree_str,
            &note_str,
            prev_unmoved,
        );
        Ok(step_gen as jlong)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativePollAgentStepEvent<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    step_gen: jlong,
    timeout_ms: jlong,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let json = agent_loop::poll_step_event(step_gen.max(0) as u64, timeout_ms.clamp(0, 5000) as u64);
        JString::from_str(env, json)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeResetAgentSession<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) {
    let outcome = unowned_env.with_env(|_env| -> Result<(), jni::errors::Error> {
        agent_loop::reset_agent_session();
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeMarkActionStart<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) {
    let outcome = unowned_env.with_env(|_env| -> Result<(), jni::errors::Error> {
        agent_loop::mark_action_start();
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeWaitScreenSettle<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    first_ms: jlong,
    quiet_ms: jlong,
    max_ms: jlong,
) -> jboolean {
    let outcome = unowned_env.with_env(|_env| -> Result<jboolean, jni::errors::Error> {
        Ok(agent_loop::wait_screen_settle(
            first_ms.max(0) as u64,
            quiet_ms.max(0) as u64,
            max_ms.max(0) as u64,
        ))
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeWarmModelLine<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) {
    let outcome = unowned_env.with_env(|_env| -> Result<(), jni::errors::Error> {
        agent_loop::warm_ws_line();
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSnapshotPreActionFrame<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    tap_x: jint,
    tap_y: jint,
) -> jboolean {
    let outcome = unowned_env.with_env(|_env| -> Result<jboolean, jni::errors::Error> {
        let tx = (tap_x >= 0).then_some(tap_x);
        let ty = (tap_y >= 0).then_some(tap_y);
        Ok(agent_loop::snapshot_pre_action_frame(tx, ty))
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeCheckScreenChanged<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    tap_x: jint,
    tap_y: jint,
    radius_px: jint,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let tx = (tap_x >= 0).then_some(tap_x);
        let ty = (tap_y >= 0).then_some(tap_y);
        let diff = agent_loop::check_frame_changed(tx, ty, radius_px);
        let json = serde_json::to_string(&diff).unwrap_or_else(|_| "{}".into());
        JString::from_str(env, json)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeCancelAgentStep<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) {
    let outcome = unowned_env.with_env(|_env| -> Result<(), jni::errors::Error> {
        agent_loop::cancel_current_step();
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeCheckPhrases<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    utterance: JString<'caller>,
    added_len: jint,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let text = jstr_opt(env, &utterance)?;
        let json = agent_loop::check_phrases_json(&text, added_len.max(0) as usize);
        JString::from_str(env, json)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeRefreshQuota<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let snap = quota_bridge::refresh_async();
        JString::from_str(env, serde_json::to_string(&snap).unwrap_or_else(|_| "{}".into()))
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeDrainMiniCpmAudio<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    max_samples: jint,
) -> jni::objects::JFloatArray<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<jni::objects::JFloatArray<'caller>, jni::errors::Error> {
        let samples = voice::drain_minicpm_audio(max_samples.max(0) as usize);
        let arr = env.new_float_array(samples.len())?;
        if !samples.is_empty() {
            arr.set_region(env, 0, &samples)?;
        }
        Ok(arr)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeTakeMiniCpmInterruptFlag<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> jboolean {
    let outcome = unowned_env.with_env(|_env| -> Result<jboolean, jni::errors::Error> {
        Ok(voice::take_minicpm_interrupt())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativePollMiniCpmToolCall<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let s = voice::poll_minicpm_tool_call().unwrap_or_default();
        JString::from_str(env, s)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeSubmitMiniCpmToolResult<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    tool_call_id: JString<'caller>,
    content: JString<'caller>,
) -> jboolean {
    let outcome = unowned_env.with_env(|env| -> Result<jboolean, jni::errors::Error> {
        let id = jstr_opt(env, &tool_call_id)?;
        let body = jstr_opt(env, &content)?;
        Ok(voice::submit_minicpm_tool_result(&id, &body))
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativePushMiniCpmOmniFrameFromStore<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> jint {
    let outcome = unowned_env.with_env(|_env| -> Result<jint, jni::errors::Error> {
        Ok(voice::push_minicpm_omni_frame_from_store() as jint)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativePushMiniCpmVideoFrame<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    jpeg_b64: JString<'caller>,
) -> jboolean {
    let outcome = unowned_env.with_env(|env| -> Result<jboolean, jni::errors::Error> {
        let b64 = jstr_opt(env, &jpeg_b64)?;
        Ok(voice::submit_minicpm_video_frame(&b64))
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativePushMiniCpmStandaloneEvent<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    event_id: JString<'caller>,
    content: JString<'caller>,
) -> jboolean {
    let outcome = unowned_env.with_env(|env| -> Result<jboolean, jni::errors::Error> {
        let eid = jstr_opt(env, &event_id)?;
        let body = jstr_opt(env, &content)?;
        let eid_opt = (!eid.trim().is_empty()).then_some(eid.as_str());
        Ok(voice::submit_minicpm_standalone_event(eid_opt, &body))
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeEvaluateHybridTrigger<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    phase: JString<'caller>,
    confidence: jni::sys::jdouble,
    reason_hint: JString<'caller>,
    norm_x: jni::sys::jdouble,
    norm_y: jni::sys::jdouble,
    screen_changed: jboolean,
    region_changed: jboolean,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let p = jstr_opt(env, &phase)?;
        let hint = jstr_opt(env, &reason_hint)?;
        let s = voice::evaluate_hybrid_trigger_json(
            &p,
            confidence,
            &hint,
            norm_x,
            norm_y,
            screen_changed,
            region_changed,
        );
        JString::from_str(env, s)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativePlanHybridEscalation<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    task: JString<'caller>,
    step: jint,
    max_steps: jint,
    history_json: JString<'caller>,
    screen_w: jint,
    screen_h: jint,
    ui_tree_text: JString<'caller>,
    context_note: JString<'caller>,
    reason: JString<'caller>,
    hint_x: jint,
    hint_y: jint,
) -> JString<'caller> {
    let outcome = unowned_env.with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
        let task_str = jstr_opt(env, &task)?;
        let hist_str = jstr_opt(env, &history_json)?;
        let tree_str = jstr_opt(env, &ui_tree_text)?;
        let note_str = jstr_opt(env, &context_note)?;
        let reason_str = jstr_opt(env, &reason)?;
        let hx = (hint_x >= 0).then_some(hint_x);
        let hy = (hint_y >= 0).then_some(hint_y);
        let resp = agent_loop::plan_hybrid_escalation_blocking(
            &task_str,
            step.max(1) as u32,
            max_steps.max(1) as u32,
            &hist_str,
            screen_w.max(0) as u32,
            screen_h.max(0) as u32,
            &tree_str,
            &note_str,
            &reason_str,
            hx,
            hy,
        );
        voice::record_minicpm_escalation_ms(&reason_str, resp.ms);
        let json = serde_json::to_string(&resp)
            .unwrap_or_else(|_| r#"{"ok":false,"error":"serialize failed"}"#.into());
        JString::from_str(env, json)
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_ufomaker_sayhand_SayHandCore_nativeGetUploadDimensions<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    screen_w: jint,
    screen_h: jint,
    is_hybrid: jboolean,
) -> jlong {
    let outcome = unowned_env.with_env(|_env| -> Result<jlong, jni::errors::Error> {
        let max_edge = agent_loop::upload_max_height(is_hybrid);
        let (w, h) = agent_loop::compute_upload_dimensions(
            screen_w.max(0) as u32,
            screen_h.max(0) as u32,
            max_edge,
        );
        Ok(((w as jlong) << 32) | (h as jlong & 0xffff_ffff))
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}
