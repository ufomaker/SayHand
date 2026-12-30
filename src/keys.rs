//! Key names <-> virtual-key codes, and combinations such as "ctrl+shift+s".
use crate::ui::t;
use anyhow::{Result, bail};

pub const SHIFT: u16 = 0x10;
pub const CTRL: u16 = 0x11;
pub const ALT: u16 = 0x12;
pub const WIN: u16 = 0x5B;
pub const ESC: u16 = 0x1B;
pub const ENTER: u16 = 0x0D;
pub const TAB: u16 = 0x09;

pub fn vk(name: &str) -> Option<u16> {
    Some(match name {
        "ctrl" | "control" => CTRL,
        "alt" | "option" | "opt" => ALT,
        "shift" => SHIFT,
        "win" | "windows" | "super" | "meta" | "cmd" => WIN,
        "enter" | "return" => ENTER,
        "esc" | "escape" => ESC,
        "tab" => TAB,
        "space" | "spacebar" => 0x20,
        "backspace" => 0x08,
        "delete" | "del" => 0x2E,
        "insert" | "ins" => 0x2D,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" | "page_up" | "pgup" => 0x21,
        "pagedown" | "page_down" | "pgdn" => 0x22,
        "left" | "arrowleft" => 0x25,
        "up" | "arrowup" => 0x26,
        "right" | "arrowright" => 0x27,
        "down" | "arrowdown" => 0x28,
        "printscreen" | "prtsc" => 0x2C,
        "apps" | "menu" | "contextmenu" => 0x5D,
        "pause" | "break" => 0x13,
        "scrolllock" | "scroll_lock" => 0x91,
        "plus" | "=" => 0xBB,
        "minus" | "-" => 0xBD,
        "," => 0xBC,
        "." => 0xBE,
        "/" => 0xBF,
        ";" => 0xBA,
        "`" => 0xC0,
        "[" => 0xDB,
        "\\" => 0xDC,
        "]" => 0xDD,
        "'" => 0xDE,
        // the one of the number pad: it is the same on every keyboard, and needs no shift
        "*" | "multiply" => 0x6A,
        _ => {
            let b = name.as_bytes();
            match b {
                [c] if c.is_ascii_alphanumeric() => c.to_ascii_uppercase() as u16,
                [b'f', rest @ ..] => match std::str::from_utf8(rest).ok()?.parse::<u16>().ok()? {
                    n @ 1..=24 => 0x70 + n - 1,
                    _ => return None,
                },
                _ => return None,
            }
        }
    })
}

pub const RIGHT_CTRL: u16 = 0xA3;
pub const RIGHT_ALT: u16 = 0xA5;
/// The two buttons at the side of a mouse, as Windows counts them among the keys.
pub const MOUSE4: u16 = 0x05;
pub const MOUSE5: u16 = 0x06;

/// Keys nobody needs for writing: one of them alone may be ours. A left Ctrl or Alt is the beginning of too many shortcuts.
pub fn spare(vk: u16) -> bool {
    matches!(vk, 0x70..=0x87 | 0x21..=0x24 | 0x2C..=0x2D | 0x5D | 0x13 | 0x91 | RIGHT_CTRL | RIGHT_ALT | MOUSE4 | MOUSE5)
}

/// What is held to talk.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hold {
    Key(u16),
    /// Two or more modifiers together, and no other key: see `chord`.
    Mods(u8),
}

/// The key that is held to talk. Its name stands for this one key only: "ctrl" is any of the two in a combination, "right_ctrl" is not.
pub fn to_hold(name: &str) -> Option<Hold> {
    if name.contains('+') {
        let all = name.split('+').map(|k| vk(&k.trim().to_lowercase()).map(modifier).filter(|&m| m != 0)).try_fold(0, |all, m| Some(all | m?))?;
        return (all.count_ones() > 1).then_some(Hold::Mods(all));
    }
    let name = name.trim().to_lowercase().replace([' ', '-'], "_");
    let k = match name.as_str() {
        "right_ctrl" | "rctrl" | "right_control" => RIGHT_CTRL,
        "right_alt" | "ralt" | "altgr" | "right_option" | "roption" | "right_opt" => RIGHT_ALT,
        "mouse4" | "mouse_4" => MOUSE4,
        "mouse5" | "mouse_5" => MOUSE5,
        n => vk(n)?,
    };
    spare(k).then_some(Hold::Key(k))
}

/// How the settings call a key that was pressed, if it may be held to talk. `mods`: the modifiers that were down together with it, or alone.
pub fn name_of(vk: u16, mods: u8) -> Option<String> {
    if modifier(vk) != 0 && mods.count_ones() > 1 {
        let all = [(1, "ctrl"), (2, "alt"), (4, "shift"), (8, "win")];
        return Some(all.iter().filter(|(b, _)| mods & b != 0).map(|(_, n)| *n).collect::<Vec<_>>().join("+"));
    }
    if modifier(vk) == 0 && mods != 0 || !spare(vk) {
        return None;
    }
    Some(match vk {
        RIGHT_CTRL => "right_ctrl".into(),
        RIGHT_ALT => "right_alt".into(),
        MOUSE4 => "mouse4".into(),
        MOUSE5 => "mouse5".into(),
        0x70..=0x87 => format!("f{}", vk - 0x6F),
        _ => ["insert", "home", "end", "pageup", "pagedown", "pause", "scrolllock", "printscreen", "menu"].into_iter().find(|n| self::vk(n) == Some(vk))?.into(),
    })
}

/// Bit for a modifier key, counting left, right and neutral variants as the same key.
pub fn modifier(vk: u16) -> u8 {
    match vk {
        0x11 | 0xA2 | 0xA3 => 1,
        0x12 | 0xA4 | 0xA5 => 2,
        0x10 | 0xA0 | 0xA1 => 4,
        0x5B | 0x5C => 8,
        _ => 0,
    }
}

/// Names of the modifiers in a set of bits, as printed on the keys.
pub fn modifier_names(m: u8) -> String {
    let all = [(1, "Ctrl"), (2, "Alt"), (4, "Shift"), (8, "Win")];
    all.iter().filter(|(b, _)| m & b != 0).map(|(_, n)| *n).collect::<Vec<_>>().join("、")
}

/// Names that are more than their first letter as a capital.
const LONG: [(&str, &str); 6] = [("pageup", "Page Up"), ("pagedown", "Page Down"), ("scrolllock", "Scroll Lock"), ("printscreen", "Print Screen"), ("apps", "Menu"), ("contextmenu", "Menu")];

/// "ctrl+f9" as printed on the keys: "Ctrl+F9".
pub fn pretty(combo: &str) -> String {
    match to_hold(combo) {
        Some(Hold::Key(RIGHT_CTRL)) => return t("右 Ctrl", "Right Ctrl").into(),
        Some(Hold::Key(RIGHT_ALT)) => {
            #[cfg(target_os = "macos")]
            return t("右 Option", "Right Option").into();
            #[cfg(not(target_os = "macos"))]
            return t("右 Alt", "Right Alt").into();
        }
        Some(Hold::Key(MOUSE4)) => return t("鼠标侧键（后）", "Mouse button 4").into(),
        Some(Hold::Key(MOUSE5)) => return t("鼠标侧键（前）", "Mouse button 5").into(),
        _ => {}
    }
    let word = |w: &str| if let Some(name) = LONG.iter().find(|n| n.0 == w) { name.1.into() } else { w.chars().take(1).flat_map(char::to_uppercase).chain(w.chars().skip(1)).collect::<String>() };
    combo.split('+').map(|w| word(w.trim())).collect::<Vec<_>>().join("+")
}

pub fn extended(vk: u16) -> bool {
    matches!(vk, 0x21..=0x28 | 0x2C..=0x2E | 0x5B..=0x5D | RIGHT_CTRL | RIGHT_ALT)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Combo {
    pub mods: u8,
    /// Every key in the order it is pressed.
    pub keys: Vec<u16>,
}

impl Combo {
    pub fn parse(s: &str) -> Result<Self> {
        let s = s.trim().to_lowercase();
        // "ctrl++" means ctrl and plus
        let s = if s == "+" { "plus".into() } else if let Some(p) = s.strip_suffix("++") { format!("{p}+plus") } else { s };
        let mut keys = vec![];
        for part in s.split('+').map(str::trim) {
            match vk(part) {
                Some(k) if !keys.contains(&k) => keys.push(k),
                Some(_) => {}
                None => bail!("未知按键 {part:?}"),
            }
        }
        let mods = keys.iter().fold(0, |m, &k| m | modifier(k));
        Ok(Self { mods, keys })
    }

    /// The key that is not a modifier, if there is exactly one.
    pub fn main(&self) -> Option<u16> {
        let mut it = self.keys.iter().filter(|&&k| modifier(k) == 0);
        it.next().copied().filter(|_| it.next().is_none())
    }

    pub fn same(&self, o: &Combo) -> bool {
        self.mods == o.mods && self.main() == o.main()
    }
}

pub fn normalize(s: &str) -> String {
    let s = s.trim().to_lowercase().replace(' ', "");
    match s.as_str() {
        "windows" | "super" | "meta" | "cmd" => "win".into(),
        "return" => "enter".into(),
        _ => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combos() {
        let c = Combo::parse("Ctrl + Shift+s").unwrap();
        assert_eq!((c.keys.clone(), c.mods, c.main()), (vec![CTRL, SHIFT, b'S' as u16], 5, Some(b'S' as u16)));
        assert_eq!(Combo::parse("win").unwrap().keys, vec![WIN]);
        assert_eq!(Combo::parse("f12").unwrap().keys, vec![0x7B]);
        assert_eq!(Combo::parse("ctrl++").unwrap().keys, vec![CTRL, 0xBB]);
        assert_eq!((pretty("ctrl+alt+f9"), modifier_names(5)), ("Ctrl+Alt+F9".into(), "Ctrl、Shift".into()));
        assert_eq!(Combo::parse("win+r").unwrap().keys, vec![WIN, b'R' as u16]);
        assert!(Combo::parse("ctrl+banana").is_err());
        assert_eq!(Combo::parse("*").unwrap().keys, vec![0x6A]);
        assert_eq!((to_hold("f8"), to_hold(" Right Ctrl "), to_hold("mouse5")), (Some(Hold::Key(0x77)), Some(Hold::Key(RIGHT_CTRL)), Some(Hold::Key(MOUSE5))));
        assert_eq!((to_hold("right_option"), to_hold("Right Option"), to_hold("roption"), to_hold("ctrl+option")), (Some(Hold::Key(RIGHT_ALT)), Some(Hold::Key(RIGHT_ALT)), Some(Hold::Key(RIGHT_ALT)), Some(Hold::Mods(3))));
        assert_eq!((to_hold("Ctrl + Alt"), to_hold("win+ctrl"), to_hold("alt+shift")), (Some(Hold::Mods(3)), Some(Hold::Mods(9)), Some(Hold::Mods(6))));
        assert_eq!(pretty("ctrl+alt"), "Ctrl+Alt");
        assert!(["ctrl", "alt", "a", "space", "ctrl+ctrl", "ctrl+a", "ctrl+", "right_ctrl+alt", "", "banana"].iter().all(|k| to_hold(k).is_none()));
        assert_eq!([pretty("f8"), pretty("right_ctrl"), pretty("insert")], ["F8", "右 Ctrl", "Insert"]);
        assert_eq!(pretty("pagedown"), "Page Down");
        assert!(Combo::parse("f99").is_err());
        // whatever is pressed gets a name that is understood again
        let named = |k, m| name_of(k, m).inspect(|n| assert!(to_hold(n).is_some(), "{n}"));
        assert_eq!([named(0x77, 0), named(RIGHT_CTRL, 1), named(0xA4, 3), named(MOUSE4, 0)].map(Option::unwrap), ["f8", "right_ctrl", "ctrl+alt", "mouse4"]);
        assert!((0..=0xFF).filter(|k| spare(*k)).all(|k| named(k, modifier(k)).is_some()));
        assert_eq!([named(b'A' as u16, 0), named(0xA2, 1), named(0x77, 1), named(0x20, 0)], [None, None, None, None]);
        assert!(Combo::parse("ctrl+alt+shift+f9").unwrap().same(&Combo::parse("shift+alt+ctrl+f9").unwrap()));
    }
}
