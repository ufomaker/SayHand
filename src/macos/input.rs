//! macOS `CGEvent` mouse and keyboard injection backend for `src/input.rs`.

use crate::input::Button;
use crate::macos::{bridge, displays, keys, permissions, start_menu};
use std::process::Command;
use std::time::{Duration, Instant};

/// Tag stamped into `kCGEventSourceUserData` on executor-injected events so `CGEventTap` ignores them.
pub const TAG_EXECUTOR: i64 = 0x5341_5948_4558_4543; // "SAYHEXEC"
/// Tag stamped into `kCGEventSourceUserData` on events replayed in the user's name (`tell`).
pub const TAG_USERS: i64 = 0x5341_5948_5553_4552; // "SAYHUSER"

const MULTI_CLICK_WINDOW: Duration = Duration::from_millis(500);
const MULTI_CLICK_DIST: i32 = 5;

#[derive(Default)]
pub struct MacInput {
    held: Vec<u16>,
    buttons: Vec<Button>,
    pending_surrogate: Option<u16>,
    last_click: Option<(Button, (i32, i32), Instant, i64)>,
}

impl MacInput {
    fn btn_code(b: Button) -> i32 {
        match b {
            Button::Left => 0,
            Button::Right => 1,
            Button::Middle => 2,
        }
    }

    pub fn cursor(&self) -> (i32, i32) {
        bridge::cursor_pos()
    }

    pub fn move_to(&mut self, x: i32, y: i32) -> bool {
        if !permissions::is_accessibility_trusted() {
            return false;
        }
        let dragged_btn = self.buttons.last().copied().map_or(-1, Self::btn_code);
        let flags = keys::held_vks_to_flags(&self.held);
        if !unsafe { bridge::sh_post_mouse_move(x, y, dragged_btn, flags, TAG_EXECUTOR) } {
            return false;
        }
        let t = Instant::now();
        while t.elapsed() <= Duration::from_millis(25) {
            let (cx, cy) = bridge::cursor_pos();
            if (cx - x).abs() <= 1 && (cy - y).abs() <= 1 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        // Accept small clamping at display edges or mixed-DPI seams once posted.
        let (cx, cy) = bridge::cursor_pos();
        (cx - x).abs() <= 2 && (cy - y).abs() <= 2
    }

    pub fn button(&mut self, b: Button, down: bool) -> bool {
        if !permissions::is_accessibility_trusted() {
            return false;
        }
        self.buttons.retain(|&h| h != b);
        if down {
            self.buttons.push(b);
        }
        let pos = bridge::cursor_pos();
        let now = Instant::now();
        let click_state = if down {
            let next = match self.last_click {
                Some((lb, lp, lt, count))
                    if lb == b
                        && now.saturating_duration_since(lt) <= MULTI_CLICK_WINDOW
                        && (lp.0 - pos.0).abs() <= MULTI_CLICK_DIST
                        && (lp.1 - pos.1).abs() <= MULTI_CLICK_DIST =>
                {
                    (count % 3) + 1
                }
                _ => 1,
            };
            self.last_click = Some((b, pos, now, next));
            next
        } else {
            self.last_click.filter(|(lb, _, _, _)| *lb == b).map_or(1, |(_, _, _, c)| c)
        };
        let flags = keys::held_vks_to_flags(&self.held);
        unsafe { bridge::sh_post_mouse_button(pos.0, pos.1, Self::btn_code(b), down, click_state, flags, TAG_EXECUTOR) }
    }

    pub fn key(&mut self, vk: u16, down: bool) -> bool {
        if !permissions::is_accessibility_trusted() {
            return false;
        }
        let Some(kc) = keys::vk_to_macos(vk) else {
            return false;
        };
        self.held.retain(|&h| h != vk);
        if down {
            self.held.push(vk);
        }
        let is_mod = keys::is_modifier_vk(vk);
        let flags = keys::held_vks_to_flags(&self.held);
        unsafe { bridge::sh_post_key(kc, down, is_mod, flags, TAG_EXECUTOR) }
    }

    pub fn unicode(&mut self, unit: u16) -> bool {
        if !permissions::is_accessibility_trusted() {
            return false;
        }
        // Combine UTF-16 surrogate pairs so emoji/CJK Ext-B stay intact.
        if (0xD800..=0xDBFF).contains(&unit) {
            self.pending_surrogate = Some(unit);
            return true;
        }
        let units: Vec<u16> = if (0xDC00..=0xDFFF).contains(&unit) {
            if let Some(hi) = self.pending_surrogate.take() {
                vec![hi, unit]
            } else {
                vec![unit]
            }
        } else {
            self.pending_surrogate = None;
            vec![unit]
        };
        unsafe { bridge::sh_post_unicode(units.as_ptr(), units.len(), TAG_EXECUTOR) }
    }

    pub fn wheel(&mut self, delta: i32) -> bool {
        if !permissions::is_accessibility_trusted() {
            return false;
        }
        let lines = match delta {
            0 => 0,
            d => {
                let scaled = (d as f64 / 40.0).round() as i32;
                if scaled == 0 { d.signum() } else { scaled }
            }
        };
        unsafe { bridge::sh_post_wheel(lines, TAG_EXECUTOR) }
    }

    pub fn foreground(&self) -> u64 {
        displays::front_id()
    }

    pub fn out_of_reach(&self) -> bool {
        !permissions::is_accessibility_trusted()
    }

    pub fn modifiers_held(&self) -> bool {
        let physical = keys::flags_to_held(unsafe { bridge::sh_current_flags() });
        let ours = keys::flags_to_held(keys::held_vks_to_flags(&self.held));
        (physical & !ours) != 0
    }

    pub fn buttons_held(&self) -> bool {
        let physical = unsafe { bridge::sh_current_buttons() };
        let mut ours = 0u32;
        for b in &self.buttons {
            ours |= match b {
                Button::Left => 1,
                Button::Right => 2,
                Button::Middle => 4,
            };
        }
        (physical & !ours) != 0
    }

    pub fn start_menu_open(&self) -> bool {
        displays::spotlight_open()
    }

    pub fn release_but(&mut self, keep_keys: &[u16], keep_button: Option<Button>) {
        self.pending_surrogate = None;
        for k in self.held.clone().into_iter().rev().filter(|k| !keep_keys.contains(k)) {
            self.key(k, false);
        }
        for b in self.buttons.clone().into_iter().filter(|b| keep_button != Some(*b)) {
            self.button(b, false);
        }
    }

    pub fn is_front_app(&self, name: &str) -> bool {
        let target = start_menu::resolve_app(name)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| name.trim().to_string());
        if let Ok(c) = std::ffi::CString::new(target) {
            unsafe { bridge::sh_is_app_frontmost(c.as_ptr()) }
        } else {
            false
        }
    }

    pub fn open_app(&mut self, name: &str) -> Option<bool> {
        let target = start_menu::resolve_app(name)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| name.trim().to_string());
        if target.is_empty() {
            return Some(false);
        }
        let ok = Command::new("open").arg("-a").arg(&target).status().is_ok_and(|s| s.success());
        if ok && let Ok(c) = std::ffi::CString::new(target) {
            let t0 = Instant::now();
            while t0.elapsed() < Duration::from_secs(3) {
                if unsafe { bridge::sh_is_app_frontmost(c.as_ptr()) } {
                    break;
                }
                std::thread::sleep(Duration::from_millis(30));
            }
        }
        Some(ok)
    }
}

pub fn tell(seq: &[(u16, bool)]) -> bool {
    if !permissions::is_accessibility_trusted() {
        return false;
    }
    let mut held: Vec<u16> = vec![];
    for &(vk, down) in seq {
        // `chord::NOTHING` (0xE8) has no menu-trigger side effect on macOS.
        if vk == crate::chord::NOTHING {
            continue;
        }
        let Some(kc) = keys::vk_to_macos(vk) else {
            return false;
        };
        held.retain(|&h| h != vk);
        if down {
            held.push(vk);
        }
        let flags = keys::held_vks_to_flags(&held);
        if !unsafe { bridge::sh_post_key(kc, down, keys::is_modifier_vk(vk), flags, TAG_USERS) } {
            return false;
        }
    }
    true
}

pub fn real_pointer() -> ((i32, i32), Vec<&'static str>) {
    let pos = bridge::cursor_pos();
    let btns = unsafe { bridge::sh_current_buttons() };
    let mods = keys::flags_to_held(unsafe { bridge::sh_current_flags() });
    let mut held = vec![];
    if btns & 1 != 0 {
        held.push("the left mouse button");
    }
    if btns & 2 != 0 {
        held.push("the right mouse button");
    }
    if btns & 4 != 0 {
        held.push("the middle mouse button");
    }
    if mods & 1 != 0 {
        held.push("ctrl");
    }
    if mods & 2 != 0 {
        held.push("alt");
    }
    if mods & 4 != 0 {
        held.push("shift");
    }
    if mods & 8 != 0 {
        held.push("cmd");
    }
    (pos, held)
}

/// Whether a real mouse button is held, other than those in `but`.
pub fn real_buttons_held(but: &[Button]) -> bool {
    let btns = unsafe { bridge::sh_current_buttons() };
    [(Button::Left, 1u32), (Button::Right, 2), (Button::Middle, 4)]
        .iter()
        .any(|(b, mask)| !but.contains(b) && (btns & mask) != 0)
}

pub fn real_untouched() -> Duration {
    let s = unsafe { bridge::sh_seconds_since_last_input() };
    if s.is_finite() && s > 0.0 {
        Duration::from_secs_f64(s)
    } else {
        Duration::ZERO
    }
}

pub fn real_foreground() -> u64 {
    displays::front_id()
}

pub fn real_front_title() -> String {
    displays::front_title()
}

pub fn real_start_menu_open() -> bool {
    displays::spotlight_open()
}
