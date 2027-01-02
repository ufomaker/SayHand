//! One JSONL file per run. Speech and typed text are replaced by their length unless `log.text` is on. Old files are deleted by age and
//! by their total size; nothing but the files of this module is ever touched.
use crate::config;
use anyhow::Result;
use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::io::Write;
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

/// A run that lasts goes on in another file after this many bytes, so that its beginning can be deleted too.
const PART: u64 = 16 << 20;
/// How often a long run looks for old files again.
const TIDY: Duration = Duration::from_secs(6 * 3600);

/// Beside the logs: where the program has crashed.
const CRASHES: &str = "crashes.jsonl";
/// Beside the logs: why a sign-in with ChatGPT did not work. There may be no run yet whose log it could go into.
const SIGN_IN: &str = "sign-in.jsonl";
/// More than this about crashes or sign-ins helps nobody.
const MOST: u64 = 1 << 20;
static CRASHES_IN: Mutex<Option<PathBuf>> = Mutex::new(None);

/// From now on every crash of any thread is written into this folder, and on the disk, before anything else happens. Nobody sees what a
/// program without a terminal prints. What happens otherwise stays as it is.
fn keep_crashes(dir: &Path) {
    let Ok(mut to) = CRASHES_IN.lock() else { return };
    let first = to.replace(dir.join(CRASHES)).is_none();
    drop(to);
    if !first {
        return;
    }
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        let text = p.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.payload().downcast_ref::<String>().map(|s| no_contents(s)));
        crashed(&text.unwrap_or_default(), p.location().map(|l| l.to_string()));
        before(p);
    }));
}

fn crashed(what: &str, place: Option<String>) {
    let thread = std::thread::current();
    let v = json!({"at": chrono::Local::now().format("%FT%T%.3f").to_string(), "version": env!("CARGO_PKG_VERSION"), "thread": thread.name(), "place": place, "what": what});
    let Some(path) = CRASHES_IN.try_lock().ok().and_then(|p| p.clone()) else { return };
    add(&path, &v);
}

/// One more line in a file that does not grow for ever.
fn add(path: &Path, v: &Value) {
    let full = std::fs::metadata(path).is_ok_and(|m| m.len() > MOST);
    if let Ok(mut f) = OpenOptions::new().create(true).write(true).append(!full).truncate(full).open(path) {
        let _ = f.write_all(format!("{v}\n").as_bytes()).and_then(|()| f.sync_all());
    }
}

/// A sign-in with ChatGPT did not work. `why` comes from us, from Windows or from the server.
pub fn sign_in_failed(dir: &Path, why: &str) {
    let v = json!({"at": chrono::Local::now().format("%FT%T%.3f").to_string(), "version": env!("CARGO_PKG_VERSION"), "why": nobodys(why)});
    let _ = std::fs::create_dir_all(dir);
    add(&dir.join(SIGN_IN), &v);
}

/// Without the name of the user's folder, and without anything as long as a token or a code: people show their logs to others.
fn nobodys(why: &str) -> String {
    #[cfg(windows)]
    let why = match std::env::var("USERPROFILE").ok().filter(|h| h.len() > 3) {
        Some(h) => why.replace(&h, "%USERPROFILE%"),
        None => why.into(),
    };
    #[cfg(not(windows))]
    let why = match std::env::var("HOME").ok().filter(|h| h.len() > 3) {
        Some(h) => why.replace(&h, "$HOME"),
        None => why.into(),
    };
    regex::Regex::new(r"[A-Za-z0-9_\-.~+/=]{48,}").unwrap().replace_all(&why, "[…]").into_owned()
}

/// What a crash says was put together while running, so it may quote what the user has said or what is on the screen: only the part that
/// is the same every time stays, or numbers.
fn no_contents(s: &str) -> String {
    let only_numbers = ["index out of bounds", "range ", "slice index "].iter().any(|p| s.starts_with(p));
    let end = [": ", "; it is inside", " of `", "\n", "\"", "“"].iter().filter(|p| !(only_numbers && **p == ": ")).filter_map(|p| s.find(p)).min().unwrap_or(s.len());
    s[..end].chars().filter(char::is_ascii).take(200).collect()
}

struct Out {
    /// None: nothing is kept.
    file: Option<File>,
    dir: PathBuf,
    /// The name without its ending.
    stem: String,
    part: u32,
    written: u64,
    /// The largest size of one file.
    most: u64,
    /// 0: no limit.
    keep_days: u64,
    max_total: u64,
    tidied: Instant,
}

#[derive(Clone)]
pub struct Log {
    out: Arc<Mutex<Out>>,
    t0: Instant,
    audio0: Arc<OnceLock<Instant>>,
    text: bool,
    thoughts: bool,
}

impl Out {
    fn name(&self) -> String {
        if self.part == 1 { format!("{}.jsonl", self.stem) } else { format!("{}.{}.jsonl", self.stem, self.part) }
    }

    fn write(&mut self, line: &str) {
        if self.file.is_none() {
            return;
        }
        if self.written > 0 && self.written + line.len() as u64 > self.most {
            self.part += 1;
            match File::create(self.dir.join(self.name())) {
                Ok(f) => {
                    #[cfg(target_os = "macos")]
                    let _ = crate::macos::crypto_bridge::try_flock(&f, false);
                    (self.file, self.written) = (Some(f), 0);
                }
                Err(_) => self.part -= 1,
            }
            self.tidy();
        } else if self.tidied.elapsed() > TIDY {
            self.tidy();
        }
        self.written += line.len() as u64;
        let _ = self.file.as_mut().map(|f| f.write_all(line.as_bytes()));
    }

    /// In the background: the main loop writes the log, and must not wait for the disk.
    fn tidy(&mut self) {
        self.tidied = Instant::now();
        let (dir, days, most) = (self.dir.clone(), self.keep_days, self.max_total);
        if days > 0 || most > 0 {
            std::thread::spawn(move || tidy(&dir, days, most));
        }
    }
}

impl Log {
    /// Without any cleaning up.
    pub fn open(dir: &Path, text: bool) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let stem = format!("run-{}-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"), std::process::id());
        let file = File::create(dir.join(format!("{stem}.jsonl")))?;
        #[cfg(target_os = "macos")]
        let _ = crate::macos::crypto_bridge::try_flock(&file, false);
        Ok(Self::to(Some(file), dir, stem, text))
    }

    /// Nothing is kept of what it is told.
    pub fn none() -> Self {
        Self::to(None, Path::new(""), String::new(), false)
    }

    fn to(file: Option<File>, dir: &Path, stem: String, text: bool) -> Self {
        let out = Out { file, dir: dir.into(), stem, part: 1, written: 0, most: PART, keep_days: 0, max_total: 0, tidied: Instant::now() };
        Self { out: Arc::new(Mutex::new(out)), t0: Instant::now(), audio0: Arc::default(), text, thoughts: false }
    }

    /// As the settings say.
    pub fn start(cfg: &config::Log) -> Result<Self> {
        let log = Self { thoughts: cfg.thoughts, ..Self::open(Path::new(&cfg.dir), cfg.text)? };
        keep_crashes(Path::new(&cfg.dir));
        let mut o = log.out.lock().unwrap();
        (o.keep_days, o.max_total) = (cfg.keep_days, cfg.max_total_mb << 20);
        if o.max_total > 0 {
            // the file that is being written never counts for more than a quarter
            o.most = PART.min(o.max_total / 4);
        }
        o.tidy();
        println!("日志：{}", o.dir.join(o.name()).display());
        drop(o);
        Ok(log)
    }

    pub fn audio_started(&self) {
        let _ = self.audio0.set(Instant::now());
    }

    pub fn since_audio(&self) -> Option<Duration> {
        self.audio0.get().map(|a| a.elapsed())
    }

    /// `t` is ms since start, `a` is ms since the first audio sample was sent.
    pub fn ev(&self, ev: &str, mut v: Value) {
        v["ev"] = ev.into();
        v["t"] = (self.t0.elapsed().as_millis() as u64).into();
        if let Some(a) = self.audio0.get() {
            v["a"] = (a.elapsed().as_millis() as u64).into();
        }
        self.out.lock().unwrap().write(&format!("{v}\n"));
    }

    pub fn private(&self, s: &str) -> Value {
        if self.text { json!(s) } else { json!({"chars": s.chars().count()}) }
    }

    /// What a model has thought. It repeats what was said and what is on the screen, so it has a setting of its own.
    pub fn thoughts(&self, s: &str) -> Value {
        if self.thoughts { json!(s) } else { json!({"chars": s.chars().count()}) }
    }

    /// A step with private text: the function's name is kept, so the log still says what kind of step it was.
    pub fn private_step(&self, s: &str) -> Value {
        if self.text {
            return json!(s);
        }
        json!({"name": s.split('(').next().unwrap_or(""), "chars": s.chars().count()})
    }
}

/// run-20261225-120000-4711.jsonl, or .2.jsonl and so on for what follows it.
fn is_run_log(name: &str) -> bool {
    let digits = |s: &str, n: usize| if n == 0 { !s.is_empty() } else { s.len() == n } && s.bytes().all(|b| b.is_ascii_digit());
    let Some((stem, part)) = name.strip_prefix("run-").and_then(|n| n.strip_suffix(".jsonl")).map(|n| n.split_once('.').unwrap_or((n, "1"))) else { return false };
    let s: Vec<&str> = stem.split('-').collect();
    s.len() == 3 && digits(s[0], 8) && digits(s[1], 6) && digits(s[2], 0) && digits(part, 0)
}

/// Some process has it open for writing.
#[cfg(windows)]
fn in_use(path: &Path) -> bool {
    const SHARE_READ_AND_DELETE: u32 = 1 | 4;
    OpenOptions::new().read(true).share_mode(SHARE_READ_AND_DELETE).open(path).is_err()
}

#[cfg(target_os = "macos")]
fn in_use(path: &Path) -> bool {
    let Ok(f) = OpenOptions::new().read(true).open(path) else { return false };
    !matches!(crate::macos::crypto_bridge::try_flock(&f, true), Ok(true))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn in_use(_path: &Path) -> bool {
    false
}

#[cfg(test)]
pub(crate) fn in_use_for_test(path: &Path) -> bool {
    in_use(path)
}

/// Delete run logs older than `keep_days`, then the oldest until the rest is no larger than `max_total` bytes. 0: no limit.
pub fn tidy(dir: &Path, keep_days: u64, max_total: u64) {
    let Ok(all) = std::fs::read_dir(dir) else { return };
    let mut all: Vec<(SystemTime, u64, PathBuf)> = all
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && e.file_name().to_str().is_some_and(is_run_log))
        .filter_map(|e| e.metadata().ok().and_then(|m| Some((m.modified().ok()?, m.len(), e.path()))))
        .collect();
    all.sort();
    let mut total: u64 = all.iter().map(|f| f.1).sum();
    let oldest = SystemTime::now().checked_sub(Duration::from_secs(keep_days * 86_400)).filter(|_| keep_days > 0);
    for (at, size, path) in all {
        let (old, large) = (oldest.is_some_and(|o| at < o), max_total > 0 && total > max_total);
        if (old || large) && !in_use(&path) && std::fs::remove_file(&path).is_ok() {
            total -= size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sayhand-log-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A file of this size, last written so many days ago.
    fn file(dir: &Path, name: &str, size: usize, days: u64) {
        let p = dir.join(name);
        std::fs::write(&p, vec![b'x'; size]).unwrap();
        let at = SystemTime::now() - Duration::from_secs(days * 86_400 + 60);
        File::options().write(true).open(&p).unwrap().set_modified(at).unwrap();
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut n: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        n.sort();
        n
    }

    #[test]
    fn a_crash_is_on_record() {
        let d = folder("crash");
        keep_crashes(&d);
        let spoken = "打开记事本";
        let crash = |name: &str, f: fn(&str)| {
            let _ = std::thread::Builder::new().name(name.into()).spawn(move || f(spoken)).unwrap().join();
        };
        crash("on purpose", |_| panic!("said here"));
        crash("in the middle of a letter", |s| println!("{}", &s[1..]));
        crash("an error", |s| Err::<(), _>(s.to_string()).expect("no answer"));
        crash("put together", |s| panic!("cannot do “{s}”"));
        crash("numbers", |s| println!("{}", s.as_bytes()[s.len() + 85]));
        let all = std::fs::read_to_string(d.join(CRASHES)).unwrap();
        // other tests may crash on purpose at the same time
        let of = |name: &str| all.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()).find(|v| v["thread"] == name).unwrap_or_else(|| panic!("{name}: {all}"));
        let first = of("on purpose");
        assert_eq!((&first["what"], &first["version"]), (&json!("said here"), &json!(env!("CARGO_PKG_VERSION"))));
        assert!(first["place"].as_str().unwrap().contains("log.rs:") && first["at"].is_string(), "{first}");
        assert_eq!(of("an error")["what"], "no answer");
        assert_eq!(of("put together")["what"], "cannot do ");
        assert!(of("in the middle of a letter")["what"].as_str().unwrap().contains("char boundary"), "{all}");
        assert_eq!(of("numbers")["what"], "index out of bounds: the len is 15 but the index is 100");
        assert!(!all.contains("打") && !all.contains("记事本"), "nothing of what was said: {all}");
        // it does not grow for ever
        std::fs::write(d.join(CRASHES), vec![b'x'; MOST as usize + 1]).unwrap();
        crash("after many", |_| panic!("once more"));
        assert!(std::fs::metadata(d.join(CRASHES)).unwrap().len() < 10_000);
    }

    #[test]
    fn why_a_sign_in_failed_is_on_record_without_anything_secret() {
        let d = folder("sign-in").join("not there yet");
        #[cfg(windows)]
        let (home, mark) = (std::env::var("USERPROFILE").unwrap(), "%USERPROFILE%");
        #[cfg(not(windows))]
        let (home, mark) = (std::env::var("HOME").unwrap(), "$HOME");
        sign_in_failed(&d, "换取凭据失败：HTTP 403 Forbidden unsupported_country_region_territory");
        sign_in_failed(&d, &format!("无法保存登录信息 {home}\\.sayhand\\chatgpt.part: 拒绝访问。 (os error 5)"));
        sign_in_failed(&d, &format!("无法连接登录服务: url (https://auth.openai.com/oauth/token?code=ac_{})", "x1-_".repeat(15)));
        let all = std::fs::read_to_string(d.join(SIGN_IN)).unwrap();
        let why: Vec<String> = all.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()["why"].as_str().unwrap().into()).collect();
        assert_eq!(why[0], "换取凭据失败：HTTP 403 Forbidden unsupported_country_region_territory");
        assert_eq!(why[1], format!("无法保存登录信息 {mark}\\.sayhand\\chatgpt.part: 拒绝访问。 (os error 5)"));
        assert!(why[2].contains("无法连接登录服务") && !why[2].contains("x1-_"), "{}", why[2]);
        assert!(!is_run_log(SIGN_IN), "the runs are counted and deleted without it");
    }

    #[test]
    fn only_files_of_this_module_are_recognised() {
        for yes in ["run-20261225-120000-1.jsonl", "run-20261225-120000-4711.2.jsonl"] {
            assert!(is_run_log(yes), "{yes}");
        }
        for no in ["costs.jsonl", "run-1.jsonl", "run-20261225-120000-.jsonl", "run-20261225-120000-1.txt", "run-20261225-120000-1.a.jsonl", "my-run-20261225-120000-1.jsonl", "run-2026122x-120000-1.jsonl", "run-20261225-120000-1.jsonl.bak"] {
            assert!(!is_run_log(no), "{no}");
        }
    }

    #[test]
    fn old_logs_go_first_by_age_and_then_by_size() {
        let d = folder("tidy");
        for (n, days) in [(1, 30), (2, 20), (3, 5), (4, 3), (5, 1)] {
            file(&d, &format!("run-20261201-00000{n}-7.jsonl"), 1000, days);
        }
        file(&d, "costs.jsonl", 5000, 99);
        file(&d, "notes.txt", 5000, 99);
        std::fs::create_dir(d.join("run-20260101-000000-1.jsonl")).unwrap();
        tidy(&d, 0, 0);
        assert_eq!(names(&d).len(), 8, "no limits, nothing deleted");
        tidy(&d, 14, 0);
        assert_eq!(names(&d).len(), 6);
        tidy(&d, 14, 2500);
        let kept = ["costs.jsonl", "notes.txt", "run-20260101-000000-1.jsonl", "run-20261201-000004-7.jsonl", "run-20261201-000005-7.jsonl"];
        assert_eq!(names(&d), kept, "the newest stay, and so does everything that is no run log");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_log_that_is_being_written_stays() {
        let d = folder("busy");
        file(&d, "run-20261201-000001-7.jsonl", 1000, 30);
        let open = OpenOptions::new().append(true).open(d.join("run-20261201-000001-7.jsonl")).unwrap();
        #[cfg(target_os = "macos")]
        let _ = crate::macos::crypto_bridge::try_flock(&open, false);
        tidy(&d, 14, 1);
        assert_eq!(names(&d).len(), 1);
        drop(open);
        tidy(&d, 14, 1);
        assert!(names(&d).is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_long_run_goes_on_in_another_file() {
        let d = folder("parts");
        let log = Log::open(&d, true).unwrap();
        log.out.lock().unwrap().most = 200;
        for i in 0..10 {
            log.ev("test", json!({"i": i, "text": "x".repeat(60)}));
        }
        let all = names(&d);
        assert!(all.len() > 2 && all.iter().all(|n| is_run_log(n)), "{all:?}");
        let text: String = all.iter().map(|n| std::fs::read_to_string(d.join(n)).unwrap()).collect();
        assert_eq!(text.lines().count(), 10, "nothing is lost in between");
        drop(log);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
