//! Bidirectional mapping between Windows virtual-key codes (`src/keys.rs`) and macOS `CGKeyCode`.
#![allow(dead_code)]

use crate::keys::{ALT, CTRL, ENTER, ESC, RIGHT_ALT, RIGHT_CTRL, SHIFT, TAB, WIN, modifier};

// Generic CGEventFlags masks.
pub const FLAG_SHIFT: u64 = 0x0002_0000;
pub const FLAG_CTRL: u64 = 0x0004_0000;
pub const FLAG_ALT: u64 = 0x0008_0000;
pub const FLAG_CMD: u64 = 0x0010_0000;

// IOKit device-dependent CGEventFlags masks.
pub const DEV_LCTRL: u64 = 0x0000_0001;
pub const DEV_LSHIFT: u64 = 0x0000_0002;
pub const DEV_RSHIFT: u64 = 0x0000_0004;
pub const DEV_LCMD: u64 = 0x0000_0008;
pub const DEV_RCMD: u64 = 0x0000_0010;
pub const DEV_LALT: u64 = 0x0000_0020;
pub const DEV_RALT: u64 = 0x0000_0040;
pub const DEV_RCTRL: u64 = 0x0000_2000;

// Virtual key codes for left/right modifiers used across SayHand.
const VK_LSHIFT: u16 = 0xA0;
const VK_RSHIFT: u16 = 0xA1;
const VK_LCTRL: u16 = 0xA2;
const VK_LALT: u16 = 0xA4;
const VK_RWIN: u16 = 0x5C;

/// Map a Windows VK code to its macOS ANSI `CGKeyCode`.
pub fn vk_to_macos(vk: u16) -> Option<u16> {
    Some(match vk {
        // Letters
        0x41 => 0x00, // A
        0x53 => 0x01, // S
        0x44 => 0x02, // D
        0x46 => 0x03, // F
        0x48 => 0x04, // H
        0x47 => 0x05, // G
        0x5A => 0x06, // Z
        0x58 => 0x07, // X
        0x43 => 0x08, // C
        0x56 => 0x09, // V
        0x42 => 0x0B, // B
        0x51 => 0x0C, // Q
        0x57 => 0x0D, // W
        0x45 => 0x0E, // E
        0x52 => 0x0F, // R
        0x59 => 0x10, // Y
        0x54 => 0x11, // T
        0x4F => 0x1F, // O
        0x55 => 0x20, // U
        0x49 => 0x22, // I
        0x50 => 0x23, // P
        0x4C => 0x25, // L
        0x4A => 0x26, // J
        0x4B => 0x28, // K
        0x4E => 0x2D, // N
        0x4D => 0x2E, // M

        // Digits
        0x31 => 0x12, // 1
        0x32 => 0x13, // 2
        0x33 => 0x14, // 3
        0x34 => 0x15, // 4
        0x36 => 0x16, // 6
        0x35 => 0x17, // 5
        0x39 => 0x19, // 9
        0x37 => 0x1A, // 7
        0x38 => 0x1C, // 8
        0x30 => 0x1D, // 0

        // Punctuation (US ANSI)
        0xBB => 0x18, // =
        0xBD => 0x1B, // -
        0xDD => 0x1E, // ]
        0xDB => 0x21, // [
        0xDE => 0x27, // '
        0xBA => 0x29, // ;
        0xDC => 0x2A, // \
        0xBC => 0x2B, // ,
        0xBF => 0x2C, // /
        0xBE => 0x2F, // .
        0xC0 => 0x32, // `

        // Control / navigation
        ENTER => 0x24, // Return
        TAB => 0x30,
        0x20 => 0x31, // Space
        0x08 => 0x33, // Backspace (Delete)
        ESC => 0x35,
        0x2E => 0x75, // Forward Delete
        0x24 => 0x73, // Home
        0x23 => 0x77, // End
        0x21 => 0x74, // Page Up
        0x22 => 0x79, // Page Down
        0x25 => 0x7B, // Left
        0x27 => 0x7C, // Right
        0x28 => 0x7D, // Down
        0x26 => 0x7E, // Up
        0x2D => 0x72, // Insert (Help key)

        // Modifiers
        WIN => 0x37,        // Left Command
        VK_RWIN => 0x36,    // Right Command
        SHIFT | VK_LSHIFT => 0x38, // Left Shift
        VK_RSHIFT => 0x3C,  // Right Shift
        ALT | VK_LALT => 0x3A,     // Left Option
        RIGHT_ALT => 0x3D,  // Right Option
        CTRL | VK_LCTRL => 0x3B,   // Left Control
        RIGHT_CTRL => 0x3E, // Right Control

        // Function keys F1-F20
        0x70 => 0x7A, // F1
        0x71 => 0x78, // F2
        0x72 => 0x63, // F3
        0x73 => 0x76, // F4
        0x74 => 0x60, // F5
        0x75 => 0x61, // F6
        0x76 => 0x62, // F7
        0x77 => 0x64, // F8
        0x78 => 0x65, // F9
        0x79 => 0x6D, // F10
        0x7A => 0x67, // F11
        0x7B => 0x6F, // F12
        0x7C => 0x69, // F13
        0x7D => 0x6B, // F14
        0x7E => 0x71, // F15
        0x7F => 0x6A, // F16
        0x80 => 0x40, // F17
        0x81 => 0x4F, // F18
        0x82 => 0x50, // F19
        0x83 => 0x5A, // F20

        // Volume keys (matched by input_hook VOLUME range 0xAD..=0xB7)
        0xAD => 0x4A, // Mute
        0xAE => 0x49, // Volume Down
        0xAF => 0x48, // Volume Up

        _ => return None,
    })
}

/// Map a macOS `CGKeyCode` back to a Windows VK code used by `input_hook::Core`.
pub fn macos_to_vk(kc: u16) -> Option<u16> {
    Some(match kc {
        // Letters
        0x00 => 0x41,
        0x01 => 0x53,
        0x02 => 0x44,
        0x03 => 0x46,
        0x04 => 0x48,
        0x05 => 0x47,
        0x06 => 0x5A,
        0x07 => 0x58,
        0x08 => 0x43,
        0x09 => 0x56,
        0x0B => 0x42,
        0x0C => 0x51,
        0x0D => 0x57,
        0x0E => 0x45,
        0x0F => 0x52,
        0x10 => 0x59,
        0x11 => 0x54,
        0x1F => 0x4F,
        0x20 => 0x55,
        0x22 => 0x49,
        0x23 => 0x50,
        0x25 => 0x4C,
        0x26 => 0x4A,
        0x28 => 0x4B,
        0x2D => 0x4E,
        0x2E => 0x4D,

        // Digits
        0x12 => 0x31,
        0x13 => 0x32,
        0x14 => 0x33,
        0x15 => 0x34,
        0x16 => 0x36,
        0x17 => 0x35,
        0x19 => 0x39,
        0x1A => 0x37,
        0x1C => 0x38,
        0x1D => 0x30,

        // Punctuation
        0x18 => 0xBB,
        0x1B => 0xBD,
        0x1E => 0xDD,
        0x21 => 0xDB,
        0x27 => 0xDE,
        0x29 => 0xBA,
        0x2A => 0xDC,
        0x2B => 0xBC,
        0x2C => 0xBF,
        0x2F => 0xBE,
        0x32 => 0xC0,

        // Control / navigation
        0x24 | 0x4C => ENTER, // Return & Numpad Enter
        0x30 => TAB,
        0x31 => 0x20,
        0x33 => 0x08,
        0x35 => ESC,
        0x75 => 0x2E,
        0x73 => 0x24,
        0x77 => 0x23,
        0x74 => 0x21,
        0x79 => 0x22,
        0x7B => 0x25,
        0x7C => 0x27,
        0x7D => 0x28,
        0x7E => 0x26,
        0x72 => 0x2D,

        // Modifiers (distinguish left/right for push-to-talk keys)
        0x37 => WIN,
        0x36 => VK_RWIN,
        0x38 => VK_LSHIFT,
        0x3C => VK_RSHIFT,
        0x3A => VK_LALT,
        0x3D => RIGHT_ALT,
        0x3B => VK_LCTRL,
        0x3E => RIGHT_CTRL,

        // Function keys F1-F20
        0x7A => 0x70,
        0x78 => 0x71,
        0x63 => 0x72,
        0x76 => 0x73,
        0x60 => 0x74,
        0x61 => 0x75,
        0x62 => 0x76,
        0x64 => 0x77,
        0x65 => 0x78,
        0x6D => 0x79,
        0x67 => 0x7A,
        0x6F => 0x7B,
        0x69 => 0x7C,
        0x6B => 0x7D,
        0x71 => 0x7E,
        0x6A => 0x7F,
        0x40 => 0x80,
        0x4F => 0x81,
        0x50 => 0x82,
        0x5A => 0x83,

        // Volume
        0x4A => 0xAD,
        0x49 => 0xAE,
        0x48 => 0xAF,

        _ => return None,
    })
}

pub fn is_modifier_vk(vk: u16) -> bool {
    modifier(vk) != 0
}

/// Convert `CGEventFlags` into SayHand's modifier bitmask (1=ctrl, 2=alt, 4=shift, 8=win/cmd).
pub fn flags_to_held(flags: u64) -> u8 {
    let mut m = 0u8;
    if flags & FLAG_CTRL != 0 {
        m |= 1;
    }
    if flags & FLAG_ALT != 0 {
        m |= 2;
    }
    if flags & FLAG_SHIFT != 0 {
        m |= 4;
    }
    if flags & FLAG_CMD != 0 {
        m |= 8;
    }
    m
}

/// Convert a slice of currently held VK codes into `CGEventFlags` (generic + device-specific bits).
pub fn held_vks_to_flags(held: &[u16]) -> u64 {
    let mut f = 0u64;
    for &vk in held {
        f |= vk_to_flag_bits(vk);
    }
    f
}

pub fn vk_to_flag_bits(vk: u16) -> u64 {
    match vk {
        CTRL | VK_LCTRL => FLAG_CTRL | DEV_LCTRL,
        RIGHT_CTRL => FLAG_CTRL | DEV_RCTRL,
        ALT | VK_LALT => FLAG_ALT | DEV_LALT,
        RIGHT_ALT => FLAG_ALT | DEV_RALT,
        SHIFT | VK_LSHIFT => FLAG_SHIFT | DEV_LSHIFT,
        VK_RSHIFT => FLAG_SHIFT | DEV_RSHIFT,
        WIN => FLAG_CMD | DEV_LCMD,
        VK_RWIN => FLAG_CMD | DEV_RCMD,
        _ => 0,
    }
}

/// Determine whether a modifier key is currently down from a `kCGEventFlagsChanged` event's flags.
pub fn modifier_is_down(vk: u16, flags: u64) -> bool {
    let any_dev_ctrl = flags & (DEV_LCTRL | DEV_RCTRL) != 0;
    let any_dev_alt = flags & (DEV_LALT | DEV_RALT) != 0;
    let any_dev_shift = flags & (DEV_LSHIFT | DEV_RSHIFT) != 0;
    let any_dev_cmd = flags & (DEV_LCMD | DEV_RCMD) != 0;
    match vk {
        VK_LCTRL | CTRL if any_dev_ctrl => flags & DEV_LCTRL != 0,
        RIGHT_CTRL if any_dev_ctrl => flags & DEV_RCTRL != 0,
        VK_LCTRL | RIGHT_CTRL | CTRL => flags & FLAG_CTRL != 0,

        VK_LALT | ALT if any_dev_alt => flags & DEV_LALT != 0,
        RIGHT_ALT if any_dev_alt => flags & DEV_RALT != 0,
        VK_LALT | RIGHT_ALT | ALT => flags & FLAG_ALT != 0,

        VK_LSHIFT | SHIFT if any_dev_shift => flags & DEV_LSHIFT != 0,
        VK_RSHIFT if any_dev_shift => flags & DEV_RSHIFT != 0,
        VK_LSHIFT | VK_RSHIFT | SHIFT => flags & FLAG_SHIFT != 0,

        WIN if any_dev_cmd => flags & DEV_LCMD != 0,
        VK_RWIN if any_dev_cmd => flags & DEV_RCMD != 0,
        WIN | VK_RWIN => flags & FLAG_CMD != 0,

        _ => false,
    }
}

/// Return the `CGEventFlags` state *before* a modifier transition occurred.
/// On macOS, `kCGEventFlagsChanged` reports flags *after* the key changed, whereas
/// `input_hook::Core::key` expects the pre-transition modifier state (matching Windows `WH_KEYBOARD_LL`).
pub fn flags_before_modifier(vk: u16, down: bool, flags: u64) -> u64 {
    if !down {
        return flags;
    }
    let (dev, sibling, generic) = match vk {
        VK_LCTRL | CTRL => (DEV_LCTRL, DEV_RCTRL, FLAG_CTRL),
        RIGHT_CTRL => (DEV_RCTRL, DEV_LCTRL, FLAG_CTRL),
        VK_LALT | ALT => (DEV_LALT, DEV_RALT, FLAG_ALT),
        RIGHT_ALT => (DEV_RALT, DEV_LALT, FLAG_ALT),
        VK_LSHIFT | SHIFT => (DEV_LSHIFT, DEV_RSHIFT, FLAG_SHIFT),
        VK_RSHIFT => (DEV_RSHIFT, DEV_LSHIFT, FLAG_SHIFT),
        WIN => (DEV_LCMD, DEV_RCMD, FLAG_CMD),
        VK_RWIN => (DEV_RCMD, DEV_LCMD, FLAG_CMD),
        _ => return flags,
    };
    let mut out = flags & !dev;
    if out & sibling == 0 {
        out &= !generic;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotate::Watch;
    use crate::input_hook::{Core, GuardEv};
    use crate::keys::{Combo, Hold, to_hold};
    use std::time::Instant;

    #[test]
    fn roundtrip_covers_common_keys() {
        let mut vks: Vec<u16> = (0x41..=0x5A).chain(0x30..=0x39).collect();
        vks.extend([
            0xBB, 0xBD, 0xBC, 0xBE, 0xBF, 0xBA, 0xC0, 0xDB, 0xDC, 0xDD, 0xDE,
            ENTER, TAB, 0x20, 0x08, ESC, 0x2E, 0x24, 0x23, 0x21, 0x22,
            0x25, 0x26, 0x27, 0x28, 0x2D,
            0xAD, 0xAE, 0xAF,
        ]);
        vks.extend(0x70..=0x83); // F1..=F20
        for vk in vks {
            let kc = vk_to_macos(vk).unwrap_or_else(|| panic!("missing vk_to_macos for {vk:#x}"));
            let back = macos_to_vk(kc).unwrap_or_else(|| panic!("missing macos_to_vk for {kc:#x}"));
            assert_eq!(back, vk, "roundtrip mismatch for vk {vk:#x} via kc {kc:#x}");
        }
    }

    #[test]
    fn modifier_roundtrip_and_flags() {
        let mods = [
            (WIN, FLAG_CMD | DEV_LCMD, 8),
            (VK_RWIN, FLAG_CMD | DEV_RCMD, 8),
            (VK_LSHIFT, FLAG_SHIFT | DEV_LSHIFT, 4),
            (VK_RSHIFT, FLAG_SHIFT | DEV_RSHIFT, 4),
            (VK_LALT, FLAG_ALT | DEV_LALT, 2),
            (RIGHT_ALT, FLAG_ALT | DEV_RALT, 2),
            (VK_LCTRL, FLAG_CTRL | DEV_LCTRL, 1),
            (RIGHT_CTRL, FLAG_CTRL | DEV_RCTRL, 1),
        ];
        for (vk, flags, bit) in mods {
            let kc = vk_to_macos(vk).unwrap();
            assert_eq!(macos_to_vk(kc), Some(vk));
            assert_eq!(held_vks_to_flags(&[vk]), flags);
            assert_eq!(flags_to_held(flags), bit);
            assert!(modifier_is_down(vk, flags));
            assert!(!modifier_is_down(vk, 0));
        }
        // Distinguish left vs right when both device masks exist.
        assert!(modifier_is_down(RIGHT_ALT, FLAG_ALT | DEV_RALT));
        assert!(!modifier_is_down(VK_LALT, FLAG_ALT | DEV_RALT));
    }

    #[test]
    fn flags_changed_hotkeys_work_with_core() {
        let now = Instant::now();
        let make = |talk: Option<Hold>| {
            Core::new(
                Combo::parse("ctrl+alt+shift+f9").unwrap(),
                Combo::parse("ctrl+alt+shift+enter").unwrap(),
                Default::default(),
                Watch::default(),
                Default::default(),
            )
            .talking_with(talk)
        };

        // 1. Right Option alone triggers Talk(true) / Talk(false) and is swallowed.
        let mut core = make(to_hold("right_option"));
        let down_flags = FLAG_ALT | DEV_RALT;
        let held_down = flags_to_held(flags_before_modifier(RIGHT_ALT, true, down_flags));
        assert_eq!(held_down, 0);
        assert_eq!(core.press((RIGHT_ALT, 0), true, false, held_down, now), (vec![GuardEv::Talk(true)], true, vec![]));
        assert_eq!(core.press((RIGHT_ALT, 0), false, false, flags_to_held(0), now), (vec![GuardEv::Talk(false)], true, vec![]));

        // 2. Shift + Right Option is NOT Talk (treated as foreground shortcut / Takeover).
        let mut core = make(to_hold("right_option"));
        let shift_ralt = FLAG_SHIFT | DEV_LSHIFT | FLAG_ALT | DEV_RALT;
        let held = flags_to_held(flags_before_modifier(RIGHT_ALT, true, shift_ralt));
        assert_eq!(held, 4);
        assert_eq!(core.press((RIGHT_ALT, 0), true, false, held, now).0, vec![GuardEv::Takeover(crate::input_hook::Touch::Key, None)]);

        // 3. Left Option + Right Option is NOT Talk (treated as foreground shortcut / Takeover).
        let mut core = make(to_hold("right_option"));
        let both_alt = FLAG_ALT | DEV_LALT | DEV_RALT;
        let held = flags_to_held(flags_before_modifier(RIGHT_ALT, true, both_alt));
        assert_eq!(held, 2);
        assert_eq!(core.press((RIGHT_ALT, 0), true, false, held, now).0, vec![GuardEv::Takeover(crate::input_hook::Touch::Key, None)]);

        // 4. Ctrl + Option chord triggers Talk(true) on second key and Talk(false) on release.
        let mut core = make(to_hold("ctrl+option"));
        let c_held = flags_to_held(flags_before_modifier(VK_LCTRL, true, FLAG_CTRL | DEV_LCTRL));
        assert_eq!(core.press((VK_LCTRL, 0), true, false, c_held, now).0, vec![]);
        let ca_flags = FLAG_CTRL | DEV_LCTRL | FLAG_ALT | DEV_LALT;
        let ca_held = flags_to_held(flags_before_modifier(VK_LALT, true, ca_flags));
        assert_eq!(ca_held, 1);
        assert_eq!(core.press((VK_LALT, 0), true, false, ca_held, now).0, vec![GuardEv::Talk(true)]);
        assert_eq!(core.press((VK_LALT, 0), false, false, flags_to_held(FLAG_CTRL | DEV_LCTRL), now).0, vec![GuardEv::Talk(false)]);

        // 5. F8 push-to-talk works cleanly.
        let mut core = make(to_hold("f8"));
        assert_eq!(core.press((0x77, 0), true, false, 0, now), (vec![GuardEv::Talk(true)], true, vec![]));
        assert_eq!(core.press((0x77, 0), false, false, 0, now), (vec![GuardEv::Talk(false)], true, vec![]));
    }
}
