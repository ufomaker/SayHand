//! Every version comes in a folder of its own, and the settings lie beside the program. One that begins in a new folder takes over what the user
//! had set in the version before, as if it had been unpacked over it. The files come from the copy kept in the user's own folder, or from an old
//! installation if no copy is available. Keys and the sign-in are in the user's own folder anyway, see `key::Safe`; only a key in a .env file
//! beside the old settings has to come along.
use crate::accounts::Accounts;
use crate::config::Config;
use crate::key::Safe;
use crate::prompts::{Home, ORIGINALS, PROMPTS, SETTINGS, read_text};
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
#[cfg(windows)]
use windows::Win32::Foundation::ERROR_SUCCESS;
#[cfg(windows)]
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW};
#[cfg(windows)]
use windows::core::{HSTRING, PWSTR, w};

/// The copy, in the user's own folder.
const LAST: &str = "last";
/// In it: the folder it was made from.
const FROM: &str = "folder.txt";
/// How far up from the new folder the old one is looked for. A zip file is often unpacked into two folders, one in the other.
const UP: usize = 3;

/// What there is to take over.
struct Before {
    files: PathBuf,
    /// Where the program lay. It may be gone.
    folder: PathBuf,
}

/// Everything beside the program is there after this. In a folder where it has been before, that is what has always been done; in a new one the
/// user's settings come along. Returns what was done, for the user.
pub fn begin(home: &Home) -> Result<Vec<String>> {
    let safe = Safe::usual();
    begin_with(home, safe.as_ref(), || folders(&home.0))
}

fn begin_with(home: &Home, safe: Option<&Safe>, others: impl FnOnce() -> Vec<PathBuf>) -> Result<Vec<String>> {
    if home.used() {
        return home.prepare();
    }
    let kept = safe.and_then(|s| kept(&s.folder().join(LAST)));
    let Some(before) = kept.or_else(|| latest(others())) else {
        let done = home.prepare()?;
        // nobody knows what was set, but whoever is still signed in does not have to do it again
        Accounts(Home(home.0.clone())).settle()?;
        return Ok(done);
    };
    let take = || -> Result<(Config, Vec<String>)> {
        copy(&before.files, &home.0)?;
        let done = home.prepare()?;
        let cfg = Config::load(&home.settings(), None, None)?;
        home.prompts(&cfg)?;
        Ok((cfg, done))
    };
    match take() {
        Ok((cfg, done)) => {
            let keys = safe.map_or(Ok(()), |s| s.take_in(&cfg.key_names(), &before.folder.join(".env")));
            let bad = keys.err().map(|e| format!(".env 中的 key 没有带过来：{e:#}"));
            Ok([vec![format!("已沿用 {} 的设置", before.folder.display())], bad.into_iter().collect(), done].concat())
        }
        // whatever is wrong with the old files, the new version has to start
        Err(e) => {
            let aside = home.restore()?;
            Accounts(Home(home.0.clone())).settle()?;
            Ok(vec![format!("{} 的设置无法沿用，已移到 {}：{e:#}", before.folder.display(), aside.display())])
        }
    }
}

/// Remember what is set now, for a version that begins somewhere else.
pub fn keep(home: &Home) -> Result<()> {
    keep_in(&Safe::usual().context("找不到用户文件夹")?.folder().join(LAST), home)
}

fn keep_in(last: &Path, home: &Home) -> Result<()> {
    let new = last.with_extension("part");
    let _ = std::fs::remove_dir_all(&new);
    copy(&home.0, &new)?;
    std::fs::write(new.join(FROM), home.0.to_string_lossy().as_bytes())?;
    if last.exists() {
        std::fs::remove_dir_all(last)?;
    }
    std::fs::rename(&new, last).with_context(|| format!("无法写入 {}", last.display()))
}

fn kept(last: &Path) -> Option<Before> {
    let folder = std::fs::read_to_string(last.join(FROM)).ok()?;
    last.join(SETTINGS).is_file().then(|| Before { files: last.into(), folder: folder.into() })
}

/// The settings, and of the prompts those the user has edited, each with what it was delivered as: that tells the next version which lines are
/// the user's own.
fn copy(from: &Path, to: &Path) -> Result<()> {
    let one = |name: &Path| -> Result<()> {
        for name in [name.to_path_buf(), Path::new(ORIGINALS).join(name)] {
            let (here, there) = (from.join(&name), to.join(&name));
            if here.is_file() {
                std::fs::create_dir_all(there.parent().expect("a file in a folder"))?;
                std::fs::copy(&here, &there).with_context(|| format!("无法写入 {}", there.display()))?;
            }
        }
        Ok(())
    };
    one(Path::new(SETTINGS))?;
    for name in edited_prompts(from) {
        one(&name)?;
    }
    Ok(())
}

/// The user has changed this file, or it is one of their own.
fn edited(folder: &Path, name: &Path) -> bool {
    let now = read_text(&folder.join(name));
    now.is_ok_and(|now| read_text(&folder.join(ORIGINALS).join(name)).ok().is_none_or(|was| was != now))
}

fn edited_prompts(folder: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    entries(&folder.join(PROMPTS))
        .into_iter()
        .flat_map(|dir| entries(&dir))
        .map(move |path| path.strip_prefix(folder).expect("it was found in there").to_path_buf())
        .filter(move |name| edited(folder, name))
}

fn entries(folder: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).collect()
}

/// The one of these folders that was used last. One in which nothing was ever set has nothing to give.
fn latest(folders: Vec<PathBuf>) -> Option<Before> {
    let changed = |p: PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
    // every run writes a file of its own into the folder with the logs
    let used = |f: &PathBuf| changed(f.join(SETTINGS)).max(changed(f.join("logs")));
    let of_ours = |f: &PathBuf| {
        f.join(ORIGINALS).join(SETTINGS).is_file()
            && f.join(SETTINGS).is_file()
            && (edited(f, Path::new(SETTINGS)) || edited_prompts(f).next().is_some())
    };
    folders.into_iter().filter(of_ours).max_by_key(used).map(|f| Before { files: f.clone(), folder: f })
}

/// Where the program may have been before: in the folders beside the new one that are called after it, and wherever Windows has seen its icon.
fn folders(new: &Path) -> Vec<PathBuf> {
    let mut all = beside(new);
    // what is really there belongs to whoever runs the tests
    if !cfg!(test) {
        all.extend(with_icons());
    }
    all
}

fn beside(new: &Path) -> Vec<PathBuf> {
    let ours = |p: &PathBuf| p.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().contains("sayhand")) && p.is_dir();
    let inside = |d: &Path| entries(d).into_iter().filter(ours).collect::<Vec<_>>();
    let near = new.ancestors().skip(1).take(UP).flat_map(inside).collect::<Vec<_>>();
    let deeper = near.iter().flat_map(|d| inside(d)).collect::<Vec<_>>();
    [near, deeper].concat()
}

/// Windows 11 keeps a list of the programs that have shown an icon beside the clock, for the page of its settings about them.
#[cfg(windows)]
fn with_icons() -> Vec<PathBuf> {
    const LIST: windows::core::PCWSTR = w!("Control Panel\\NotifyIconSettings");
    let mut all = vec![];
    let mut key = HKEY::default();
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, LIST, None, KEY_READ, &mut key) != ERROR_SUCCESS {
            return all;
        }
        for i in 0.. {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            if RegEnumKeyExW(key, i, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None) != ERROR_SUCCESS {
                break;
            }
            let mut path = [0u16; 1024];
            let mut size = size_of_val(&path) as u32;
            let name = HSTRING::from_wide(&name[..len as usize]);
            if RegGetValueW(key, &name, w!("ExecutablePath"), RRF_RT_REG_SZ, None, Some(path.as_mut_ptr().cast()), Some(&mut size)) == ERROR_SUCCESS {
                let path = PathBuf::from(String::from_utf16_lossy(&path[..size as usize / 2]).trim_end_matches('\0'));
                if path.file_name().is_some_and(|n| n.eq_ignore_ascii_case("sayhand.exe")) {
                    all.extend(path.parent().map(Path::to_path_buf));
                }
            }
        }
        let _ = RegCloseKey(key);
    }
    all
}

#[cfg(not(windows))]
fn with_icons() -> Vec<PathBuf> {
    vec![]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Api;
    use crate::prompts::write_text;

    /// A place with room for several versions, and the user's own folder in it.
    struct Place(PathBuf);

    impl Place {
        fn new(name: &str) -> Self {
            // old versions are looked for a few folders up, and other tests have theirs in the same folder for temporary files
            let dir = (1..UP).fold(Self::top(name), |d, _| d.join("in"));
            let _ = std::fs::remove_dir_all(Self::top(name));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn top(name: &str) -> PathBuf {
            std::env::temp_dir().join(format!("sayhand-carry-{name}-{}", std::process::id()))
        }

        fn home(&self, name: &str) -> Home {
            std::fs::create_dir_all(self.0.join(name)).unwrap();
            Home(self.0.join(name))
        }

        fn safe(&self) -> Safe {
            Safe::at(self.0.join("user"))
        }

        /// The program is started in this folder.
        fn begin(&self, h: &Home) -> Vec<String> {
            begin_with(h, Some(&self.safe()), || beside(&h.0)).unwrap()
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.ancestors().nth(UP - 1).unwrap());
        }
    }

    fn set(h: &Home, section: &str, key: &str, value: &str) {
        write_text(&h.settings(), &crate::config::with_line(&read_text(&h.settings()).unwrap(), section, key, value).unwrap()).unwrap();
    }

    fn cfg(h: &Home) -> Config {
        Config::load(&h.settings(), None, None).unwrap()
    }

    /// Somebody with a service of their own, another key to hold and a prompt they have edited.
    fn used(h: &Home) {
        h.prepare().unwrap();
        for (section, key, value) in [("service.mine", "url", "\"https://api.example.com/v1\""), ("service.mine", "model", "\"m\""), ("service.mine", "key_env", "\"SAYHAND_KEY_MINE\""), ("provider.custom", "service", "\"mine\""), ("model", "provider", "\"custom\""), ("hotkeys", "talk", "\"f9\"")] {
            set(h, section, key, value);
        }
        let own = h.0.join("prompts/deepseek/notes.toml");
        write_text(&own, &format!("// mine\n{}", read_text(&own).unwrap())).unwrap();
    }

    fn is_as_before(h: &Home) {
        let c = cfg(h);
        assert_eq!((c.provider.api, c.provider.url.as_str(), c.provider.model.as_str(), c.hotkeys.talk.as_str()), (Api::Custom, "https://api.example.com/v1", "m", "f9"));
        assert!(read_text(&h.0.join("prompts/deepseek/notes.toml")).unwrap().starts_with("// mine"));
    }

    #[test]
    fn a_new_version_in_a_new_folder_goes_on_with_what_was_set() {
        let p = Place::new("copy");
        let old = p.home("sayhand-0.4.0");
        used(&old);
        // a line that was delivered in another way then, and that the user never touched
        for f in [old.settings(), old.0.join(ORIGINALS).join(SETTINGS)] {
            write_text(&f, &read_text(&f).unwrap().replace("rest_s = 0.5 ", "rest_s = 9.5 ")).unwrap();
        }
        keep_in(&p.safe().folder().join(LAST), &old).unwrap();
        // the old folder is thrown away before the new one is opened
        std::fs::remove_dir_all(&old.0).unwrap();
        let new = p.home("somewhere/else");
        assert!(p.begin(&new)[0].contains("sayhand-0.4.0"));
        is_as_before(&new);
        assert_eq!(cfg(&new).mouse.rest_s, Config::delivered().mouse.rest_s, "it changes with the program");
        // what nobody has edited is as this version is delivered, and not a copy
        assert!(!p.safe().folder().join(LAST).join("prompts/openai").exists() && new.0.join("prompts/openai/system.md").exists());
        // from now on it is like any other folder
        set(&new, "hotkeys", "talk", "\"f7\"");
        assert!(p.begin(&new).is_empty() && cfg(&new).hotkeys.talk == "f7");
    }

    #[test]
    fn up_to_0_3_0_there_was_no_copy_so_the_old_folder_is_looked_for() {
        let p = Place::new("beside");
        let old = p.home("sayhand-0.3.0-windows-x64/sayhand-0.3.0-windows-x64");
        used(&old);
        std::fs::write(old.0.join(".env"), "SAYHAND_KEY_MINE=sk-only-in-this-file\nSAYHAND_NOBODY_ASKS=sk-other\n").unwrap();
        // one that was opened and never set up, and something that has only the name
        p.home("SayHand-try").prepare().unwrap();
        p.home("sayhand-notes");
        let new = p.home("sayhand-0.4.0-windows-x64/sayhand-0.4.0-windows-x64");
        p.begin(&new);
        is_as_before(&new);
        assert_eq!(p.safe().get("SAYHAND_KEY_MINE").as_deref(), Some("sk-only-in-this-file"));
        assert_eq!(p.safe().get("SAYHAND_NOBODY_ASKS"), None);
        assert!(!new.0.join(".env").exists(), "it lies nowhere where others can read it");
        // the old one still works as it did
        is_as_before(&old);
    }

    #[test]
    fn a_new_version_keeps_an_edited_prompt_with_or_without_a_snapshot() {
        for (scenario, from_snapshot) in [("prompt-from-folder", false), ("prompt-from-snapshot", true)] {
            let p = Place::new(scenario);
            let old = p.home("installations/versions/sayhand-previous");
            old.prepare().unwrap();
            // The old version delivered a different hotkey, which the user never changed.
            set(&old, "hotkeys", "talk", "\"f7\"");
            std::fs::copy(old.settings(), old.0.join(ORIGINALS).join(SETTINGS)).unwrap();

            let name = "prompts/deepseek/notes.toml";
            let edited = format!("// mine\n{}", read_text(&old.0.join(name)).unwrap());
            write_text(&old.0.join(name), &edited).unwrap();

            if from_snapshot {
                keep_in(&p.safe().folder().join(LAST), &old).unwrap();
                std::fs::remove_dir_all(&old.0).unwrap();
            }

            let new = p.home("installations/versions/sayhand-next");
            p.begin(&new);

            assert!(read_text(&new.0.join(name)).unwrap() == edited, "{scenario}: the edited prompt should be copied");
            assert_eq!(cfg(&new).hotkeys.talk, Config::delivered().hotkeys.talk, "{scenario}: the new default should apply");
        }
    }

    #[test]
    fn a_key_that_was_disconnected_or_replaced_does_not_come_back() {
        let p = Place::new("keys");
        let file = p.0.join(".env");
        std::fs::write(&file, "SAYHAND_A=sk-old\nSAYHAND_B=sk-old\nSAYHAND_C=\nSAYHAND_D=two words\n").unwrap();
        p.safe().put("SAYHAND_A", "").unwrap();
        p.safe().put("SAYHAND_B", "sk-new").unwrap();
        p.safe().take_in(&["A", "B", "C", "D", "E"].map(|n| format!("SAYHAND_{n}")), &file).unwrap();
        assert_eq!(["A", "B", "C", "D", "E"].map(|n| p.safe().get(&format!("SAYHAND_{n}"))), [Some(String::new()), Some("sk-new".into()), None, None, None]);
    }

    #[test]
    fn whoever_wants_the_settings_as_delivered_gets_them() {
        let p = Place::new("fresh");
        let h = p.home("sayhand");
        used(&h);
        keep_in(&p.safe().folder().join(LAST), &h).unwrap();
        std::fs::remove_file(h.settings()).unwrap();
        p.begin(&h);
        assert_eq!(cfg(&h).hotkeys.talk, "f8", "they have deleted the file");
        used(&h);
        h.restore().unwrap();
        assert_eq!(cfg(&h).hotkeys.talk, "f8");
    }

    #[test]
    fn a_new_version_starts_whatever_the_old_settings_are_like() {
        let p = Place::new("broken");
        let old = p.home("sayhand-old");
        used(&old);
        write_text(&old.settings(), "[hotkeys]\ntalk = \"no such key\"\n").unwrap();
        let new = p.home("sayhand-new");
        assert!(p.begin(&new)[0].contains("无法沿用"));
        assert_eq!(cfg(&new).hotkeys.talk, "f8");
        let aside = entries(&new.0).into_iter().find(|d| d.join(SETTINGS).exists() && d.file_name().unwrap().to_string_lossy().starts_with("backup-")).unwrap();
        assert!(read_text(&aside.join(SETTINGS)).unwrap().contains("no such key"));
    }

    #[test]
    fn settings_of_a_later_version_do_not_stop_an_earlier_one() {
        let p = Place::new("later");
        let later = p.home("sayhand-later");
        used(&later);
        for f in [later.settings(), later.0.join(ORIGINALS).join(SETTINGS)] {
            write_text(&f, &read_text(&f).unwrap().replace("[hotkeys]\n", "[hotkeys]\nnot_yet_known = 1\n")).unwrap();
        }
        keep_in(&p.safe().folder().join(LAST), &later).unwrap();
        let earlier = p.home("sayhand-earlier");
        p.begin(&earlier);
        is_as_before(&earlier);
    }
}
