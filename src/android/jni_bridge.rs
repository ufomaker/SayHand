//! JNI entrypoints for `com.ufomaker.sayhand.SayHandCore`.

use crate::android::{displays, permissions, self_check};
use crate::capture;
use jni::EnvUnowned;
use jni::objects::{JByteBuffer, JClass, JString};
use jni::sys::{jboolean, jint, jlong};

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
        let dir = files_dir.to_string();
        self_check::set_files_dir(dir);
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
    _unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    w: jint,
    h: jint,
    dpi: jint,
) {
    if w > 0 && h > 0 {
        displays::set_primary(w as u32, h as u32, dpi.max(0) as u32);
    }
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
    let _ = unowned_env.with_env(|_env| -> Result<(), jni::errors::Error> {
        let acc = accessibility.to_string();
        let mp = media_projection.to_string();
        let ov = overlay.to_string();
        capture::set_capturing(capturing);
        permissions::update_a1_status(acc, mp, ov, ball_running, capturing);
        Ok(())
    });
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
