//! What is kept about the user, on this PC only: their preferences and what they want to be remembered, one short text that goes along with
//! every conversation, and for some days a sentence about everything that was done for them, which leaves the PC only when the model looks it
//! up. Both lie beside the keys and not beside the program, so the next version finds them.
//!
//! Who writes these sentences is asked in the background. Until the answer is there, what they are to be written from lies in a file of its
//! own, so nothing is lost if the program is closed or the service cannot be reached, and it goes as soon as it is written.
use crate::afterwards::Over;
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Days, Local, NaiveDate};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

/// So long all preferences together may be, in characters. They are read with every step.
pub const MOST: usize = 2000;
/// So much of the records is shown at a time, in characters.
const SHOWN: usize = 6000;
const PREFERENCES: &str = "preferences.txt";
/// Stands before every line of a preference but the first one.
const FURTHER: &str = "  ";
/// What is written down by a model is one short sentence. A preference that is longer than this is the user's own work.
const LONG: usize = 100;
const HISTORY: &str = "history";
const UNWRITTEN: &str = "unwritten";
/// What the user said about how they want things waits for so many days at most.
const WORDS_WAIT: u32 = 7;
const DATE: &str = "%Y-%m-%d";

/// How often the records in this folder were cleared since the program started.
static CLEARED: Mutex<BTreeMap<PathBuf, u64>> = Mutex::new(BTreeMap::new());

/// In these folders there is something of what whoever is at work still knows, whether it is on record or not.
static KNOWN: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// Something that is still to be written down.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unwritten {
    Words(Words),
    Task(Over),
}

/// What the user has said, and nothing else: whether there is something in it that they want from now on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Words {
    /// What they said earlier, only to understand the rest.
    pub before: String,
    pub words: String,
    /// The model at work has noticed something, so the user is told what became of it.
    pub noticed: bool,
}

#[derive(Clone, Debug)]
pub struct Memory {
    dir: PathBuf,
    /// 0: nothing is recorded.
    days: u32,
}

/// The beginning and the end of a text that is too long.
pub fn both_ends(s: &str, most: usize) -> String {
    let n = s.chars().count();
    if n <= most {
        return s.into();
    }
    let first = most * 2 / 3;
    let part = |from, n| s.chars().skip(from).take(n).collect::<String>();
    format!("{} … {}", part(0, first), part(n - (most - first), most))
}

/// This stands where a password or a key was.
pub const HIDDEN: &str = "[不记]";

/// Without passwords and keys, as far as they can be recognised.
pub fn hide(s: &str) -> String {
    static NAMED: LazyLock<Regex> = LazyLock::new(|| {
        let what = "密码|口令|验证码|密钥|passwords?|passcode|passwd|api ?keys?";
        Regex::new(&format!(r#"(?i)({what})((?:\s|是|为|就|叫|改成|设成|换成|等于|is|was|[:：=“”"'，,])*)([A-Za-z0-9!@#$%^&*_.\-]{{4,}}|[零〇一二两三四五六七八九幺]{{4,}})"#)).expect("a pattern")
    });
    // Chinese letters count as parts of a word, and a number may stand right behind one
    static KEYS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?-u:\b)(?:sk|pk|ghp|gho|github_pat|xox[a-z])[-_][A-Za-z0-9_\-*.]{8,}").expect("a pattern"));
    static CARDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?-u:\b)[0-9](?:[ -]?[0-9]){12,18}(?-u:\b)").expect("a pattern"));
    static LONG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z0-9_\-]{24,}").expect("a pattern"));
    let s = KEYS.replace_all(s, HIDDEN);
    let s = NAMED.replace_all(&s, |c: &regex::Captures| {
        // "password settings" is about passwords, "password is sesame" is one
        let one = !c[2].trim().is_empty() || c[3].chars().any(|c| !c.is_ascii_alphabetic());
        if one { format!("{}{}{HIDDEN}", &c[1], &c[2]) } else { c[0].to_string() }
    });
    let s = CARDS.replace_all(&s, HIDDEN);
    // letters and digits mixed at such a length are nothing anybody says
    LONG.replace_all(&s, |c: &regex::Captures| {
        let t = &c[0];
        let has = |f: fn(&char) -> bool| t.chars().filter(f).count();
        if has(char::is_ascii_digit) >= 4 && has(char::is_ascii_alphabetic) >= 4 { HIDDEN.to_string() } else { t.to_string() }
    })
    .into_owned()
}

/// What the user wants to be different about their preferences, as a model has understood it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Change {
    pub add: Vec<String>,
    /// Lines by their numbers, counted from 1.
    pub remove: Vec<usize>,
}

impl Change {
    /// One sentence in it that does not hold any more is no reason to throw away a long preference: those stay, for the user to change.
    /// Tells whether one was to go.
    pub fn spare_long(&mut self, old: &str) -> bool {
        let (all, n) = (items(old), self.remove.len());
        let long = |i: usize| all.iter().enumerate().any(|(at, l)| at + 1 == i && (l.contains('\n') || l.chars().count() > LONG));
        self.remove.retain(|&i| !long(i));
        self.remove.len() < n
    }
}

/// The new text, what was added and what was taken away. Whatever was not named stays as it is, letter by letter.
pub fn changed(old: &str, c: &Change) -> (String, Vec<String>, Vec<String>) {
    let (mut kept, mut gone, mut new) = (vec![], vec![], vec![]);
    for (i, l) in items(old).into_iter().enumerate() {
        if c.remove.contains(&(i + 1)) { gone.push(l) } else { kept.push(l) }
    }
    for l in c.add.iter().flat_map(|l| l.lines()) {
        let l = l.trim().trim_start_matches(['-', '*', '•', '·']).trim().trim_end_matches('。').to_string();
        // one that has something secret in it is of no use without it
        if l.is_empty() || hide(&l) != l || kept.contains(&l) {
            continue;
        }
        // taken away and put back is no change
        if let Some(i) = gone.iter().position(|g| *g == l) { drop(gone.remove(i)) } else { new.push(l.clone()) }
        kept.push(l);
    }
    (written(&kept), new, gone)
}

/// The preferences one by one, as they stand in the file. Each begins on a line of its own; what is indented by two spaces or a tab goes
/// on with the one before, and so do the empty lines in front of it.
pub fn items(text: &str) -> Vec<String> {
    let (mut all, mut empty) = (Vec::<String>::new(), 0);
    for l in text.lines().map(str::trim_end) {
        if l.is_empty() {
            empty += 1;
            continue;
        }
        match (all.last_mut(), l.strip_prefix(FURTHER).or_else(|| l.strip_prefix('\t'))) {
            (Some(one), Some(l)) => {
                one.push_str(&"\n".repeat(empty + 1));
                one.push_str(l);
            }
            _ => all.push(l.trim_start().into()),
        }
        empty = 0;
    }
    all
}

/// One of them, so that everybody sees how far it goes.
pub fn indented(one: &str) -> String {
    let lines = one.split('\n').enumerate().map(|(i, l)| if i == 0 || l.is_empty() { l.to_string() } else { format!("{FURTHER}{l}") });
    lines.collect::<Vec<_>>().join("\n")
}

/// How they stand in the file.
pub fn written(items: &[String]) -> String {
    items.iter().map(|i| indented(i)).collect::<Vec<_>>().join("\n")
}

/// How long they are, as the user has written them: the page counts the same, and what the file needs to tell them apart is nobody's text.
pub fn size(items: &[String]) -> usize {
    items.iter().map(|i| i.chars().count() + 1).sum::<usize>().saturating_sub(1)
}

/// What is used of a file: the first `MOST` characters, if somebody has written more into it.
pub fn used(file: &str) -> String {
    let mut left = MOST;
    let mut all = vec![];
    for i in items(file) {
        let part: String = i.chars().take(left).collect();
        if part.is_empty() {
            break;
        }
        left = left.saturating_sub(i.chars().count() + 1);
        all.push(part.trim_end().to_string());
    }
    written(&all)
}

/// What the user has made of them in the window. `was`: what stood there when they began; what has been written down or taken away by
/// somebody else since then is `there` by now, and stays so.
pub fn merged(was: &[String], now: &[String], there: &[String]) -> Vec<String> {
    let kept = now.iter().filter(|l| there.contains(l) || !was.contains(l));
    kept.chain(there.iter().filter(|l| !was.contains(l) && !now.contains(l))).cloned().collect()
}

impl Memory {
    /// Where the keys are.
    pub fn usual(days: u32) -> Option<Self> {
        Some(Self::at(crate::key::Safe::usual()?.folder(), days))
    }

    pub fn at(dir: &Path, days: u32) -> Self {
        Self { dir: dir.into(), days }
    }

    pub fn records(&self) -> bool {
        self.days > 0
    }

    // ---- preferences ----

    /// Empty: there are none.
    pub fn preferences(&self) -> String {
        crate::prompts::read_text(&self.dir.join(PREFERENCES)).map(|t| t.trim().into()).unwrap_or_default()
    }

    /// Tells whether the file has changed. None: there is none.
    pub fn stamp(&self) -> Option<(SystemTime, u64)> {
        let f = std::fs::metadata(self.dir.join(PREFERENCES)).ok()?;
        Some((f.modified().ok()?, f.len()))
    }

    /// `text`: as it is to stand in the file.
    pub fn set_preferences(&self, text: &str) -> Result<()> {
        let (all, path) = (items(text), self.dir.join(PREFERENCES));
        if all.is_empty() {
            return match std::fs::remove_file(&path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).with_context(|| format!("无法删除 {}", path.display())),
                _ => Ok(()),
            };
        }
        let n = size(&all);
        // somebody may have written more into the file; then it can only become less
        if n > MOST && n > size(&items(&self.preferences())) {
            bail!("自定义指令最长 {MOST} 字，现在 {n} 字");
        }
        std::fs::create_dir_all(&self.dir)?;
        // whoever reads it at this moment gets the old one or the new one, never half of it
        let part = path.with_extension("part");
        crate::prompts::write_text(&part, &written(&all))?;
        std::fs::rename(&part, &path).with_context(|| format!("无法写入 {}", path.display()))
    }

    // ---- what was done ----

    fn file(&self, day: NaiveDate) -> PathBuf {
        self.dir.join(HISTORY).join(format!("{}.jsonl", day.format(DATE)))
    }

    /// The first day that is still kept. Whatever is recorded stays for at least so many times 24 hours.
    fn first(&self, today: NaiveDate) -> NaiveDate {
        today.checked_sub_days(Days::new(self.days.into())).unwrap_or(NaiveDate::MIN)
    }

    /// All days there is something about, whether they are too old or not. Only our own files count.
    fn all_days(&self) -> Vec<NaiveDate> {
        let files = std::fs::read_dir(self.dir.join(HISTORY)).into_iter().flatten().flatten();
        let mut all: Vec<_> = files.filter_map(|f| NaiveDate::parse_from_str(f.file_name().to_str()?.strip_suffix(".jsonl")?, DATE).ok()).collect();
        all.sort();
        all
    }

    /// The days that can be looked up, oldest first.
    pub fn days(&self, today: NaiveDate) -> Vec<NaiveDate> {
        let first = self.first(today);
        let waiting = self.unwritten().into_iter().filter_map(|(_, u)| if let Unwritten::Task(t) = u { t.day() } else { None });
        let all: BTreeSet<_> = self.all_days().into_iter().chain(waiting).filter(|d| self.records() && *d >= first).collect();
        all.into_iter().collect()
    }

    /// Delete what is too old.
    pub fn drop_old(&self, today: NaiveDate) {
        let first = self.first(today);
        for d in self.all_days().into_iter().filter(|d| !self.records() || *d < first) {
            let _ = std::fs::remove_file(self.file(d));
        }
        let words = today.checked_sub_days(Days::new(WORDS_WAIT.into())).unwrap_or(NaiveDate::MIN);
        for (path, u) in self.unwritten() {
            let old = match u {
                Unwritten::Task(t) => !self.records() || t.day().is_none_or(|d| d < first),
                Unwritten::Words(_) => written_on(&path).is_none_or(|d| d < words),
            };
            if old {
                self.take(&path);
            }
        }
    }

    /// There is something to clear.
    pub fn any(&self) -> bool {
        !self.all_days().is_empty() || !self.unwritten().is_empty() || KNOWN.lock().unwrap().contains(&self.dir)
    }

    /// Whoever is at work knows what was done, even if nothing is ever written about it.
    pub fn known(&self) {
        KNOWN.lock().unwrap().insert(self.dir.clone());
    }

    /// Forget everything that was done, and tell whoever is at work.
    pub fn clear(&self) -> Result<()> {
        for f in self.all_days().into_iter().map(|d| self.file(d)).chain(self.unwritten().into_iter().map(|u| u.0)) {
            // it may just have been written down
            if let Err(e) = std::fs::remove_file(&f) && e.kind() != std::io::ErrorKind::NotFound {
                return Err(e).with_context(|| format!("无法删除 {}", f.display()));
            }
        }
        KNOWN.lock().unwrap().remove(&self.dir);
        *CLEARED.lock().unwrap().entry(self.dir.clone()).or_default() += 1;
        Ok(())
    }

    /// Goes up with every clearing: whoever is at work forgets what it knows of the records, too.
    pub fn cleared(&self) -> u64 {
        CLEARED.lock().unwrap().get(&self.dir).copied().unwrap_or(0)
    }

    // ---- what is still to be written ----

    /// Keep it until it is written.
    pub fn put(&self, u: &Unwritten) -> Result<()> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // in the order in which they came, also in two programs at the same time
        let name = format!("{}-{:04}-{}.json", Local::now().timestamp_millis(), NEXT.fetch_add(1, Ordering::Relaxed) % 10_000, std::process::id());
        self.put_at(&self.dir.join(UNWRITTEN).join(name), u)
    }

    pub fn put_at(&self, path: &Path, u: &Unwritten) -> Result<()> {
        std::fs::create_dir_all(self.dir.join(UNWRITTEN))?;
        let part = path.with_extension("part");
        std::fs::write(&part, serde_json::to_string(u)?).with_context(|| format!("无法写入 {}", part.display()))?;
        std::fs::rename(&part, path).with_context(|| format!("无法写入 {}", path.display()))
    }

    /// Everything that is still to be written, oldest first.
    pub fn unwritten(&self) -> Vec<(PathBuf, Unwritten)> {
        let files = std::fs::read_dir(self.dir.join(UNWRITTEN)).into_iter().flatten().flatten().map(|f| f.path());
        let mut all: Vec<_> = files.filter(|p| p.extension().is_some_and(|e| e == "json")).filter_map(|p| Some((serde_json::from_slice(&std::fs::read(&p).ok()?).ok()?, p))).map(|(u, p)| (p, u)).collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    }

    /// It is written now. False: somebody else was faster, or the user has cleared everything, and it is not to be written any more.
    pub fn take(&self, path: &Path) -> bool {
        std::fs::remove_file(path).is_ok()
    }

    /// One sentence about a task that is over.
    pub fn record(&self, t: &Over, did: &str) -> Result<()> {
        let Some(day) = t.day().filter(|_| self.records()) else { return Ok(()) };
        if !self.file(day).exists() {
            self.drop_old(day);
        }
        let mut line = json!({"from": t.from, "to": t.to});
        if let Some(n) = &t.name {
            line["name"] = json!(hide(n));
        }
        line["did"] = json!(hide(did.trim()));
        std::fs::create_dir_all(self.dir.join(HISTORY))?;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(self.file(day))?;
        f.write_all(format!("{line}\n").as_bytes())?;
        Ok(())
    }

    /// What was done on these days, for the model; the newest of it if there is too much.
    pub fn told(&self, from: NaiveDate, to: NaiveDate, today: NaiveDate) -> String {
        let (from, to) = (from.min(to), from.max(to));
        let kept = self.days(today);
        let mut all: Vec<(String, String)> = vec![];
        for d in kept.iter().filter(|d| (from..=to).contains(*d)) {
            let text = std::fs::read(self.file(*d)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            // in a version that only some have tried, what the model had to say about a record stands on a line of its own
            let (notes, records): (Vec<Value>, Vec<Value>) = text.lines().filter_map(|l| serde_json::from_str(l).ok()).partition(|v: &Value| v["about"].is_string());
            let note = |v: &Value| notes.iter().rfind(|n| n["about"] == v["id"]).and_then(|n| n["note"].as_str()).unwrap_or("").to_string();
            all.extend(records.iter().map(|v| (v["from"].as_str().unwrap_or("").into(), in_words(v, &note(v)))));
        }
        for (_, u) in self.unwritten() {
            if let Unwritten::Task(t) = u && t.day().is_some_and(|d| kept.contains(&d) && (from..=to).contains(&d)) {
                let v = json!({"from": t.from, "to": t.to, "name": t.name, "said": t.said, "steps": t.steps.len(), "ending": t.ending});
                all.push((t.from, in_words(&v, "")));
            }
        }
        // what is written later stands further down in the file
        all.sort_by(|a, b| a.0.cmp(&b.0));
        let all: Vec<String> = all.into_iter().map(|l| l.1).collect();
        let days = |all: &[NaiveDate]| all.iter().map(|d| d.format(DATE).to_string()).collect::<Vec<_>>().join(", ");
        let there = if kept.is_empty() { "nothing has been recorded yet".into() } else { format!("there are records of {}", days(&kept)) };
        if all.is_empty() {
            return format!("no records from {} to {}; {there}, older ones are deleted after {} days", from.format(DATE), to.format(DATE), self.days);
        }
        let (mut room, mut first) = (SHOWN, all.len());
        while first > 0 && all[first - 1].chars().count() <= room {
            first -= 1;
            room -= all[first].chars().count();
        }
        let left = if first > 0 { format!("\n({first} earlier ones are left out; ask for fewer days to see them)") } else { String::new() };
        format!("what the user did with you, oldest first. This is what was, nobody asks for any of it now:{left}\n{}", all[first..].join("\n"))
    }
}

/// The day on which such a file was made.
fn written_on(path: &Path) -> Option<NaiveDate> {
    let ms = path.file_name()?.to_str()?.split('-').next()?.parse().ok()?;
    Some(DateTime::from_timestamp_millis(ms)?.with_timezone(&Local).date_naive())
}

/// One record as a line for the model. What was done is one sentence; without it there is what is known of the task: it was recorded by
/// version 0.2, or nothing has been written about it yet. `note`: what stands elsewhere about it.
fn in_words(v: &Value, note: &str) -> String {
    let s = |k: &str| v[k].as_str().unwrap_or("");
    if let Some(did) = v["did"].as_str() {
        let name = if s("name").is_empty() { String::new() } else { format!(", {}", s("name")) };
        return format!("- {} to {}{name}: {}", s("from"), s("to").split(' ').next_back().unwrap_or(""), did.replace('\n', " / "));
    }
    let list = |k: &str| v[k].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>();
    let mut out = format!("- {} to {}. The user said: {}.", s("from"), s("to").split(' ').next_back().unwrap_or(""), s("said").replace('\n', " / "));
    let mut add = |what: &str, text: String| if !text.is_empty() { out += &format!(" {what}: {}.", text.replace('\n', " / ")) };
    add("You called it", s("name").into());
    add("In short", note.trim_end_matches(['.', '。']).into());
    add("You opened", list("opened").join(", "));
    add("You noted", list("notes").join("; "));
    add("You answered", list("answers").join("; "));
    let steps = v["steps"].as_u64().unwrap_or(0);
    out + &format!(" {steps} step{}. {}", if steps == 1 { "" } else { "s" }, s("ending"))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use chrono::TimeZone;

    /// A folder that is gone with this.
    pub struct Folder(pub PathBuf);

    impl Folder {
        pub fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("sayhand-memory-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            Self(dir)
        }
        pub fn memory(&self, days: u32) -> Memory {
            Memory::at(&self.0, days)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn day(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, DATE).unwrap()
    }

    fn at(d: &str, h: u32) -> DateTime<Local> {
        Local.from_local_datetime(&day(d).and_hms_opt(h, 5, 0).unwrap()).unwrap()
    }

    fn over(d: &str, h: u32, said: &str) -> Over {
        Over::new(at(d, h), at(d, h + 1), None, said, vec!["opened Excel".into(); 1], vec![], "It was finished.")
    }

    /// A record as version 0.2 wrote it.
    fn old(d: &str, said: &str) -> String {
        json!({"id": "1", "from": format!("{d} 08:05"), "to": format!("{d} 09:05"), "said": said, "name": "比较价格", "opened": ["Google Chrome"], "steps": 3, "notes": ["第二家 30 元"], "answers": [], "ending": "It was finished."}).to_string() + "\n"
    }

    #[test]
    fn preferences_are_one_short_text() {
        let f = Folder::new("preferences");
        let m = f.memory(7);
        assert_eq!(m.preferences(), "");
        m.set_preferences("").unwrap();
        m.set_preferences(" 少说话\r\n以后别开 Edge\r\n\r\n").unwrap();
        assert_eq!(m.preferences(), "少说话\n以后别开 Edge");
        let e = m.set_preferences(&"字".repeat(MOST + 1)).unwrap_err().to_string();
        assert!(e.contains("2000") && e.contains("2001"), "{e}");
        assert_eq!(m.preferences(), "少说话\n以后别开 Edge", "and the old ones stay");
        m.set_preferences(&"字".repeat(MOST)).unwrap();
        assert_eq!(m.preferences().chars().count(), MOST);
        // whoever clears the records does not want to be asked everything again
        m.clear().unwrap();
        assert!(!m.preferences().is_empty());
        m.set_preferences(" \n").unwrap();
        assert!(m.preferences().is_empty() && !f.0.join(PREFERENCES).exists());
    }

    #[test]
    fn one_preference_may_have_several_paragraphs() {
        let all = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // as they have always been written, by us and by hand
        assert_eq!(items("少说话\r\n以后别开 Edge\r\n\r\n 多等我确认 \n"), all(&["少说话", "以后别开 Edge", "多等我确认"]));
        assert_eq!(items("　　全角空格开头\n　　还是另一条"), all(&["全角空格开头", "还是另一条"]));
        assert_eq!(items("  第一条前面多了空格\n\n"), all(&["第一条前面多了空格"]));
        assert_eq!(items("周报：\n\t先写结论\n\n  再写数据\n少说话"), all(&["周报：\n先写结论\n\n再写数据", "少说话"]));
        // whatever is in them, they come back as they were
        let long = all(&["周报这样写：\n- 结论\n  - 只写三条\n\n\n\t附上 https://example.com/a?b=c#d", "少说话", "- 以减号开头\n1. 数字"]);
        assert_eq!(items(&written(&long)), long);
        assert_eq!(written(&long[..1]), "周报这样写：\n  - 结论\n    - 只写三条\n\n\n  \t附上 https://example.com/a?b=c#d");
        // the indents are not the user's
        assert_eq!((size(&all(&["ab\ncd", "😀"])), size(&[])), (7, 0));
        let f = Folder::new("paragraphs");
        let m = f.memory(7);
        let full = ["字\n".repeat(MOST / 2 - 1).trim().to_string(), "字".to_string()];
        m.set_preferences(&written(&full)).unwrap();
        assert_eq!(items(&m.preferences()), full);
        assert!(size(&full) <= MOST && m.preferences().chars().count() > MOST);
    }

    #[test]
    fn of_a_file_that_is_too_long_the_first_part_is_used() {
        assert_eq!(used("少说话\n\n说人话"), "少说话\n说人话");
        let (a, b) = ("甲".repeat(MOST - 6), "乙乙\n乙乙乙乙".to_string());
        assert_eq!(items(&used(&written(&[a.clone(), b, "丙".into()]))), [a.clone(), "乙乙\n乙乙".into()]);
        assert_eq!(size(&items(&used(&written(&[a.clone(), "乙".repeat(9)])))), MOST);
        assert_eq!(used(&"丁".repeat(MOST + 5)).chars().count(), MOST);
        let f = Folder::new("too-long");
        let m = f.memory(7);
        std::fs::create_dir_all(&f.0).unwrap();
        std::fs::write(f.0.join(PREFERENCES), written(&[a.clone(), "乙".repeat(20), "少说话".into()])).unwrap();
        // it can become less, step by step, but not more
        assert!(m.set_preferences(&written(&[a.clone(), "乙".repeat(20), "少说话！".into()])).is_err());
        m.set_preferences(&written(&[a.clone(), "乙".repeat(20)])).unwrap();
        m.set_preferences(&a).unwrap();
        assert_eq!(items(&m.preferences()), [a]);
    }

    #[test]
    fn what_came_meanwhile_stays_when_the_user_changes_something() {
        let all = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let m = |was: &[&str], now: &[&str], there: &[&str]| merged(&all(was), &all(now), &all(there));
        assert_eq!(m(&["甲", "乙"], &["甲", "乙！"], &["甲", "乙"]), ["甲", "乙！"]);
        assert_eq!(m(&["甲", "乙"], &["乙"], &["甲", "乙", "丙"]), ["乙", "丙"], "written down meanwhile");
        assert_eq!(m(&["甲", "乙"], &["甲", "乙", "丁"], &["乙"]), ["乙", "丁"], "taken away meanwhile");
        assert_eq!(m(&["甲"], &["甲", "丙"], &["甲", "丙"]), ["甲", "丙"]);
        assert!(m(&["甲"], &[], &["甲"]).is_empty());
    }

    #[test]
    fn only_what_is_named_changes() {
        let old = "少说话\n以后别开 Edge\n\n多等我确认";
        let change = |add: &[&str], remove: &[usize]| changed(old, &Change { add: add.iter().map(|s| s.to_string()).collect(), remove: remove.to_vec() });
        let all = |s: &[&str]| s.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(change(&[], &[]), ("少说话\n以后别开 Edge\n多等我确认".into(), vec![], vec![]));
        assert_eq!(change(&["- 多说几句。", " "], &[1]), ("以后别开 Edge\n多等我确认\n多说几句".into(), all(&["多说几句"]), all(&["少说话"])));
        assert_eq!(change(&["少说话"], &[3, 9, 0]), ("少说话\n以后别开 Edge".into(), vec![], all(&["多等我确认"])), "it is there already, and there is no ninth");
        assert_eq!(change(&["少说话"], &[1]).1.len() + change(&["少说话"], &[1]).2.len(), 0, "taken away and put back");
        assert_eq!(change(&["我的密码是 hunter2", "说人话"], &[]).1, all(&["说人话"]));
        assert_eq!(change(&[], &[1, 2, 3]).0, "");
        assert_eq!(changed("", &Change { add: all(&["说人话"]), remove: vec![1] }), ("说人话".into(), all(&["说人话"]), vec![]));
    }

    #[test]
    fn a_long_one_is_only_changed_by_the_user() {
        let old = written(&["少说话".into(), "周报：\n先写结论".into(), "字".repeat(LONG), "字".repeat(LONG + 1)]);
        let spared = |remove: &[usize]| {
            let mut c = Change { add: vec![], remove: remove.to_vec() };
            (c.spare_long(&old), c.remove)
        };
        assert_eq!(spared(&[1, 3]), (false, vec![1, 3]));
        assert_eq!(spared(&[1, 2, 4, 9]), (true, vec![1, 9]));
    }

    #[test]
    fn passwords_and_keys_are_not_kept() {
        for s in [
            "帮我登录，密码是 hunter2!", "密码：一二三四五六", "验证码482913", "my password is Tr0ub4dor", "把 key 换成 sk-proj-Ab12_cd34EF",
            "卡号6222 0212 3456 7890 123", "填 ghp_a1B2c3D4e5F6g7H8", "填 a1B2c3D4e5F6g7H8i9J0k1L2m3",
        ] {
            let h = hide(s);
            assert!(h.contains("[不记]"), "{s} -> {h}");
            for secret in ["hunter2", "一二三四", "482913", "Tr0ub4dor", "Ab12", "3456", "a1B2"] {
                assert!(!h.contains(secret), "{s} -> {h}");
            }
        }
        for s in ["比较三家显卡的价格", "忘记密码怎么办", "打开 RTX 5090 的页面", "改一下密码设置", "电话 13800138000", "open the password settings", "2026-12-27 的会议", "看 this-is-a-rather-long-name-of-a-file"] {
            assert_eq!(hide(s), s);
        }
    }

    #[test]
    fn what_was_done_is_there_for_some_days() {
        let f = Folder::new("history");
        let m = f.memory(7);
        let today = day("2026-12-27");
        assert!(m.told(today, today, today).starts_with("no records from 2026-12-27 to 2026-12-27; nothing has been recorded yet"));
        for (d, said) in [("2026-12-19", "太久以前"), ("2026-12-20", "一周前"), ("2026-12-26", "昨天的事"), ("2026-12-27", "今天的事")] {
            m.record(&over(d, 14, "原话"), said).unwrap();
        }
        assert_eq!(m.days(today), [day("2026-12-20"), day("2026-12-26"), today]);
        assert!(!m.file(day("2026-12-19")).exists() && m.file(day("2026-12-20")).exists(), "the first record of a day clears up");
        let yesterday = m.told(day("2026-12-26"), day("2026-12-26"), today);
        assert!(yesterday.contains("- 2026-12-26 14:05 to 15:05: 昨天的事") && !yesterday.contains("原话") && !yesterday.contains("今天的事"), "{yesterday}");
        let both = m.told(today, day("2026-12-26"), today);
        assert!(both.find("昨天的事").unwrap() < both.find("今天的事").unwrap(), "in the order in which it was, whichever day was named first");
        let none = m.told(day("2026-12-22"), day("2026-12-23"), today);
        assert!(none.contains("2026-12-20, 2026-12-26, 2026-12-27") && none.contains("after 7 days"), "{none}");
        // what is too old is not told, even if nobody has cleared up yet
        assert!(m.told(day("2026-12-20"), day("2026-12-20"), day("2026-12-28")).starts_with("no records"));
        assert!(m.any());
        let before = m.cleared();
        m.clear().unwrap();
        assert!(!m.any() && m.cleared() > before && f.memory(3).cleared() == m.cleared());
    }

    #[test]
    fn a_record_is_one_sentence() {
        let f = Folder::new("record");
        let (m, d) = (f.memory(7), "2026-12-27");
        std::fs::create_dir_all(f.0.join(HISTORY)).unwrap();
        std::fs::write(m.file(day(d)), old(d, "旧版记的")).unwrap();
        let t = Over { name: Some("填报价".into()), ..over(d, 9, "把三家报价填进表里") };
        m.record(&t, "表存成了 报价.xlsx，\n还差第三家。密码是 hunter2").unwrap();
        // written later, but done before
        m.record(&over(d, 7, "早上的"), "早上的事").unwrap();
        let t = m.told(day(d), day(d), day(d));
        let lines: Vec<&str> = t.lines().filter(|l| l.starts_with("- ")).collect();
        assert_eq!(lines.len(), 3, "{t}");
        assert!(lines[0].ends_with(": 早上的事") && lines[2].contains("09:05 to 10:05, 填报价: 表存成了 报价.xlsx， / 还差第三家") && !t.contains("hunter2"), "{t}");
        assert!(["旧版记的", "You called it: 比较价格.", "You opened: Google Chrome.", "第二家 30 元", "3 steps"].iter().all(|w| lines[1].contains(w)), "those from before can still be read: {t}");
        // a day with a lot of tasks shows the newest, and says so
        for n in 0..100 {
            m.record(&over(d, 10, ""), &format!("第{n}件：{}", "字".repeat(100))).unwrap();
        }
        let t = m.told(day(d), day(d), day(d));
        assert!(t.chars().count() < SHOWN + 300 && t.contains("第99件") && !t.contains("第1件") && t.contains("earlier ones are left out"), "{}", t.chars().count());
        // a line that was cut off when the power went does not spoil the rest
        std::fs::OpenOptions::new().append(true).open(m.file(day(d))).unwrap().write_all(b"{\"from\": \"2026").unwrap();
        assert!(m.told(day(d), day(d), day(d)).contains("第99件"));
    }

    #[test]
    fn what_is_unwritten_waits_and_can_be_looked_up() {
        let f = Folder::new("unwritten");
        let (m, d) = (f.memory(7), "2026-12-27");
        let (task, words) = (Unwritten::Task(over(d, 9, "把三家报价填进表里")), Unwritten::Words(Words { before: String::new(), words: "以后少说话".into(), noticed: true }));
        m.put(&task).unwrap();
        m.put(&words).unwrap();
        assert_eq!(m.unwritten().into_iter().map(|u| u.1).collect::<Vec<_>>(), [task.clone(), words], "in the order in which they came");
        assert_eq!(m.days(day(d)), [day(d)]);
        let t = m.told(day(d), day(d), day(d));
        assert!(t.contains("2026-12-27 09:05 to 10:05. The user said: 把三家报价填进表里. 1 step. It was finished.") && !t.contains("少说话"), "{t}");
        // only one can say that it is written
        let first = m.unwritten()[0].0.clone();
        assert!(m.take(&first) && !m.take(&first) && m.unwritten().len() == 1);
        // cleared in the meantime
        let last = m.unwritten()[0].0.clone();
        m.clear().unwrap();
        assert!(!m.take(&last) && !m.any());
        // what nobody could write for days goes; what is no file of ours stays
        m.put(&task).unwrap();
        std::fs::write(f.0.join(UNWRITTEN).join("mine.json"), "{}").unwrap();
        m.drop_old(day("2027-01-03"));
        assert_eq!(m.unwritten().len(), 1);
        m.drop_old(day("2027-01-04"));
        assert!(m.unwritten().is_empty() && f.0.join(UNWRITTEN).join("mine.json").exists());
        let now = Local::now().date_naive();
        m.put(&Unwritten::Words(Words::default())).unwrap();
        m.drop_old(now + Days::new(7));
        assert_eq!(m.unwritten().len(), 1);
        m.drop_old(now + Days::new(8));
        assert!(m.unwritten().is_empty());
        // there is something to forget although nothing was worth a sentence
        assert!(!m.any());
        m.known();
        assert!(m.any() && !Folder::new("elsewhere").memory(7).any());
        m.clear().unwrap();
        assert!(!m.any());
    }

    #[test]
    fn no_days_means_no_records() {
        let f = Folder::new("none");
        let (d, today) = ("2026-12-27", day("2026-12-27"));
        f.memory(7).record(&over(d, 9, ""), "之前的").unwrap();
        let m = f.memory(0);
        m.record(&over(d, 9, ""), "不记").unwrap();
        assert!(m.days(today).is_empty() && m.any() && !std::fs::read_to_string(m.file(today)).unwrap().contains("不记"));
        m.drop_old(today);
        assert!(!m.any(), "and those from before are gone");
        // nothing but our own files is touched
        std::fs::write(f.0.join(HISTORY).join("mine.txt"), "x").unwrap();
        m.drop_old(today);
        m.clear().unwrap();
        assert!(f.0.join(HISTORY).join("mine.txt").exists());
    }
}
