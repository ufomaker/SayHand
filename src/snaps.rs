//! Reduced pictures of the screen for whoever wants to find out later what went wrong: what the model saw, and how the screen looked when its
//! answer was given up, when a click was held back, or when it had been looked at too early. Off unless the user switches it on. They stay in a
//! folder beside the logs on this computer; the oldest go when there are too many, and nothing but the files of this module is ever touched.
use crate::config;
use crate::frame::Frame;
use crate::log::Log;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::{Duration, SystemTime};

const FOLDER: &str = "pictures";
const HEIGHT: u32 = 540;
const QUALITY: u8 = 70;
/// More than these are not kept waiting: a picture is large, and nobody waits for the disk here.
const WAITING: usize = 4;

pub struct Snaps {
    out: Option<SyncSender<(String, Arc<Frame>)>>,
    stem: String,
    count: u32,
}

impl Snaps {
    pub fn start(cfg: &config::Log) -> Self {
        let stem = format!("pic-{}-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"), std::process::id());
        let out = cfg.pictures.then(|| {
            let (tx, rx) = sync_channel::<(String, Arc<Frame>)>(WAITING);
            let (dir, most, days) = (Path::new(&cfg.dir).join(FOLDER), cfg.pictures_mb << 20, cfg.keep_days);
            std::thread::spawn(move || {
                let _ = std::fs::create_dir_all(&dir);
                let mut total = tidy(&dir, days, most);
                for (name, frame) in rx {
                    let Ok(jpeg) = frame.jpeg_in(QUALITY, frame.size_in(HEIGHT)) else { continue };
                    if std::fs::write(dir.join(name), &jpeg).is_ok() {
                        total += jpeg.len() as u64;
                    }
                    if most > 0 && total > most {
                        // some room at once, or every new picture would have to look for the oldest one
                        total = tidy(&dir, 0, most / 10 * 9);
                    }
                }
            });
            tx
        });
        Self { out, stem, count: 0 }
    }

    /// `why`: what happened to this answer. The log says which pictures belong to it.
    pub fn keep(&mut self, log: &Log, id: u64, why: &str, frames: [(&str, Option<Arc<Frame>>); 2]) {
        let Some(out) = &self.out else { return };
        self.count += 1;
        let (mut files, mut left_out) = (vec![], 0);
        for (which, frame) in frames {
            let Some(frame) = frame else { continue };
            let name = format!("{}-{}-{why}-{which}.jpg", self.stem, self.count);
            if out.try_send((name.clone(), frame)).is_ok() { files.push(name) } else { left_out += 1 }
        }
        log.ev("pictures", json!({"id": id, "for": why, "files": files, "left_out": left_out}));
    }
}

/// pic-20261225-120000-4711-3-voided-now.jpg
fn is_ours(name: &str) -> bool {
    let digits = |s: &str, n: usize| (if n == 0 { !s.is_empty() } else { s.len() == n }) && s.bytes().all(|b| b.is_ascii_digit());
    let Some(s) = name.strip_prefix("pic-").and_then(|n| n.strip_suffix(".jpg")).map(|n| n.split('-').collect::<Vec<_>>()) else { return false };
    let word = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase());
    s.len() == 6 && digits(s[0], 8) && digits(s[1], 6) && digits(s[2], 0) && digits(s[3], 0) && word(s[4]) && word(s[5])
}

/// Delete pictures older than so many days, then the oldest until the rest is no larger than `most` bytes. 0: no limit. Returns what is left.
fn tidy(dir: &Path, days: u64, most: u64) -> u64 {
    let Ok(all) = std::fs::read_dir(dir) else { return 0 };
    let mut all: Vec<(SystemTime, u64, PathBuf)> = all
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && e.file_name().to_str().is_some_and(is_ours))
        .filter_map(|e| e.metadata().ok().and_then(|m| Some((m.modified().ok()?, m.len(), e.path()))))
        .collect();
    all.sort();
    let mut total: u64 = all.iter().map(|f| f.1).sum();
    let oldest = SystemTime::now().checked_sub(Duration::from_secs(days * 86_400)).filter(|_| days > 0);
    for (at, size, path) in all {
        if (oldest.is_some_and(|o| at < o) || most > 0 && total > most) && std::fs::remove_file(&path).is_ok() {
            total -= size;
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(dir: &Path) -> Vec<String> {
        let mut n: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        n.sort();
        n
    }

    #[test]
    fn pictures_are_only_kept_when_wanted_and_never_too_many() {
        let dir = std::env::temp_dir().join(format!("sayhand-snaps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let log = Log::open(&dir, true).unwrap();
        let cfg = |on| config::Log { dir: dir.to_string_lossy().into(), pictures: on, ..Default::default() };
        let frame = || Some(Arc::new(crate::frame::tests::flat(1920, 1080, 90)));
        let mut off = Snaps::start(&cfg(false));
        off.keep(&log, 1, "voided", [("asked", frame()), ("now", frame())]);
        assert!(!dir.join(FOLDER).exists());
        let mut on = Snaps::start(&cfg(true));
        on.keep(&log, 2, "voided", [("asked", frame()), ("now", None)]);
        let there = dir.join(FOLDER);
        for _ in 0..200 {
            if names(&there).len() == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let all = names(&there);
        assert!(all.len() == 1 && all.iter().all(|n| is_ours(n)) && all[0].ends_with("-1-voided-asked.jpg"), "{all:?}");
        let jpeg = std::fs::read(there.join(&all[0])).unwrap();
        assert!(jpeg.starts_with(&[0xff, 0xd8]) && jpeg.len() < 100_000);
        // the oldest go first, and what is not ours stays
        for (n, days) in [(1, 30), (2, 3), (3, 2)] {
            let p = there.join(format!("pic-20261201-00000{n}-7-1-early-now.jpg"));
            std::fs::write(&p, vec![0; 1000]).unwrap();
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(SystemTime::now() - Duration::from_secs(days * 86_400)).unwrap();
        }
        std::fs::write(there.join("holiday.jpg"), vec![0; 5000]).unwrap();
        tidy(&there, 14, 0);
        assert_eq!(names(&there).len(), 4);
        tidy(&there, 0, jpeg.len() as u64 + 1500);
        let left = names(&there);
        assert!(left.len() == 3 && left.contains(&"holiday.jpg".to_string()) && !left.iter().any(|n| n.contains("000002")), "{left:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_pictures_of_this_module_are_recognised() {
        assert!(is_ours("pic-20261225-120000-4711-12-blocked-now.jpg"));
        for no in ["pic-1.jpg", "pic-20261225-120000-4711-12-blocked.jpg", "pic-20261225-120000-4711-12-Blocked-now.jpg", "my-pic-20261225-120000-4711-12-blocked-now.jpg", "pic-20261225-120000-4711-12-blocked-now.png", "pic-20261225-120000--12-blocked-now.jpg"] {
            assert!(!is_ours(no), "{no}");
        }
    }
}
