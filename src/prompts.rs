//! Everything the models are told, and the files it comes from. All of it can be edited: the files are read at startup, missing ones are
//! written again, and an unreadable one is reported with its line.
use crate::config::{Api, Config};
use crate::ui::t;
use anyhow::{Context, Result, bail};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const SETTINGS: &str = "settings.toml";
/// What every setting does, in both languages, for the user's own AI. Written anew with every version: there is nothing in them to change.
pub const GUIDES: [Text; 2] = [("设置说明.md", include_str!("../defaults/设置说明.md")), ("SETTINGS.md", include_str!("../defaults/SETTINGS.md"))];
pub const PROMPTS: &str = "prompts";
pub const ORIGINALS: &str = "defaults";

type Text = (&'static str, &'static str);

macro_rules! originals {
    ($folder:literal: $($name:literal),*) => { [$(($name, include_str!(concat!("../defaults/prompts/", $folder, "/", $name)))),*] };
}

const FOR_OPENAI: [Text; 3] = originals!["openai": "system.md", "tools.toml", "notes.toml"];
const FOR_DEEPSEEK: [Text; 3] = originals!["deepseek": "system.md", "tools.toml", "notes.toml"];
const SETTINGS_TEXT: &str = include_str!("../defaults/settings.toml");

/// Parts of the prompts that are sent only in certain cases, by the names they have in the files.
const SMALL: &str = "small_image";
const TWICE: &str = "second_look";
const PRECISE: &str = "precise";
const WORDS: &str = "words";
const NO_WORDS: &str = "no_words";
const AHEAD: &str = "ahead";
const FILM: &str = "film";
const ASK_FIRST: &str = "ask_first";
const NOT_ADMIN: &str = "not_admin";
pub const STREAMED: &str = "streaming";
const WHOLE: &str = "push_to_talk";
const OPEN_TASK: &str = "open_task";
const NO_OPEN_TASK: &str = "no_open_task";
const MEMORY: &str = "memory";
const CHINESE: &str = "chinese";
const ENGLISH: &str = "english";
const WIPE_ALONG: &str = "erase_along";
const LINES: &str = "lines";
const ASK_ONCE: &str = "ask_once";

/// Stands for a number in the prompts.
const LOOK_BACK: &str = "{look_back_s}";

/// Lines of the TOML files that nobody reads any more. Whoever has edited a file of an earlier version still has them.
const GONE: [&str; 15] = [
    "long", "watched", "hard", "think", "meant", "clear", "quick_open_app", "quick_open_app_name", "quick_wait", "quick_erase", "quick_erase_id", "quick_erase_only", "quick_show_again", "quick_show_again_id", "quick_show_again_only",
];

/// What a provider of this make is delivered with.
fn texts_for(api: Api) -> &'static [Text] {
    match api {
        Api::OpenAi => &FOR_OPENAI,
        Api::DeepSeek | Api::Custom => &FOR_DEEPSEEK,
    }
}

/// One of ours, as it was delivered.
fn original(all: &[Text], name: &str) -> &'static str {
    all.iter().find(|t| t.0 == name).expect("one of ours").1
}

/// What this run is like. Some things are told and offered only in certain cases.
#[derive(Clone, Copy, Debug, Default)]
pub struct Case {
    /// More than one display: the model may switch between them.
    pub screens: bool,
    /// The screenshots are small as a rule.
    pub small: bool,
    /// The model can have a part of the screen enlarged.
    pub parts: bool,
    /// Before it presses something small, it gets a second look at the place, enlarged.
    pub twice: bool,
    /// It gets one before every press.
    pub precise: bool,
    /// It writes down the words that stand on what it presses.
    pub words: bool,
    /// The user wants to be asked before what cannot be undone.
    pub ask_first: bool,
    /// This program runs as administrator.
    pub elevated: bool,
    /// The microphone is only open while the user holds a key, or they type: all of it is meant for us, and it is known when it ends.
    pub whole: bool,
    /// Somebody writes down what they say while they hold it, so the beginning of a sentence comes before its end.
    pub ahead: bool,
    /// The model can see how a place looked during the last seconds.
    pub film: bool,
    /// While a task is going on, the model hears everything that is said.
    pub open_task: bool,
    /// The user's preferences are kept.
    pub memory: bool,
    /// What was done is kept for some days, and can be looked up.
    pub records: bool,
    /// The user reads English and not Chinese.
    pub english: bool,
    /// What a step opens or loads is looked at early.
    pub short_wait: bool,
    /// Wiping marks is one of the steps `act` takes, and no function of its own: so it comes in one answer with the steps after it.
    pub wipe_step: bool,
    /// Steps are written as plain text, a line for each, and are no function.
    pub lines: bool,
}

impl Case {
    /// As the settings say. What only the running program knows is added there.
    pub fn of(cfg: &Config) -> Self {
        let p = &cfg.provider;
        Self {
            small: p.small_height > 0,
            parts: !p.api.traits().aims,
            twice: p.second_look,
            precise: p.precise,
            words: p.by_words,
            ask_first: cfg.session.ask_first,
            whole: cfg.whole(),
            ahead: cfg.whole(),
            film: cfg.model.look_back_s > 0,
            open_task: cfg.live.open_task,
            memory: true,
            records: cfg.memory.keep_days > 0,
            english: cfg.lang() == crate::config::Lang::En,
            short_wait: true,
            wipe_step: true,
            // others with functions at hand call them whatever they are told, and make up names for them (tried with DeepSeek on 2026-12-30)
            lines: p.api == Api::OpenAi,
            ..Self::default()
        }
    }
}

/// Texts by name, from one TOML file.
#[derive(Clone, Debug, PartialEq)]
struct Named(BTreeMap<String, String>);

#[derive(Clone, Debug, PartialEq)]
pub struct Prompts {
    main: String,
    tools: Named,
    notes: Named,
}

/// Without the lines that are only for the reader, and without the gaps they leave.
fn plain(text: &str) -> String {
    let mut out = String::new();
    for l in text.trim_start_matches('\u{feff}').lines().map(str::trim_end).filter(|l| !l.trim_start().starts_with("//")) {
        if !l.is_empty() || !(out.is_empty() || out.ends_with("\n\n")) {
            out += l;
            out.push('\n');
        }
    }
    out.trim_end().into()
}

/// "{{name}}" or "{{/name}}" on a line of its own: the name, and whether it is the end.
fn marker(line: &str) -> Option<(&str, bool)> {
    let name = line.trim().strip_prefix("{{")?.strip_suffix("}}")?.trim();
    Some(name.strip_prefix('/').map_or((name, false), |n| (n.trim(), true)))
}

/// Each part has to be one the program knows, and has to end.
fn check_parts(file: &str, text: &str, known: &[&str]) -> Result<()> {
    let mut open: Option<(&str, usize)> = None;
    for (n, l) in text.lines().enumerate().map(|(i, l)| (i + 1, l)).filter(|(_, l)| !l.trim_start().starts_with("//")) {
        match (marker(l), open) {
            (None, _) => {}
            (Some((name, _)), _) if !known.contains(&name) => bail!("{file}:{n}：未知标记 {{{{{name}}}}}，可用：{}", known.join("、")),
            (Some((name, false)), None) => open = Some((name, n)),
            (Some((name, false)), Some((o, at))) => bail!("{file}:{n}：{{{{{name}}}}} 之前缺少 {{{{/{o}}}}}（第 {at} 行开始）"),
            (Some((name, true)), Some((o, _))) if o == name => open = None,
            (Some((name, true)), _) => bail!("{file}:{n}：{{{{/{name}}}}} 没有对应的 {{{{{name}}}}}"),
        }
    }
    match open {
        Some((name, at)) => bail!("{file}:{at}：{{{{{name}}}}} 缺少 {{{{/{name}}}}}"),
        None => Ok(()),
    }
}

/// The text with those of its parts that apply.
pub fn pick(text: &str, applies: &[(&str, bool)]) -> String {
    let (mut out, mut hidden) = (String::new(), false);
    for l in text.lines() {
        match marker(l) {
            Some((_, true)) => hidden = false,
            Some((name, false)) => hidden = !applies.iter().any(|(n, on)| *n == name && *on),
            None if !hidden && !(l.is_empty() && out.ends_with("\n\n")) => {
                out += l;
                out.push('\n');
            }
            None => {}
        }
    }
    out.trim_end().into()
}

impl Named {
    /// `original`: names every line there can be, and counts for those that are missing.
    fn read(file: &str, text: &str, original: &str) -> Result<Self> {
        let all: BTreeMap<String, String> = toml::from_str(text).with_context(|| file.to_string())?;
        let mut out: BTreeMap<String, String> = toml::from_str(original).expect("the original is right");
        for (k, v) in all.into_iter().filter(|(k, _)| !GONE.contains(&k.as_str())) {
            let Some(old) = out.get_mut(&k) else { bail!("{file}：未知键 {k}，可用：{}", out.keys().cloned().collect::<Vec<_>>().join("、")) };
            *old = v;
        }
        Ok(Self(out))
    }

    fn get(&self, name: &str) -> &str {
        self.0.get(name).map_or("", |s| s.as_str())
    }
}

impl Default for Prompts {
    fn default() -> Self {
        Self::of(Api::OpenAi)
    }
}

impl Prompts {
    /// As delivered for providers of this make.
    pub fn of(api: Api) -> Self {
        Self::read(api.name(), api, |_, _| Ok(None)).expect("the originals are right")
    }

    /// With the number of seconds the model can look back, wherever they are spoken of.
    fn looking_back(mut self, seconds: u64) -> Self {
        for text in std::iter::once(&mut self.main).chain(self.tools.0.values_mut()) {
            *text = text.replace(LOOK_BACK, &seconds.to_string());
        }
        self
    }

    /// `text`: what the user has in a file of a folder, if there is one.
    fn read(provider: &str, api: Api, text: impl Fn(&str, &str) -> Result<Option<String>>) -> Result<Self> {
        let get = |folder: &str, all: &[Text], name: &str| anyhow::Ok(text(folder, name)?.unwrap_or_else(|| original(all, name).into()));
        let prompt = |folder: &str, all: &[Text], name: &str, parts: &[&str]| -> Result<String> {
            let (t, file) = (get(folder, all, name)?, format!("{folder}/{name}"));
            check_parts(&file, &t, parts)?;
            let t = plain(&t);
            if t.is_empty() { bail!("{file} 没有内容（// 开头的行是注释）") }
            Ok(t)
        };
        let named = |folder: &str, all: &[Text], name: &str| Named::read(&format!("{folder}/{name}"), &get(folder, all, name)?, original(all, name));
        let own = texts_for(api);
        Ok(Self {
            main: prompt(provider, own, "system.md", &[SMALL, TWICE, PRECISE, WORDS, NO_WORDS, ASK_FIRST, NOT_ADMIN, STREAMED, WHOLE, AHEAD, FILM, OPEN_TASK, NO_OPEN_TASK, MEMORY, CHINESE, ENGLISH, WIPE_ALONG, LINES, ASK_ONCE])?,
            tools: named(provider, own, "tools.toml")?,
            notes: named(provider, own, "notes.toml")?,
        })
    }

    pub fn main(&self, c: Case) -> String {
        let open = c.open_task && !c.whole;
        let base = pick(&self.main, &[(SMALL, c.small), (TWICE, c.twice), (PRECISE, c.precise), (WORDS, c.words), (NO_WORDS, !c.words), (ASK_FIRST, c.ask_first), (NOT_ADMIN, !c.elevated), (STREAMED, !c.whole), (WHOLE, c.whole), (AHEAD, c.whole && c.ahead), (FILM, c.film), (OPEN_TASK, open), (NO_OPEN_TASK, !open), (MEMORY, c.memory), (CHINESE, !c.english), (ENGLISH, c.english), (WIPE_ALONG, c.wipe_step), (LINES, c.lines), (ASK_ONCE, c.lines && c.ask_first)]);
        #[cfg(target_os = "macos")]
        if !cfg!(test) {
            let apps = crate::macos::start_menu::installed_apps_summary(40);
            return format!("{base}\n\n{}", macos_addendum(&apps));
        }
        base
    }

    /// What the model reads about one of its functions, or about a field of one.
    pub fn tool(&self, name: &str) -> &str {
        self.tools.get(name)
    }

    /// Words for a certain situation. `values`: what to put in for the names in braces.
    pub fn note(&self, name: &str, values: &[(&str, u64)]) -> String {
        values.iter().fold(self.notes.get(name).to_string(), |s, (k, v)| s.replace(&format!("{{{k}}}"), &v.to_string()))
    }
}

/// macOS-specific guidance appended to the system prompt at runtime so models use
/// native shortcuts, direct `open_app`, and disciplined batching instead of Windows idioms.
#[cfg(target_os = "macos")]
fn macos_addendum(apps: &str) -> String {
    let mut s = String::from(
        "Platform note (macOS, not Windows):\n\
- Use cmd shortcuts (cmd+c, cmd+v, cmd+l, cmd+t, cmd+w, cmd+q, cmd+a, cmd+z), the top menu bar, and top-left window traffic lights.\n\
- Prefer calling open_app(\"应用名\") directly to launch or switch to an app; do not click the Dock or open Spotlight to search for apps.\n\
- Keep batches disciplined: after clicking a tab, link, or search field, or opening an app or context menu, stop the batch and wait for the updated screen before acting on new elements.",
    );
    let trimmed = apps.trim();
    if !trimmed.is_empty() {
        s.push_str("\n- Installed macOS apps: ");
        s.push_str(trimmed);
    }
    s
}

/// The folder with the user's files.
pub struct Home(pub PathBuf);

fn dir_for_exe(exe: &Path, home: Option<&Path>) -> PathBuf {
    let parent = exe.parent().unwrap_or(Path::new(""));
    #[cfg(target_os = "macos")]
    if parent.file_name().is_some_and(|n| n == "MacOS")
        && let Some(contents) = parent.parent()
        && contents.file_name().is_some_and(|n| n == "Contents")
        && let Some(bundle) = contents.parent()
        && bundle.extension().is_some_and(|e| e == "app")
        && let Some(h) = home
    {
        return h.join("Library").join("Application Support").join("SayHand");
    }
    let _ = home;
    parent.to_path_buf()
}

impl Home {
    /// The one the program lies in (or `~/Library/Application Support/SayHand` when running from a macOS `.app` bundle).
    pub fn of_the_program() -> Result<Self> {
        let exe = std::env::current_exe().context("无法确定程序所在目录")?;
        let home = std::env::var_os("HOME").map(PathBuf::from);
        Ok(Self(dir_for_exe(&exe, home.as_deref())))
    }

    pub fn settings(&self) -> PathBuf {
        self.0.join(SETTINGS)
    }

    /// The program has begun here before. Whoever has deleted only the settings since then wants them as they are delivered.
    pub fn used(&self) -> bool {
        self.settings().exists() || self.0.join(ORIGINALS).join(SETTINGS).exists()
    }

    /// Write files that are missing, and the unedited defaults beside them. After an update, files the user never edited become the new ones, and so
    /// do the lines of the settings that were never changed. Returns what was done, for the user.
    pub fn prepare(&self) -> Result<Vec<String>> {
        let mut back = self.put(SETTINGS, SETTINGS_TEXT)?;
        for (folder, all) in [(Api::OpenAi.name(), &FOR_OPENAI[..]), (Api::DeepSeek.name(), &FOR_DEEPSEEK)] {
            back.extend(self.put_all(folder, all)?);
        }
        for (name, text) in GUIDES {
            let (at, text) = (self.0.join(name), text.replace("\r\n", "\n"));
            if read_text(&at).ok().as_ref() != Some(&text) {
                write_text(&at, &text)?;
            }
        }
        Ok(back)
    }

    /// A provider the user has named gets a folder of its own.
    pub fn prepare_for(&self, provider: &str, api: Api) -> Result<Vec<String>> {
        self.put_all(provider, texts_for(api))
    }

    fn put_all(&self, folder: &str, all: &[Text]) -> Result<Vec<String>> {
        let each: Result<Vec<_>> = all.iter().map(|(name, text)| self.put(&format!("{PROMPTS}/{folder}/{name}"), text)).collect();
        Ok(each?.concat())
    }

    fn put(&self, name: &str, text: &str) -> Result<Vec<String>> {
        let (own, original) = (self.0.join(name), self.0.join(ORIGINALS).join(name));
        let text = text.replace("\r\n", "\n");
        // what the last version that ran here was delivered with
        let before = original.exists().then(|| read_text(&original)).transpose()?;
        if !own.exists() {
            write_text(&own, &text)?;
            write_text(&original, &text)?;
            return Ok(vec![format!("已创建 {name}")]);
        }
        let mut done = vec![];
        if let Some(before) = before.filter(|b| *b != text) {
            let mine = read_text(&own)?;
            let mut new = if mine == before { text.clone() } else if name == SETTINGS { crate::config::renew(&mine, &before, &text) } else { mine.clone() };
            if name == SETTINGS {
                new = crate::config::as_they_talk(&mine, &before, new).map_err(anyhow::Error::msg)?;
            }
            if new != mine && mine != before {
                let aside = self.aside()?;
                std::fs::copy(&own, aside.join(name)).with_context(|| format!("无法写入 {}", aside.display()))?;
                done.push(format!("已更新 {name}，改过的设置保留，原文件在 {}", aside.display()));
            } else if new != mine {
                done.push(format!("已更新 {name}"));
            } else if mine != text {
                done.push(format!("{name} 有改动，未更新，新版在 {ORIGINALS}/{name}"));
            }
            if new != mine {
                write_text(&own, &new)?;
            }
        }
        write_text(&original, &text)?;
        Ok(done)
    }

    /// Only the part `lines` tells GPT how to write its steps, and up to 0.3.0 the prompt had none. One that the user edited then would leave GPT
    /// without any way to act, so it makes room for the one of this version. Returns what to tell them.
    pub fn replace_outdated(&self, provider: &str, api: Api) -> Result<Option<String>> {
        let (name, text) = (format!("{PROMPTS}/{provider}/system.md"), original(texts_for(api), "system.md"));
        let own = self.0.join(&name);
        let tells = |t: &str| t.lines().any(|l| marker(l) == Some((LINES, false)));
        if !tells(text) || !own.exists() || tells(&read_text(&own)?) {
            return Ok(None);
        }
        let aside = self.aside()?;
        let old = aside.join(&name);
        std::fs::create_dir_all(old.parent().expect("a file in a folder"))?;
        std::fs::rename(&own, &old).with_context(|| format!("无法移动 {}", own.display()))?;
        write_text(&own, &text.replace("\r\n", "\n"))?;
        let folder = aside.file_name().unwrap_or_default().to_string_lossy().into_owned();
        Ok(Some(t("提示词已更新，旧版移到了", "The prompt has been updated. Your old one is in").to_string() + " " + &folder))
    }

    /// A new folder for files that make room for others.
    fn aside(&self) -> Result<PathBuf> {
        let name = format!("backup-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"));
        // never one that is there already: what it holds would be lost
        let mut all = std::iter::once(name.clone()).chain((2..).map(|n| format!("{name}-{n}"))).map(|n| self.0.join(n));
        let aside = all.find(|p| !p.exists()).expect("there is always another number");
        std::fs::create_dir_all(&aside)?;
        Ok(aside)
    }

    /// Move the edited files to a backup folder and write the defaults again. Returns that folder.
    pub fn restore(&self) -> Result<PathBuf> {
        let aside = self.aside()?;
        for name in [SETTINGS, PROMPTS] {
            let own = self.0.join(name);
            if own.exists() {
                std::fs::rename(&own, aside.join(name)).with_context(|| format!("无法移动 {}", own.display()))?;
            }
        }
        self.prepare()?;
        Ok(aside)
    }

    /// What the provider in use is told.
    pub fn prompts(&self, cfg: &Config) -> Result<Prompts> {
        Ok(self.prompts_of(&cfg.provider.name, cfg.provider.api)?.looking_back(cfg.model.look_back_s))
    }

    /// Files that are missing are taken as they were delivered.
    fn prompts_of(&self, provider: &str, api: Api) -> Result<Prompts> {
        let dir = self.0.join(PROMPTS);
        let r = Prompts::read(provider, api, |folder, name| {
            let path = dir.join(folder).join(name);
            path.exists().then(|| read_text(&path)).transpose()
        });
        r.with_context(|| dir.display().to_string())
    }
}

/// A text file as an editor on Windows may have saved it.
pub fn read_text(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path).with_context(|| format!("无法读取 {}", path.display()))?;
    let text = String::from_utf8(bytes).ok().with_context(|| format!("{} 不是 UTF-8 编码", path.display()))?;
    Ok(text.trim_start_matches('\u{feff}').replace("\r\n", "\n"))
}

pub fn write_text(path: &Path, text: &str) -> Result<()> {
    std::fs::create_dir_all(path.parent().expect("a file in a folder"))?;
    // the mark at the start tells every editor how the letters are written
    std::fs::write(path, format!("\u{feff}{}", text.replace('\n', "\r\n"))).with_context(|| format!("无法写入 {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Case = Case { screens: true, small: true, parts: false, twice: false, precise: false, words: false, ask_first: true, elevated: false, whole: false, ahead: false, film: false, open_task: false, memory: true, records: true, english: false, short_wait: false, wipe_step: true, lines: false };

    fn folder(name: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("sayhand-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Home(dir)
    }

    #[test]
    fn parts_are_sent_only_when_they_apply() {
        let p = Prompts::default();
        let none = p.main(Case { elevated: true, ..Case::default() });
        let all = p.main(ALL);
        assert!(!none.contains("ask_confirm") && !none.contains("look_closer") && !none.contains("管理员"));
        assert!(all.contains("ask_confirm") && all.contains("look_closer") && all.contains("管理员"));
        for t in [&none, &all] {
            assert!(!t.contains("{{") && !t.contains("//") && !t.contains("\n\n\n"), "{t}");
        }
        assert_eq!(p.note("waiting", &[("seconds", 12)]), "你已经等屏幕 12 秒了。再写 wait，很久才会看下一眼；还要盯着，就写 look_again。");
    }

    /// Nobody who holds a key is told about what other people in the room may say, and the other way round.
    #[test]
    fn what_is_said_about_listening_fits_the_mode() {
        for api in [Api::OpenAi, Api::DeepSeek] {
            let p = Prompts::of(api);
            let (streamed, whole) = (p.main(ALL), p.main(Case { whole: true, ..ALL }));
            assert!(streamed.contains("实时听写") && streamed.contains("不用等") && !streamed.contains("说完了"), "{streamed}");
            assert!(!["实时听写", "0.6 秒", "另一位助手"].iter().any(|w| whole.contains(w)), "{whole}");
            assert!(whole.contains("按住一个键") && !streamed.contains("按住一个键"));
            let ahead = p.main(Case { whole: true, ahead: true, ..ALL });
            // GPT is told so in any case
            assert!(ahead.contains("退") && (api == Api::OpenAi || ahead.len() > whole.len()), "and that the beginning of a sentence may be enough");
        }
    }

    /// Who is told that everything is heard while a task is going on: only those for whom it is so.
    #[test]
    fn what_a_task_means_is_said_only_if_it_counts() {
        for api in [Api::OpenAi, Api::DeepSeek] {
            let p = Prompts::of(api);
            let on = Case { open_task: true, ..ALL };
            assert!(p.main(on).contains("lasting=true") && !p.main(ALL).contains("lasting=true"));
            // what was put off is over, or everybody in the room would still be heard
            assert!(p.main(ALL).contains("没有别的要做就 wait for=user") && !p.main(on).contains("没有别的要做就 wait for=user") && p.main(on).contains("没有别的要做就 done"));
            assert_eq!(p.main(Case { whole: true, ..on }), p.main(Case { whole: true, ..ALL }));
            assert!(p.note("still_open", &[("seconds", 70)]).contains(" 70 秒") && p.note("just_done", &[("seconds", 9)]).contains(" 9 秒") && !p.note("mouse_taken", &[]).is_empty() && p.note("hands_off", &[]).contains("reply"));
        }
    }

    /// It writes in the language of the settings, and only that one is named.
    #[test]
    fn it_writes_in_the_language_the_user_reads() {
        for api in [Api::OpenAi, Api::DeepSeek] {
            let p = Prompts::of(api);
            let (zh, en) = (p.main(ALL), p.main(Case { english: true, ..ALL }));
            assert!(zh.contains("用中文") && !zh.contains("用英文") && en.contains("用英文") && !en.contains("用中文"));
            assert!([&zh, &en].iter().all(|t| t.contains("明确要") && !t.contains("用户说什么语言")));
            assert!(!p.tool("ask_confirm").contains("语言"));
        }
    }

    /// Nobody is told to remember anything where nothing is kept.
    #[test]
    fn preferences_are_mentioned_where_there_are_any() {
        for api in [Api::OpenAi, Api::DeepSeek] {
            let p = Prompts::of(api);
            assert!(p.main(ALL).contains("remember") && !p.main(Case { memory: false, ..ALL }).contains("remember"));
            let n = p.note("remember", &[]);
            assert!(n.contains("add") && n.contains("remove") && n.contains("密码"), "{n}");
        }
    }

    /// DeepSeek writes names that do not exist now and then, so it gets to see how each step is written. What it copies has to be right.
    #[test]
    fn every_example_can_be_carried_out() {
        use crate::action::{Action, WaitFor, fields, steps};
        let p = Prompts::of(Api::DeepSeek);
        let t = p.main(Case { parts: true, twice: true, whole: true, ahead: true, film: true, ..ALL });
        let (mut kinds, mut all) = (std::collections::BTreeSet::new(), 0);
        for (i, _) in t.match_indices("{\"do\":") {
            // the first complete object from here on
            let list = format!("[{}", &t[i..]);
            let (one, whole) = steps(&list)[0];
            let f = fields(one).closed;
            let name = f["do"].as_str().unwrap().to_string();
            assert!(whole && Action::from_fields(&name, &f).is_some(), "{one}");
            kinds.insert(name);
            all += 1;
        }
        kinds.extend(["double_click", "right_click", "move"].into_iter().filter(|n| t.contains(n)).map(String::from));
        assert_eq!((kinds.len(), all > 20), (17, true), "{kinds:?}");
        // what is not named there is as good as forbidden
        let named = format!("{}{}", p.tool("act"), p.tool("act_film"));
        assert!(kinds.iter().all(|k| named.contains(k.as_str())));
        // whoever does not want to be looked back at: the model is not told that it could
        for (p, named) in [(&p, "\"watch\""), (&Prompts::default(), "watch x y")] {
            assert_eq!([true, false].map(|film| p.main(Case { film, lines: true, ..ALL }).contains(named)), [true, false], "{named}");
        }
        assert!(t.contains("look_closer") && Action::from_fields("wait", &fields(r#"{"do":"wait"}"#).closed) == Some(Action::Wait { on: WaitFor::Screen }));
        let other = Prompts::default().main(ALL);
        assert!(!other.contains("红圈") && !other.contains("\"do\""), "the other provider keeps its own words");
    }

    /// Wording that was removed on purpose and must not creep back in.
    #[test]
    fn the_prompt_describes_and_does_not_forbid() {
        for (t, most) in [(Prompts::default().main(ALL), 3900), (Prompts::of(Api::DeepSeek).main(Case { whole: true, twice: true, ..ALL }), 5700)] {
            for gone in ["绝不", "一律", "千万", "禁止", "dxdiag", "最多两次", "不要打开"] {
                assert!(!t.contains(gone), "{gone}");
            }
            assert!(t.chars().count() < most, "{}", t.chars().count());
        }
    }

    #[test]
    fn files_are_put_there_and_what_the_user_wrote_is_kept() {
        let h = folder("home");
        assert_eq!(h.prepare().unwrap().len(), 7);
        let read = |b: &str| h.prompts_of(b, Api::named(b).unwrap()).unwrap();
        assert_eq!((read("openai"), read("deepseek")), (Prompts::default(), Prompts::of(Api::DeepSeek)), "as they are delivered, line ends and all");
        let main = h.0.join(PROMPTS).join("deepseek").join("system.md");
        std::fs::write(&main, "// 说明\n你是小助手。\r\n{{small_image}}\n看不清就放大。\n{{/small_image}}\n").unwrap();
        assert!(h.prepare().unwrap().is_empty());
        let p = read("deepseek");
        assert_eq!((p.main(Case::default()), p.main(ALL)), ("你是小助手。".into(), "你是小助手。\n看不清就放大。".into()));
        assert_eq!(read("openai"), Prompts::default(), "each provider has its own");
        assert!(std::fs::read_to_string(h.0.join("defaults").join(PROMPTS).join("deepseek").join("system.md")).unwrap().contains("你坐在用户旁边"), "the original stays beside it");
        // one of them deleted: it comes back
        std::fs::remove_file(&main).unwrap();
        assert_eq!(h.prepare().unwrap(), ["已创建 prompts/deepseek/system.md"]);
        // a custom provider
        assert_eq!(h.prepare_for("cheap", Api::OpenAi).unwrap().len(), 3);
        assert!(h.prepare_for("cheap", Api::OpenAi).unwrap().is_empty() && h.prompts_of("cheap", Api::OpenAi).unwrap() == Prompts::default());
        // and all of them at once, with the old ones put aside
        std::fs::write(&main, "edited").unwrap();
        let aside = h.restore().unwrap();
        assert_eq!(std::fs::read_to_string(aside.join(PROMPTS).join("deepseek").join("system.md")).unwrap(), "edited");
        assert_eq!(read("deepseek"), Prompts::of(Api::DeepSeek));
        std::fs::remove_dir_all(&h.0).unwrap();
    }

    /// The folder as an earlier version left it.
    #[test]
    fn an_update_reaches_what_the_user_never_changed() {
        let h = folder("update");
        h.prepare().unwrap();
        let at = |name: &str| h.0.join(name);
        let old = SETTINGS_TEXT.replace("\r\n", "\n").replace("[live] ", "[live] # with the model that watches");
        // with a line that is gone by now
        let old = old.replace("\nlook_back_s = ", "\nquick = true\nlook_back_s = ");
        assert!(old.contains("\nquick = true"));
        let earlier = |own: &str| {
            write_text(&at("defaults/settings.toml"), &old).unwrap();
            write_text(&at(SETTINGS), own).unwrap();
        };
        // never edited: it is the new one, and nothing has to be kept
        earlier(&old);
        assert_eq!(h.prepare().unwrap(), ["已更新 settings.toml"]);
        assert_eq!(read_text(&at(SETTINGS)).unwrap(), SETTINGS_TEXT.replace("\r\n", "\n"));
        assert!(h.prepare().unwrap().is_empty());
        // edited: what the user chose stays, the rest is new, and the file as it was is kept
        earlier(&old.replace("pause_ms = 700 ", "pause_ms = 900 "));
        let said = h.prepare().unwrap();
        assert!(said.len() == 1 && said[0].contains("backup-"), "{said:?}");
        let c = crate::config::Config::load(&at(SETTINGS), None, None).unwrap();
        assert_eq!((c.live.pause_ms, c.model.look_back_s), (900, 0));
        let kept = std::fs::read_dir(&h.0).unwrap().filter_map(|e| read_text(&e.ok()?.path().join(SETTINGS)).ok()).filter(|t| t.contains("pause_ms = 900") && t.contains("\nquick = true")).count();
        assert_eq!(kept, 1);
        assert!(h.prepare().unwrap().is_empty());
        assert_ne!(h.aside().unwrap(), h.aside().unwrap(), "within the same second");
        // prompts: an edited one is left alone, and where the new one is is said
        for own in ["old", "mine"] {
            write_text(&at("defaults/prompts/openai/system.md"), "old").unwrap();
            write_text(&at("prompts/openai/system.md"), own).unwrap();
            let said = h.prepare().unwrap();
            assert!(said.len() == 1 && said[0].starts_with("已更新") == (own == "old"), "{said:?}");
            assert_eq!(read_text(&at("prompts/openai/system.md")).unwrap() == "mine", own == "mine");
        }
        std::fs::remove_dir_all(&h.0).unwrap();
    }

    /// Somebody has edited the prompt for GPT in a version that had no lines yet.
    #[test]
    fn a_prompt_that_does_not_say_how_to_act_makes_room_for_the_new_one() {
        let h = folder("outdated");
        h.prepare().unwrap();
        h.prepare_for("mine", Api::OpenAi).unwrap();
        for folder in ["openai", "mine"] {
            let api = Api::OpenAi;
            let own = h.0.join(PROMPTS).join(folder).join("system.md");
            let edited = format!("{}\n- 说话再短一点。", read_text(&own).unwrap());
            write_text(&own, &edited).unwrap();
            assert_eq!((h.replace_outdated(folder, api).unwrap(), read_text(&own).unwrap()), (None, edited), "edited in this version, it stays");
            write_text(&own, "你是小助手。用 act 动手。").unwrap();
            let said = h.replace_outdated(folder, api).unwrap().expect("it cannot be used");
            let aside = h.0.join(said.rsplit(' ').next().unwrap());
            assert_eq!(read_text(&aside.join(PROMPTS).join(folder).join("system.md")).unwrap(), "你是小助手。用 act 动手。");
            assert_eq!(h.prompts_of(folder, api).unwrap(), Prompts::default());
            assert_eq!(h.replace_outdated(folder, api).unwrap(), None);
        }
        // others act with functions, as they always have
        let own = h.0.join(PROMPTS).join("deepseek/system.md");
        write_text(&own, "你是小助手。").unwrap();
        assert_eq!((h.replace_outdated("deepseek", Api::DeepSeek).unwrap(), read_text(&own).unwrap()), (None, "你是小助手。".into()));
        std::fs::remove_dir_all(&h.0).unwrap();
    }

    #[test]
    fn mistakes_name_the_file_and_the_line() {
        let h = folder("wrong");
        h.prepare().unwrap();
        let wrong = |name: &str, text: &str| {
            let path = h.0.join(PROMPTS).join(name);
            std::fs::write(&path, text).unwrap();
            let e = format!("{:#}", h.prompts_of("deepseek", Api::DeepSeek).unwrap_err());
            std::fs::remove_file(&path).unwrap();
            assert!(e.contains(name), "{e}");
            e
        };
        assert!(wrong("deepseek/system.md", "a\n{{large_image}}\nb\n{{/large_image}}").contains(":2"));
        assert!(wrong("deepseek/system.md", "a\n{{small_image}}\nb").contains("{{/small_image}}"));
        assert!(wrong("deepseek/system.md", "a\n{{/small_image}}").contains(":2"));
        assert!(wrong("deepseek/system.md", "// nothing left\n").contains("//"));
        assert!(wrong("deepseek/tools.toml", "clik = \"a\"").contains("clik"));
        assert!(wrong("deepseek/tools.toml", "click = \"a\"\ndrag = b\n").contains("line 2"));
        assert!(wrong("deepseek/notes.toml", "waiting = 5").contains("string"));
        // but a line that an earlier version had is no mistake
        write_text(&h.0.join(PROMPTS).join("deepseek").join("notes.toml"), "long = \"a\"\nwatched = \"a\"\nmeant = \"a\"\nwaiting = \"b\"").unwrap();
        assert_eq!(h.prompts_of("deepseek", Api::DeepSeek).unwrap().note("waiting", &[]), "b");
        write_text(&h.0.join(PROMPTS).join("deepseek").join("tools.toml"), "quick_wait = \"a\"\nclick = \"b\"").unwrap();
        assert_eq!(h.prompts_of("deepseek", Api::DeepSeek).unwrap().tool("click"), "b");
        std::fs::write(h.0.join(PROMPTS).join("deepseek").join("notes.toml"), [0xC4, 0xE3]).unwrap();
        assert!(format!("{:#}", h.prompts_of("deepseek", Api::DeepSeek).unwrap_err()).contains("UTF-8"));
        std::fs::remove_dir_all(&h.0).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_app_bundle_uses_application_support() {
        let home = Path::new("/Users/tester");
        let app_exe = Path::new("/Applications/SayHand.app/Contents/MacOS/sayhand");
        assert_eq!(dir_for_exe(app_exe, Some(home)), home.join("Library/Application Support/SayHand"));
        let cli_exe = Path::new("/usr/local/bin/sayhand");
        assert_eq!(dir_for_exe(cli_exe, Some(home)), Path::new("/usr/local/bin"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_prompt_addendum_mentions_cmd_open_app_and_apps() {
        let text = macos_addendum("备忘录(Notes), 微信(WeChat)");
        assert!(text.contains("macOS") && text.contains("cmd+c") && text.contains("open_app("));
        assert!(text.contains("备忘录(Notes), 微信(WeChat)"));
        assert!(!Prompts::default().main(Case::default()).is_empty());
    }
}
