//! API keys: the one entered in the settings window, then the environment of the process, then the user's environment in the registry, then a
//! .env file beside the settings. A key lives only in memory. The type has no Debug/Display, so it cannot end up in a log by accident.
use anyhow::{Context, Result, bail};
use reqwest::header::HeaderValue;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW};
#[cfg(windows)]
use windows::core::{HSTRING, w};

#[derive(Clone)]
pub struct Key(String);

impl Key {
    /// `name`: the variable it is in. `env_file`: where to look for it last; the file may be missing.
    pub fn load(name: &str, env_file: &Path) -> Result<Self> {
        match Safe::usual().and_then(|s| s.get(name)) {
            Some(v) if v.is_empty() => bail!("{name} 已在设置中断开"),
            Some(v) => return Self::from(name, &v),
            None => {}
        }
        let set = |v: &String| !v.trim().is_empty();
        let found = match std::env::var(name).ok().filter(set).or_else(|| from_registry(name).filter(set)) {
            Some(v) => Some(v),
            None if env_file.exists() => in_file(&crate::prompts::read_text(env_file)?, name).filter(set),
            None => None,
        };
        Self::from(name, &found.with_context(|| format!("缺少 {name}：设置同名环境变量，或写入 {}", env_file.display()))?)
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

    fn read(&self, name: &str) -> Option<String> {
        let sealed = std::fs::read(self.file(name)).ok()?;
        String::from_utf8(crate::wincrypt::unseal(&sealed).ok()?).ok()
    }

    /// Empty: the user does not want this key any more, wherever else it is.
    pub fn get(&self, name: &str) -> Option<String> {
        self.read(name).map(|s| s.split('\n').next().unwrap_or_default().into())
    }

    /// The only place this key may be sent to, if that was written down when it was entered.
    pub fn only_for(&self, name: &str) -> Option<String> {
        self.read(name)?.split_once('\n').map(|(_, place)| place.into())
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
        std::fs::create_dir_all(&self.0)?;
        let part = self.file(name).with_extension("part");
        std::fs::write(&part, crate::wincrypt::seal(text.as_bytes())?)?;
        std::fs::rename(&part, self.file(name)).with_context(|| format!("无法写入 {}", self.file(name).display()))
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
            if let Some(key) = in_file(&text, name).filter(|k| !elsewhere && Key::from(name, k).is_ok()) {
                self.put(name, &key)?;
            }
        }
        Ok(())
    }

    /// Forget it. If it is somewhere else as well, that one does not count either.
    pub fn cut(&self, name: &str, env_file: &Path) -> Result<()> {
        let _ = std::fs::remove_file(self.file(name));
        if Key::load(name, env_file).is_ok() { self.put(name, "") } else { Ok(()) }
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
        let e = Key::load(name, &path).err().unwrap().to_string();
        assert!(e.contains(name) && e.contains("sayhand-env-"), "{e}");
        std::fs::write(&path, format!("\u{feff}# {name}=no\r\nOTHER=x\r\nexport {name} = \"abc-1\"\r\n")).unwrap();
        assert_eq!(Key::load(name, &path).ok().unwrap().0, "abc-1");
        std::fs::write(&path, format!("{name}=\n")).unwrap();
        assert!(Key::load(name, &path).is_err(), "the empty line of the example counts as missing");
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
        assert_eq!(safe.only_for("K"), None);
        safe.put_for("K", " sk-entered-here ", "https://a.example").unwrap();
        assert_eq!((safe.get("K").as_deref(), safe.only_for("K").as_deref()), (Some("sk-entered-here"), Some("https://a.example")));
        std::fs::remove_dir_all(&safe.0).unwrap();
    }

    #[test]
    fn redacts() {
        let k = Key::fake("secret-value");
        assert_eq!(k.redact("a secret-value b sk-proj-Ab_1*** c"), "a [key] b [key] c");
        assert!(!format!("{:?}", k.bearer()).contains("secret"));
    }
}
