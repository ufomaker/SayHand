//! API keys: the one entered in the settings window, then the environment of the process, then the user's environment in the registry, then a
//! .env file beside the settings. A key lives only in memory. The type has no Debug/Display, so it cannot end up in a log by accident.
use crate::config;
use crate::services::{Service, is_ours, place};
use crate::trouble::HELD;
use crate::ui::t;
use anyhow::{Context, Result, bail, ensure};
use reqwest::header::HeaderValue;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW};
#[cfg(windows)]
use windows::core::{HSTRING, w};

#[derive(Clone)]
pub struct Key(String);

impl Key {
    /// The key of this name, for whoever is at this address; None: there is none. There is no other way to a key, so none leaves before it is
    /// known where it goes: the settings name both the key and the address, and anybody may have written them. `env_file`: where to look for
    /// it last; the file may be missing.
    pub fn for_address(name: &str, env_file: &Path, url: &str) -> Result<Option<Self>> {
        // the key and its place come from the same look at the file
        let Some((key, source)) = Self::found(name, env_file)? else { return Ok(None) };
        let to = place(url).with_context(|| format!("{HELD}{}", t("地址无效，请重新填写。", "Invalid address. Enter it again.")))?;
        may_go(name, &source, &to, || Safe::usual().map_or(to.clone(), |s| s.first_place(name, &to)))?;
        Ok(Some(key))
    }

    fn found(name: &str, env_file: &Path) -> Result<Option<(Self, Source)>> {
        if let Some(text) = Safe::usual().and_then(|s| s.read(name)) {
            let (key, source) = text.split_once('\n').map_or((text.as_str(), Source::Ours), |(key, place)| (key, Source::Entered(place.into())));
            // disconnected
            return if key.is_empty() { Ok(None) } else { Ok(Some((Self::from(name, key)?, source))) };
        }
        let set = |v: &String| !v.trim().is_empty();
        let (found, source) = match std::env::var(name).ok().filter(set).or_else(|| from_registry(name).filter(set)) {
            Some(v) => (Some(v), if is_ours(name) { Source::Ours } else { Source::Anybody }),
            None if env_file.exists() => (in_file(&crate::prompts::read_text(env_file)?, name).filter(set), Source::Ours),
            None => (None, Source::Ours),
        };
        found.map(|key| Ok((Self::from(name, &key)?, source))).transpose()
    }

    pub fn from(name: &str, s: &str) -> Result<Self> {
        let s = s.trim();
        // something else was on the clipboard, or the name of another variable is in the settings
        if s.is_empty() || !s.chars().all(|c| c.is_ascii_graphic()) {
            bail!("{name} 的内容不是有效的 key");
        }
        Ok(Self(s.into()))
    }

    /// For a service that wants none, as on a computer at home. Some still want to be sent something.
    pub fn none() -> Self {
        Self("no-key".into())
    }

    pub fn bearer(&self) -> HeaderValue {
        let mut v = HeaderValue::from_str(&format!("Bearer {}", self.0)).expect("key has invalid characters");
        v.set_sensitive(true);
        v
    }

    /// Enough of it for the user to know which one it is, and of no use to anybody else.
    pub fn tail(&self) -> &str {
        if self.0.len() < 12 { "" } else { &self.0[self.0.len() - 4..] }
    }

    /// Strip the key, and anything that looks like one, from text that came back from outside.
    pub fn redact(&self, s: &str) -> String {
        let s = s.replace(&self.0, "[key]");
        regex::Regex::new(r"sk-[A-Za-z0-9_\-*.]+").unwrap().replace_all(&s, "[key]").into_owned()
    }

    #[cfg(test)]
    pub fn fake(s: &str) -> Self {
        Self(s.into())
    }
}

/// Where a key was found says how much is known about whom it is for.
enum Source {
    /// Entered in the window, for this place.
    Entered(String),
    /// Meant for this program, but nobody has said for which service.
    Ours,
    /// A variable with a name of its own. It may be there for some other program.
    Anybody,
}

/// Whether the key of this name may go to this place; the error is for the user. `first`: where it went first, asked only if nothing else is known.
fn may_go(name: &str, source: &Source, to: &str, first: impl FnOnce() -> String) -> Result<()> {
    // as people read an address; one that is not encrypted says so
    let short = |place: &str| place.trim_start_matches("https://").to_string();
    let moved = |from: &str| {
        let (old, new) = (short(from), short(to));
        t(format!("地址已从 {old} 改为 {new}，请重新填写 API Key。"), format!("The address changed from {old} to {new}. Enter the API key again."))
    };
    match (source, config::maker_of(name).and_then(place)) {
        (Source::Entered(only), _) => ensure!(only == to, "{HELD}{}", moved(only)),
        (_, Some(own)) => ensure!(own == to, "{HELD}{}", {
            let to = short(to);
            t(format!("{to} 不是官方地址。请重新连接，或改用自定义 API。"), format!("{to} isn’t the official address. Reconnect, or use a custom API."))
        }),
        // the name of the variable may be changed, but there is nothing that says which address of the user's own it is for
        (Source::Anybody, None) => ensure!(config::MAKERS.iter().any(|m| place(m).as_deref() == Some(to)), "{HELD}{}", t(
            format!("环境变量 {name} 不能用于自定义地址。请填写 API Key，或将变量名改为以 SAYHAND_ 开头。"),
            format!("The environment variable {name} can’t be used for a custom address. Enter the API key, or rename the variable so that it starts with SAYHAND_."),
        )),
        (Source::Ours, None) => {
            let first = first();
            ensure!(first == to, "{HELD}{}", moved(&first));
        }
    }
    Ok(())
}

/// The keys entered in the settings window, each in a file of its own that only this Windows user on this machine can read.
pub struct Safe(PathBuf);

impl Safe {
    pub fn usual() -> Option<Self> {
        if cfg!(test) {
            // what is really there belongs to whoever runs the tests
            return Some(Self(std::env::temp_dir().join(format!("sayhand-test-user-{}", std::process::id()))));
        }
        #[cfg(windows)]
        let home = std::env::var_os("USERPROFILE")?;
        #[cfg(not(windows))]
        let home = std::env::var_os("HOME")?;
        Some(Self(PathBuf::from(home).join(concat!(".", env!("CARGO_PKG_NAME")))))
    }

    #[cfg(test)]
    pub fn at(folder: PathBuf) -> Self {
        Self(folder)
    }

    /// Other things that belong to the user and not to one version of the program are here as well.
    pub fn folder(&self) -> &Path {
        &self.0
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(format!("{name}.dat"))
    }

    /// The sign-in with ChatGPT lies here as well and is sealed in the same way. It is no key, and never goes out or is replaced as one.
    pub fn holds(name: &str) -> bool {
        Service::may_be(name) && !name.eq_ignore_ascii_case(crate::chatgpt::SIGN_IN)
    }

    fn read(&self, name: &str) -> Option<String> {
        if !Self::holds(name) {
            return None;
        }
        let sealed = std::fs::read(self.file(name)).ok()?;
        String::from_utf8(crate::wincrypt::unseal(&sealed).ok()?).ok()
    }

    /// Empty: the user does not want this key any more, wherever else it is.
    pub fn get(&self, name: &str) -> Option<String> {
        self.read(name).map(|s| s.split('\n').next().unwrap_or_default().into())
    }

    /// The place a key that was not entered in the window went to first. It stays with that one. `to`: where it is wanted now.
    fn first_place(&self, name: &str, to: &str) -> String {
        let file = self.place_file(name);
        // a file that was cut off says nothing
        if let Some(first) = std::fs::read_to_string(&file).ok().filter(|f| place(f).as_ref() == Some(f)) {
            return first;
        }
        if let Err(e) = std::fs::create_dir_all(&self.0).and_then(|()| std::fs::write(&file, to)) {
            println!("无法写入 {}：{e}", file.display());
        }
        to.into()
    }

    fn place_file(&self, name: &str) -> PathBuf {
        self.0.join(format!("{name}.place"))
    }

    pub fn put(&self, name: &str, key: &str) -> Result<()> {
        self.write(name, key.trim())
    }

    /// A key that belongs to one place, see `services::place`. The address stands in the settings, which anybody can change; this cannot be
    /// changed without entering the key again.
    pub fn put_for(&self, name: &str, key: &str, place: &str) -> Result<()> {
        self.write(name, &format!("{}\n{place}", key.trim()))
    }

    fn write(&self, name: &str, text: &str) -> Result<()> {
        ensure!(Self::holds(name), "key_env 不能是 \"{name}\"");
        let sealed = crate::wincrypt::seal(text.as_bytes())?;
        let (file, part) = (self.file(name), self.file(name).with_extension("part"));
        let failed = |path: &Path| format!("{} {}", t("无法保存 API Key", "Couldn’t save the API key"), path.display());
        std::fs::create_dir_all(&self.0).with_context(|| failed(&self.0))?;
        std::fs::write(&part, sealed).with_context(|| failed(&part))?;
        std::fs::rename(&part, &file).with_context(|| failed(&file))
    }

    /// Keys that are only in this file, which lies where the settings were before, are kept here from now on. One that is found without the file
    /// has always counted before it, and one that was disconnected stays so.
    pub fn take_in(&self, names: &[String], env_file: &Path) -> Result<()> {
        if !env_file.is_file() {
            return Ok(());
        }
        let text = crate::prompts::read_text(env_file)?;
        let set = |v: &String| !v.trim().is_empty();
        for name in names {
            let elsewhere = self.get(name).is_some() || std::env::var(name).ok().filter(set).or_else(|| from_registry(name).filter(set)).is_some();
            if let Some(key) = in_file(&text, name).filter(|k| !elsewhere && Self::holds(name) && Key::from(name, k).is_ok()) {
                self.put(name, &key)?;
            }
        }
        Ok(())
    }

    /// Forget it. If it is somewhere else as well, that one does not count either.
    pub fn cut(&self, name: &str, env_file: &Path) -> Result<()> {
        let _ = std::fs::remove_file(self.file(name));
        let _ = std::fs::remove_file(self.place_file(name));
        if matches!(Key::found(name, env_file), Ok(Some(_))) { self.put(name, "") } else { Ok(()) }
    }
}

/// The user's environment as it is now, even if this process started before the variable was set.
#[cfg(windows)]
fn from_registry(name: &str) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut len = std::mem::size_of_val(&buf) as u32;
    let kinds = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
    let rc = unsafe { RegGetValueW(HKEY_CURRENT_USER, w!("Environment"), &HSTRING::from(name), kinds, None, Some(buf.as_mut_ptr().cast()), Some(&mut len)) };
    (rc.0 == 0).then(|| String::from_utf16_lossy(&buf[..(len as usize / 2)]).trim_end_matches('\0').into())
}

#[cfg(not(windows))]
fn from_registry(_name: &str) -> Option<String> {
    None
}

/// NAME=value, one to a line. Quotes around the value, `export` and lines that start with # are allowed.
fn in_file(text: &str, name: &str) -> Option<String> {
    let lines = text.lines().map(str::trim).filter(|l| !l.starts_with('#'));
    let (_, v) = lines.filter_map(|l| l.strip_prefix("export ").unwrap_or(l).split_once('=')).filter(|(k, _)| k.trim() == name).last()?;
    let v = v.trim();
    let quoted = ['"', '\''].iter().find_map(|q| v.strip_prefix(*q)?.strip_suffix(*q));
    Some(quoted.unwrap_or(v).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whatever_else_was_on_the_clipboard_is_no_key() {
        assert!(Key::from("K", " abc-123\r\n").is_ok_and(|k| k.0 == "abc-123"));
        assert_eq!(["sk-0123456789", "sk-01234567"].map(|k| Key::fake(k).tail().to_string()), ["6789", ""], "never most of it");
        for s in ["", " ", "粘贴 key", "a b", "a\nb"] {
            let e = Key::from("K", s).err().unwrap().to_string();
            assert!(e.contains('K') && (s.trim().is_empty() || !e.contains(s)), "{e}");
        }
    }

    #[test]
    fn a_file_beside_the_settings_is_enough() {
        let path = std::env::temp_dir().join(format!("sayhand-env-{}", std::process::id()));
        let name = "SAYHAND_NO_SUCH_KEY";
        let load = |path: &Path| Key::for_address(name, path, "https://a.example/v1").unwrap();
        assert!(load(&path).is_none());
        std::fs::write(&path, format!("\u{feff}# {name}=no\r\nOTHER=x\r\nexport {name} = \"abc-1\"\r\n")).unwrap();
        assert_eq!(load(&path).unwrap().0, "abc-1");
        std::fs::write(&path, format!("{name}=\n")).unwrap();
        assert!(load(&path).is_none(), "the empty line of the example counts as missing");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn what_was_entered_is_kept_where_nobody_can_read_it() {
        let safe = Safe(std::env::temp_dir().join(format!("sayhand-safe-{}", std::process::id())));
        assert_eq!(safe.get("K"), None);
        safe.put("K", " sk-entered-here\r\n").unwrap();
        assert_eq!(safe.get("K").as_deref(), Some("sk-entered-here"));
        assert!(!std::fs::read(safe.file("K")).unwrap().windows(7).any(|w| w == b"entered"));
        safe.put("K", "").unwrap();
        assert_eq!(safe.get("K").as_deref(), Some(""), "cut, which is more than never entered");
        safe.put_for("K", " sk-entered-here ", "https://a.example").unwrap();
        assert_eq!((safe.get("K").as_deref(), safe.read("K").as_deref()), (Some("sk-entered-here"), Some("sk-entered-here\nhttps://a.example")));
        std::fs::remove_dir_all(&safe.0).unwrap();
    }

    #[test]
    fn a_key_that_cannot_be_saved_says_where_and_why() {
        let dir = std::env::temp_dir().join(format!("sayhand-safe-full-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let safe = Safe(dir.join("in"));
        let fails = |at: &Path| {
            let e = format!("{:#}", safe.put("K", "fake-key").unwrap_err());
            assert!(e.starts_with(&format!("无法保存 API Key {}: ", at.display())) && e.contains("os error") && !e.contains("fake-key"), "{e}");
        };
        // something else is in the way: of the folder, of the new file, of the old one
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&safe.0, "").unwrap();
        fails(&safe.0);
        std::fs::remove_file(&safe.0).unwrap();
        std::fs::create_dir_all(safe.0.join("K.part")).unwrap();
        fails(&safe.0.join("K.part"));
        std::fs::rename(safe.0.join("K.part"), safe.file("K")).unwrap();
        fails(&safe.file("K"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Whoever writes the settings chooses the name of the key and the address.
    #[test]
    fn a_key_leaves_only_for_the_place_it_belongs_to() {
        let safe = Safe::usual().unwrap();
        let none = std::env::temp_dir().join("sayhand-no-such-env");
        let (own, other) = ("https://own.example/v1", "https://other.example/v1");
        let goes = |name: &str, url: &str| match Key::for_address(name, &none, url) {
            Ok(k) => k.map_or("none".into(), |k| k.0),
            Err(e) => e.to_string().strip_prefix(HELD).expect("a reason for the user").to_string(),
        };
        // entered in the window
        safe.put_for("SAYHAND_KEY_PLACE_A", "fake-a", "https://own.example").unwrap();
        assert_eq!((goes("SAYHAND_KEY_PLACE_A", own), goes("SAYHAND_KEY_PLACE_A", "wss://own.example:443/v1/realtime")), ("fake-a".into(), "fake-a".into()));
        for url in [other, "http://own.example/v1", "https://own.example:8443/v1", "https://own.example.other.example/v1", "https://own.example@other.example/", "own.example"] {
            assert!(!goes("SAYHAND_KEY_PLACE_A", url).contains("fake"), "{url}");
        }
        assert!(goes("SAYHAND_KEY_PLACE_A", other).contains("从 own.example 改为 other.example"));
        // for some service of the user's own: it stays with the first
        safe.put("SAYHAND_KEY_PLACE_B", "fake-b").unwrap();
        assert_eq!((goes("SAYHAND_KEY_PLACE_B", own), goes("SAYHAND_KEY_PLACE_B", own)), ("fake-b".into(), "fake-b".into()));
        assert!(goes("SAYHAND_KEY_PLACE_B", other).contains("从 own.example 改为 other.example"));
        // the sign-in is no key
        std::fs::write(safe.0.join("chatgpt.dat"), crate::wincrypt::seal(b"{\"refresh\":\"fake-sign-in\"}").unwrap()).unwrap();
        for name in ["chatgpt", "ChatGPT", "..\\chatgpt", "./chatgpt"] {
            assert_eq!((goes(name, other), goes(name, config::OPENAI_URL)), ("none".into(), "none".into()), "{name}");
            assert!(safe.put(name, "x").is_err(), "{name}");
        }
        std::fs::remove_file(safe.0.join("chatgpt.dat")).unwrap();
    }

    /// A version before this one did not write down whom a key was entered for, and a variable does not say it. The names of these two do.
    #[test]
    fn the_key_of_a_maker_goes_only_there() {
        let [openai, deepseek] = config::MAKERS.map(|m| place(m).unwrap());
        for source in [Source::Ours, Source::Anybody] {
            let goes = |name: &str, to: &str| may_go(name, &source, to, || panic!("the maker is known")).map_err(|e| e.to_string());
            for (name, own, other) in [("OPENAI_API_KEY", &openai, &deepseek), ("deepseek_api_key", &deepseek, &openai)] {
                assert_eq!(goes(name, own), Ok(()));
                for to in [other.as_str(), "https://other.example", "http://127.0.0.1:1808", &own.replace("https", "http"), &format!("{own}:8443")] {
                    assert!(goes(name, to).unwrap_err().contains("不是官方地址"), "{name} {to}");
                }
            }
        }
        // one with another name that was used there first is no freer than any other
        let goes = |to: &str| may_go("MY_KEY", &Source::Ours, to, || openai.clone()).is_ok();
        assert!(goes(&openai) && !goes(&deepseek) && !goes("https://other.example"));
        assert!(may_go("OPENAI_API_KEY", &Source::Entered("https://own.example".into()), &openai, String::new).is_err(), "what was entered counts before the name");
    }

    #[test]
    fn a_key_from_outside_the_window_leaves_only_if_it_is_meant_for_this_program() {
        let path = std::env::temp_dir().join(format!("sayhand-env-places-{}", std::process::id()));
        std::fs::write(&path, "MY_RELAY=fake-file\nSAYHAND_KEY_PLACE_C=fake-file\n").unwrap();
        let goes = |name: &str, url: &str| Key::for_address(name, &path, url).map(|k| k.expect("there is one").0).map_err(|e| e.to_string());
        // every OS has this one, and nobody has set it for us
        let os_var = if cfg!(windows) { "NUMBER_OF_PROCESSORS" } else { "HOME" };
        assert!(goes(os_var, "https://own.example/v1").unwrap_err().contains(&format!("环境变量 {os_var} 不能用于自定义地址")));
        assert!(goes(os_var, config::OPENAI_URL).is_ok(), "the name of the variable may be changed");
        // the file is ours, whatever the names in it
        for name in ["MY_RELAY", "SAYHAND_KEY_PLACE_C"] {
            assert_eq!(goes(name, "https://own.example/v1").as_deref(), Ok("fake-file"), "{name}");
            assert_eq!(goes(name, "https://own.example/v2").as_deref(), Ok("fake-file"), "{name}");
            assert!(goes(name, "https://other.example/v1").unwrap_err().contains("从 own.example 改为 other.example"), "{name}");
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn redacts() {
        let k = Key::fake("secret-value");
        assert_eq!(k.redact("a secret-value b sk-proj-Ab_1*** c"), "a [key] b [key] c");
        assert!(!format!("{:?}", k.bearer()).contains("secret"));
    }
}
