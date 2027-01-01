//! What is written on the screen, letter by letter, with where it stands. It takes a tenth of a second, and nobody is asked, see `reader`.
use crate::frame::Frame;
use crate::reader::{Reader, meant};
use anyhow::Result;

static READER: Reader = Reader::new();

/// Small letters are read far better when they are this large.
const HEIGHT: u32 = 2160;
/// What is within so many pixels of a letter is its ground.
const GROUND: usize = 24;

/// A letter and the middle of it, in shares of the width and the height of the picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Letter {
    pub c: char,
    pub at: (f64, f64),
    /// How tall it is, in shares of the width, so that it can be compared with what lies between two letters.
    pub tall: f64,
}

pub type Line = Vec<Letter>;

/// Letters that the reader takes for each other count as the same, and so do large and small ones. Signs do not count.
pub fn plain(s: &str) -> impl Iterator<Item = char> + '_ {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| meant(c).to_lowercase())
}

/// In shares of what lies between two letters of a word: from here on it is another word.
const APART: f64 = 1.8;
/// The same for a single letter, in shares of its height: the days of a calendar.
const APART_ONE: f64 = 1.6;

/// Where exactly these words stand: as a line of their own, or else as words of their own within one. `fits` says whether a place counts, from
/// its first letter to its last. None: nowhere, or more than once.
pub fn place(words: &[char], all: &[Line], fits: impl Fn((f64, f64), (f64, f64)) -> bool) -> Option<(f64, f64)> {
    let n = words.len();
    let mut found: Vec<(bool, (f64, f64))> = vec![];
    for line in all {
        for i in 0..(line.len() + 1).saturating_sub(n.max(1)) {
            let piece = &line[i..i + n];
            if n == 0 || !piece.iter().map(|l| &l.c).eq(words) {
                continue;
            }
            let (first, last) = (piece[0].at, piece[n - 1].at);
            let step = if n == 1 { piece[0].tall * APART_ONE } else { (last.0 - first.0) / (n - 1) as f64 * APART };
            // 保存 within 不保存 is another word
            let alone = i.checked_sub(1).is_none_or(|b| first.0 - line[b].at.0 > step) && line.get(i + n).is_none_or(|a| a.at.0 - last.0 > step);
            if (n == line.len() || alone) && fits(first, last) {
                found.push((n == line.len(), ((first.0 + last.0) / 2.0, (first.1 + last.1) / 2.0)));
            }
        }
    }
    let whole = found.iter().any(|f| f.0);
    let mut found = found.into_iter().filter(|f| f.0 == whole).map(|f| f.1);
    found.next().filter(|_| found.next().is_none())
}

/// Dark letters on white, whatever the colours are: how much each pixel differs from what is around it.
fn on_white(px: &[u8], w: usize, h: usize) -> Vec<u8> {
    let light: Vec<u32> = px.chunks_exact(4).map(|p| (p[0] as u32 * 29 + p[1] as u32 * 150 + p[2] as u32 * 77) >> 8).collect();
    // the mean along the rows, and then along the columns of that
    let mut rows = vec![0u32; w * h];
    for y in 0..h {
        let row = &light[y * w..(y + 1) * w];
        let (mut sum, mut n) = (row[..GROUND.min(w)].iter().sum::<u32>(), GROUND.min(w) as u32);
        for x in 0..w {
            if x + GROUND < w {
                (sum, n) = (sum + row[x + GROUND], n + 1);
            }
            if x > GROUND {
                (sum, n) = (sum - row[x - GROUND - 1], n - 1);
            }
            rows[y * w + x] = sum * 16 / n;
        }
    }
    let mut out = vec![255u8; px.len()];
    let (mut sums, mut n) = (vec![0u32; w], GROUND.min(h) as u32);
    for y in 0..GROUND.min(h) {
        (0..w).for_each(|x| sums[x] += rows[y * w + x]);
    }
    for y in 0..h {
        if y + GROUND < h {
            (0..w).for_each(|x| sums[x] += rows[(y + GROUND) * w + x]);
            n += 1;
        }
        if y > GROUND {
            (0..w).for_each(|x| sums[x] -= rows[(y - GROUND - 1) * w + x]);
            n -= 1;
        }
        for x in 0..w {
            let v = 255 - ((light[y * w + x] * 16).abs_diff(sums[x] / n) * 9 / 80).min(255) as u8;
            out[(y * w + x) * 4..(y * w + x) * 4 + 3].fill(v);
        }
    }
    out
}

/// Everything on the picture.
pub fn read(f: &Frame) -> Result<Vec<Line>> {
    anyhow::ensure!(READER.ready(), "no text reader for this language");
    let k = (HEIGHT as f64 / f.h as f64).max(1.0);
    let (w, h) = ((f.w as f64 * k).round() as u32, (f.h as f64 * k).round() as u32);
    let px = on_white(&f.part([0, 0, f.w, f.h], (w, h))?, w as usize, h as usize);
    let mut out = vec![];
    for line in READER.read(&px, (w, h))? {
        let mut letters = vec![];
        for word in line {
            let ([x0, y0, x1, y1], n) = (word.at, word.text.chars().count() as f64);
            // words in Latin letters come in one piece and are divided evenly
            for (i, c) in word.text.chars().enumerate() {
                let at = ((x0 + (x1 - x0) * (i as f64 + 0.5) / n) / w as f64, (y0 + y1) / 2.0 / h as f64);
                letters.extend(plain(&c.to_string()).map(|c| Letter { c, at, tall: (y1 - y0) / w as f64 }));
            }
        }
        if !letters.is_empty() {
            out.push(letters);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(s: &str, y: f64) -> Line {
        s.chars().zip(0..).flat_map(|(c, x)| plain(&c.to_string()).map(move |c| Letter { c, at: (x as f64 / 50.0, y), tall: 0.02 }).collect::<Vec<_>>()).collect()
    }

    #[test]
    fn words_are_found_by_themselves() {
        let find = |s: &str, all: &[Line]| place(&plain(s).collect::<Vec<_>>(), all, |p, _| p.1 > 0.15).map(|p| (p.1 * 10.0).round() as i32);
        let list = [line("项目   demo-app", 0.1), line("production", 0.2), line("demo-app", 0.3), line("demo-app-staging", 0.4), line("不保存   取消", 0.5)];
        assert_eq!((find("demo-app", &list), find("取消", &list), find("保存", &list)), (Some(3), Some(5), None));
        assert_eq!((find("demo-app", &list[..2]), find("demo-app", &[line("demo-app", 0.3), line("demo-app", 0.5)])), (None, None), "an old one, and which one?");
        assert_eq!((find("", &list), find("x", &[])), (None, None));
        // the days of a week, and a letter within a word
        let week = [line("4  5  6  7  8  9  10", 0.2), line("11 12 13 14 15 16 17", 0.3)];
        assert_eq!((find("7", &week), find("1", &week), find("10", &week), find("17", &week)), (Some(2), None, Some(2), Some(3)));
        assert_eq!((find("周", &[line("周视图", 0.2)]), find("三", &[line("一 二  三  四", 0.2)])), (None, Some(2)));
    }

    /// What is read on a picture, and where the words in SAYHAND_FIND stand: SAYHAND_PICTURE=file.png cargo test what_is_read -- --ignored --nocapture
    #[test]
    #[ignore]
    fn what_is_read() {
        for file in std::env::var("SAYHAND_PICTURE").unwrap().split(';') {
            let f = Frame::load(std::path::Path::new(file)).unwrap();
            let t = std::time::Instant::now();
            let all = read(&f).unwrap();
            println!("== {file} {} ms", t.elapsed().as_millis());
            for words in std::env::var("SAYHAND_FIND").iter().flat_map(|w| w.split(';')) {
                println!("find {words}: {:?}", place(&plain(words).collect::<Vec<_>>(), &all, |_, _| true).map(|p| (p.0 * f.w as f64, p.1 * f.h as f64)));
            }
            for l in all {
                let (a, b) = (l[0].at, l[l.len() - 1].at);
                println!("{:5.0} {:5.0} {:5.0}  {}", a.0 * f.w as f64, b.0 * f.w as f64, a.1 * f.h as f64, l.iter().map(|l| l.c).collect::<String>());
            }
        }
    }

    /// Looks for a crash: SAYHAND_PICTURE=file.png;… SAYHAND_TIMES=400 cargo test it_can_be_read_again_and_again -- --ignored --nocapture
    /// With SAYHAND_LEAVES somebody else has set up what Windows components live in, and leaves so many seconds before the second reading: then
    /// Windows unloads them, unless SAYHAND_KEEP is there and the program holds on to it itself, as `main` does.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn it_can_be_read_again_and_again() {
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
        let all: Vec<_> = std::env::var("SAYHAND_PICTURE").unwrap().split(';').map(|p| std::sync::Arc::new(Frame::load(std::path::Path::new(p)).unwrap())).collect();
        let once = |f: &std::sync::Arc<Frame>| {
            let f = f.clone();
            std::thread::spawn(move || read(&f).map(|l| l.len()))
        };
        if std::env::var("SAYHAND_KEEP").is_ok() {
            windows::core::init_mta().unwrap();
        }
        if let Ok(secs) = std::env::var("SAYHAND_LEAVES") {
            let (leave, wait) = std::sync::mpsc::channel::<()>();
            let (tell, there) = std::sync::mpsc::channel();
            let other = std::thread::spawn(move || {
                unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).unwrap() };
                tell.send(()).unwrap();
                let _ = wait.recv();
                unsafe { CoUninitialize() };
            });
            there.recv().unwrap();
            println!("first {:?}", once(&all[0]).join().unwrap());
            drop(leave);
            other.join().unwrap();
            println!("the other one has left");
            std::thread::sleep(std::time::Duration::from_secs(secs.parse().unwrap()));
        }
        for i in 0..std::env::var("SAYHAND_TIMES").map_or(20, |n| n.parse().unwrap()) {
            let two = [once(&all[i % all.len()]), once(&all[(i + 1) % all.len()])];
            let n: Vec<_> = two.into_iter().map(|t| t.join().unwrap().unwrap()).collect();
            if i % 20 == 0 {
                println!("{i} {n:?}");
            }
        }
    }

    #[test]
    fn letters_stand_out_from_any_ground() {
        // white on blue on the left, black on white on the right
        let (w, h) = (200, 80);
        let mut px = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let letter = (x % 100 == 50) && (30..50).contains(&y);
                let c: [u8; 3] = match (x < 100, letter) {
                    (true, false) => [200, 90, 30],
                    (false, true) => [0; 3],
                    _ => [255; 3],
                };
                px[(y * w + x) * 4..(y * w + x) * 4 + 3].copy_from_slice(&c);
            }
        }
        let out = on_white(&px, w, h);
        let at = |x: usize, y: usize| out[(y * w + x) * 4];
        assert!(at(50, 40) < 90 && at(150, 40) < 90, "{} {}", at(50, 40), at(150, 40));
        assert!(at(30, 10) > 230 && at(170, 10) > 230 && at(0, 0) > 230 && at(w - 1, h - 1) > 230);
    }
}
