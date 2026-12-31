//! Android `InputSink` + screen/pointer/annotation JNI bridge (`com.ufomaker.sayhand.SayHandActionBridge`).
//! Lets the exact upstream `src/agent.rs` + `src/executor.rs` drive Android Accessibility gestures,
//! AppLauncher, PointerOverlay, AnnotationOverlay, and on-demand Accessibility screenshots.

use crate::input::{Button, InputSink};
use jni::objects::{Global, JClass, JString, JValue};
use jni::{Env, JavaVM, jni_sig, jni_str};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

struct ActionBridge {
    vm: JavaVM,
    cls: Global<JClass<'static>>,
}

unsafe impl Send for ActionBridge {}
unsafe impl Sync for ActionBridge {}

static BRIDGE: OnceLock<ActionBridge> = OnceLock::new();
static CURSOR: OnceLock<Mutex<(i32, i32)>> = OnceLock::new();
static INSTALLED_APPS: OnceLock<Mutex<String>> = OnceLock::new();

fn cursor_slot() -> &'static Mutex<(i32, i32)> {
    CURSOR.get_or_init(|| Mutex::new((0, 0)))
}

fn installed_apps_slot() -> &'static Mutex<String> {
    INSTALLED_APPS.get_or_init(|| Mutex::new(String::new()))
}

pub fn set_installed_apps(list: String) {
    if let Ok(mut g) = installed_apps_slot().lock() {
        *g = list;
    }
}

pub fn installed_apps() -> String {
    installed_apps_slot().lock().map(|g| g.clone()).unwrap_or_default()
}

pub fn init_bridge(env: &mut Env) -> anyhow::Result<()> {
    if BRIDGE.get().is_some() {
        return Ok(());
    }
    let vm = env.get_java_vm()?;
    let cls = env.find_class(jni_str!("com/ufomaker/sayhand/SayHandActionBridge"))?;
    let global = env.new_global_ref(cls)?;
    let _ = BRIDGE.set(ActionBridge { vm, cls: global });
    Ok(())
}

pub fn cursor() -> (i32, i32) {
    cursor_slot().lock().map(|g| *g).unwrap_or((0, 0))
}

fn scale_coords(x: i32, y: i32, frame_w: u32, frame_h: u32, screen_w: u32, screen_h: u32) -> (i32, i32) {
    if frame_w == 0 || frame_h == 0 || screen_w == 0 || screen_h == 0 {
        return (x, y);
    }
    if frame_w == screen_w && frame_h == screen_h {
        return (x, y);
    }
    let sx = (x as f64 * screen_w as f64 / frame_w as f64).round() as i32;
    let sy = (y as f64 * screen_h as f64 / frame_h as f64).round() as i32;
    (sx.clamp(0, screen_w as i32 - 1), sy.clamp(0, screen_h as i32 - 1))
}

fn scale_to_screen(x: i32, y: i32) -> (i32, i32) {
    let cs = crate::capture::stats();
    let di = crate::android::displays::get_primary();
    scale_coords(x, y, cs.last_w, cs.last_h, di.w, di.h)
}

fn call_bool(name: &'static str, sig: &'static str, args: &[JValue<'_>]) -> bool {
    let Some(b) = BRIDGE.get() else { return false };
    b.vm.attach_current_thread(|env| -> Result<bool, jni::errors::Error> {
        let name_c = std::ffi::CString::new(name).unwrap_or_default();
        let sig_c = std::ffi::CString::new(sig).unwrap_or_default();
        let m = env.call_static_method(
            &b.cls,
            unsafe { jni::strings::JNIStr::from_cstr_unchecked(&name_c) },
            jni::signature::RuntimeMethodSignature::from_str(sig).unwrap().method_signature(),
            args,
        );
        let _ = sig_c;
        match m {
            Ok(v) => v.z(),
            Err(_) => {
                env.exception_clear();
                Ok(false)
            }
        }
    })
    .unwrap_or(false)
}

pub fn request_a11y_screenshot() -> bool {
    call_bool("requestScreenshot", "()Z", &[])
}

pub fn foreground_id() -> u64 {
    let Some(b) = BRIDGE.get() else { return 0 };
    b.vm.attach_current_thread(|env| -> Result<i64, jni::errors::Error> {
        match env.call_static_method(&b.cls, jni_str!("foregroundId"), jni_sig!("()J"), &[]) {
            Ok(v) => v.j(),
            Err(_) => {
                env.exception_clear();
                Ok(0)
            }
        }
    })
    .unwrap_or(0) as u64
}

pub fn is_own_app_foreground() -> bool {
    call_bool("isOwnAppForeground", "()Z", &[])
}

pub fn pointer_move(x: i32, y: i32) {
    let (sx, sy) = scale_to_screen(x, y);
    let Some(b) = BRIDGE.get() else { return };
    let _ = b.vm.attach_current_thread(|env| -> Result<(), jni::errors::Error> {
        let _ = env.call_static_method(
            &b.cls,
            jni_str!("pointerMove"),
            jni_sig!("(II)V"),
            &[JValue::Int(sx), JValue::Int(sy)],
        );
        if env.exception_check() {
            env.exception_clear();
        }
        Ok(())
    });
}

pub fn pointer_press(x: i32, y: i32) {
    let (sx, sy) = scale_to_screen(x, y);
    let Some(b) = BRIDGE.get() else { return };
    let _ = b.vm.attach_current_thread(|env| -> Result<(), jni::errors::Error> {
        let _ = env.call_static_method(
            &b.cls,
            jni_str!("pointerPress"),
            jni_sig!("(II)V"),
            &[JValue::Int(sx), JValue::Int(sy)],
        );
        if env.exception_check() {
            env.exception_clear();
        }
        Ok(())
    });
}

pub fn pointer_hide() {
    let Some(b) = BRIDGE.get() else { return };
    let _ = b.vm.attach_current_thread(|env| -> Result<(), jni::errors::Error> {
        let _ = env.call_static_method(&b.cls, jni_str!("pointerHide"), jni_sig!("()V"), &[]);
        if env.exception_check() {
            env.exception_clear();
        }
        Ok(())
    });
}

pub fn annotate_json(json: &str) {
    let Some(b) = BRIDGE.get() else { return };
    let text = json.to_string();
    let _ = b.vm.attach_current_thread(|env| -> Result<(), jni::errors::Error> {
        let js: JString = env.new_string(&text)?;
        let _ = env.call_static_method(
            &b.cls,
            jni_str!("onAnnotate"),
            jni_sig!("(Ljava/lang/String;)V"),
            &[JValue::Object(&js)],
        );
        if env.exception_check() {
            env.exception_clear();
        }
        Ok(())
    });
}

fn call_str_bool(method: &'static str, text: &str) -> bool {
    let Some(b) = BRIDGE.get() else { return false };
    let owned = text.to_string();
    let method_c = std::ffi::CString::new(method).unwrap_or_default();
    b.vm.attach_current_thread(|env| -> Result<bool, jni::errors::Error> {
        let js = env.new_string(&owned)?;
        let m = env.call_static_method(
            &b.cls,
            unsafe { jni::strings::JNIStr::from_cstr_unchecked(&method_c) },
            jni_sig!("(Ljava/lang/String;)Z"),
            &[JValue::Object(&js)],
        );
        match m {
            Ok(v) => v.z(),
            Err(_) => {
                env.exception_clear();
                Ok(false)
            }
        }
    })
    .unwrap_or(false)
}

fn dispatch_tap(x: i32, y: i32, long_press: bool) -> bool {
    crate::ball::set_action_label(if long_press { "长按" } else { "点击" });
    let (sx, sy) = scale_to_screen(x, y);
    let Some(b) = BRIDGE.get() else { return false };
    b.vm.attach_current_thread(|env| -> Result<bool, jni::errors::Error> {
        let m = env.call_static_method(
            &b.cls,
            jni_str!("tap"),
            jni_sig!("(IIZ)Z"),
            &[JValue::Int(sx), JValue::Int(sy), JValue::Bool(long_press)],
        );
        match m {
            Ok(v) => v.z(),
            Err(_) => {
                env.exception_clear();
                Ok(false)
            }
        }
    })
    .unwrap_or(false)
}

fn dispatch_swipe(x0: i32, y0: i32, x1: i32, y1: i32, dur_ms: i32) -> bool {
    crate::ball::set_action_label("滑动");
    let (sx0, sy0) = scale_to_screen(x0, y0);
    let (sx1, sy1) = scale_to_screen(x1, y1);
    let Some(b) = BRIDGE.get() else { return false };
    b.vm.attach_current_thread(|env| -> Result<bool, jni::errors::Error> {
        let m = env.call_static_method(
            &b.cls,
            jni_str!("swipe"),
            jni_sig!("(IIIII)Z"),
            &[JValue::Int(sx0), JValue::Int(sy0), JValue::Int(sx1), JValue::Int(sy1), JValue::Int(dur_ms)],
        );
        match m {
            Ok(v) => v.z(),
            Err(_) => {
                env.exception_clear();
                Ok(false)
            }
        }
    })
    .unwrap_or(false)
}

fn dispatch_key(name: &str) -> bool {
    crate::ball::set_action_label(format!("按键 {name}"));
    call_str_bool("pressKey", name)
}

/// Real Android `InputSink` backing `src/executor.rs`.
pub struct AndroidInput {
    pos: (i32, i32),
    left_down: Option<((i32, i32), Instant)>,
    utf16_buf: Vec<u16>,
}

impl Default for AndroidInput {
    fn default() -> Self {
        Self {
            pos: cursor(),
            left_down: None,
            utf16_buf: Vec::new(),
        }
    }
}

impl AndroidInput {
    fn flush_text(&mut self) -> bool {
        if self.utf16_buf.is_empty() {
            return true;
        }
        crate::ball::set_action_label("输入");
        let s = String::from_utf16_lossy(&self.utf16_buf);
        self.utf16_buf.clear();
        call_str_bool("inputText", &s)
    }
}

fn scroll_swipe_segment(
    x: i32,
    y: i32,
    delta: i32,
    frame_w: u32,
    frame_h: u32,
) -> (i32, i32, i32, i32) {
    let fw = if frame_w > 0 { frame_w as i32 } else { 576 };
    let fh = if frame_h > 0 { frame_h as i32 } else { 1280 };
    let notches = delta.unsigned_abs().clamp(1, 10) as f64;
    let frac = (0.20 + 0.08 * (notches - 1.0)).min(0.56);
    let dist = (fh as f64 * frac).round() as i32;
    let min_x = (fw as f64 * 0.15).round() as i32;
    let max_x = (fw as f64 * 0.85).round() as i32;
    let min_y = (fh as f64 * 0.18).round() as i32;
    let max_y = (fh as f64 * 0.80).round() as i32;
    let sx = x.clamp(min_x, max_x.max(min_x));
    let safe_span = (max_y - min_y).max(1);
    let clamped_dist = dist.min(safe_span);
    let center = y.clamp(min_y + clamped_dist / 2, max_y - clamped_dist / 2);
    let y_high = (center - clamped_dist / 2).clamp(min_y, max_y);
    let y_low = (y_high + clamped_dist).clamp(min_y, max_y);
    if delta < 0 {
        // Scroll down (reveal content below): swipe finger UP.
        (sx, y_low, sx, y_high)
    } else {
        // Scroll up (reveal content above): swipe finger DOWN.
        (sx, y_high, sx, y_low)
    }
}

impl InputSink for AndroidInput {
    fn cursor(&self) -> (i32, i32) {
        self.pos
    }

    fn move_to(&mut self, x: i32, y: i32) -> bool {
        self.pos = (x, y);
        if let Ok(mut g) = cursor_slot().lock() {
            *g = (x, y);
        }
        pointer_move(x, y);
        true
    }

    fn button(&mut self, b: Button, down: bool) -> bool {
        self.flush_text();
        match (b, down) {
            (Button::Left, true) => {
                self.left_down = Some((self.pos, Instant::now()));
                true
            }
            (Button::Left, false) => {
                let Some((start, at)) = self.left_down.take() else {
                    return dispatch_tap(self.pos.0, self.pos.1, false);
                };
                let dx = self.pos.0 - start.0;
                let dy = self.pos.1 - start.1;
                if dx.abs() >= 24 || dy.abs() >= 24 {
                    let dur = at.elapsed().as_millis().clamp(180, 600) as i32;
                    dispatch_swipe(start.0, start.1, self.pos.0, self.pos.1, dur)
                } else {
                    let is_long = at.elapsed().as_millis() >= 450;
                    dispatch_tap(self.pos.0, self.pos.1, is_long)
                }
            }
            (Button::Right, false) => dispatch_tap(self.pos.0, self.pos.1, true),
            _ => true,
        }
    }

    fn key(&mut self, vk: u16, down: bool) -> bool {
        if !down {
            return true;
        }
        self.flush_text();
        match vk {
            0x0D => dispatch_key("enter"),
            0x08 => dispatch_key("backspace"),
            0x1B => dispatch_key("back"),
            0x5B | 0x5C => dispatch_key("home"),
            0x09 => dispatch_key("tab"),
            _ => true,
        }
    }

    fn unicode(&mut self, unit: u16) -> bool {
        self.utf16_buf.push(unit);
        // Flush on newline or when a complete non-high-surrogate BMP character arrives.
        let is_high_surrogate = (0xD800..=0xDBFF).contains(&unit);
        if !is_high_surrogate {
            return self.flush_text();
        }
        true
    }

    fn wheel(&mut self, delta: i32) -> bool {
        self.flush_text();
        crate::ball::set_action_label("滚动");
        let cs = crate::capture::stats();
        let (x0, y0, x1, y1) = scroll_swipe_segment(self.pos.0, self.pos.1, delta, cs.last_w, cs.last_h);
        dispatch_swipe(x0, y0, x1, y1, 340)
    }

    fn foreground(&self) -> u64 {
        foreground_id()
    }

    fn release_but(&mut self, _keys: &[u16], _button: Option<Button>) {
        self.flush_text();
        self.left_down = None;
    }

    fn is_front_app(&self, name: &str) -> bool {
        call_str_bool("isFrontApp", name)
    }

    fn open_app(&mut self, name: &str) -> Option<bool> {
        self.flush_text();
        crate::ball::set_action_label(format!("Open \"{name}\""));
        Some(call_str_bool("openApp", name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_coords_maps_portrait_frame_to_screen() {
        // 576x1280 frame -> 1200x2670 screen
        assert_eq!(scale_coords(288, 640, 576, 1280, 1200, 2670), (600, 1335));
        assert_eq!(scale_coords(0, 0, 576, 1280, 1200, 2670), (0, 0));
        assert_eq!(scale_coords(576, 1280, 576, 1280, 1200, 2670), (1199, 2669));
    }

    #[test]
    fn scale_coords_identity_and_zero_fallback() {
        assert_eq!(scale_coords(300, 700, 1200, 2670, 1200, 2670), (300, 700));
        assert_eq!(scale_coords(300, 700, 0, 1280, 1200, 2670), (300, 700));
        assert_eq!(scale_coords(300, 700, 576, 1280, 0, 2670), (300, 700));
    }

    #[test]
    fn scroll_swipe_stays_in_safe_zone_and_scales_with_notches() {
        let (x0, y0, x1, y1) = scroll_swipe_segment(10, 1260, -1, 576, 1280);
        assert_eq!(x0, x1);
        assert!(x0 >= 86 && x0 <= 490, "x={x0} must stay inside safe horizontal band");
        assert!(y0 > y1, "scroll down must swipe up (y0={y0} -> y1={y1})");
        assert!(y1 >= 230 && y0 <= 1024, "y segment ({y0}->{y1}) must avoid status/gesture bars");
        let d1 = y0 - y1;

        let (_, y0_3, _, y1_3) = scroll_swipe_segment(288, 640, -3, 576, 1280);
        let d3 = y0_3 - y1_3;
        assert!(d3 > d1, "notches=3 ({d3}) should scroll further than notches=1 ({d1})");
        assert!(d3 <= (1280.0 * 0.57) as i32, "single swipe ({d3}) must not overshoot multiple screens");

        let (_, uy0, _, uy1) = scroll_swipe_segment(288, 640, 2, 576, 1280);
        assert!(uy0 < uy1, "scroll up must swipe down (uy0={uy0} -> uy1={uy1})");
    }
}
