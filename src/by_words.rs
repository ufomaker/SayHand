//! Puts a press right by the words on the screen. DeepSeek reads well and points badly: it knows that it wants 导出 in the menu, and names a
//! place one word beside it. So it also writes down the words that stand on the thing, they are looked for in the picture it has seen, close to
//! the place it named, with the text reader that is part of Windows, and the press goes to the middle of them. Only what is in the picture
//! counts; windows and programs are not asked. Whenever anything is not clear the place stays as the model said it: nothing is held up here.
use crate::frame::Frame;
use crate::reader::{Lines, Reader, Word, meant};
use anyhow::Result;
use std::time::{Duration, Instant};

/// So much of the screen to each side of the place is read, in pixels at 100 % scaling, and so many times larger than it is.
const HALF: (f64, f64) = (300.0, 45.0);
const LARGER: f64 = 2.0;
/// The middle of the words may be no further away than this.
const REACH: (f64, f64) = (260.0, 40.0);
/// Whoever writes down more letters than this is quoting a sentence, not the name of a thing.
const LONGEST: usize = 24;
/// Nobody waits longer than this for the reader. It takes about five milliseconds.
pub const PATIENCE: Duration = Duration::from_millis(250);

/// left, top, right, bottom
type Area = [f64; 4];

static READER: Reader = Reader::new();

/// What came of it, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The place is now the middle of the words.
    Moved,
    /// It was on them already.
    OnIt,
    /// What is pressed has no words of its own, or the place beside the words is what matters.
    NotTheWords,
    NotFound,
    /// The words are only a part of a longer text.
    InSentence,
    /// They stand there more than once.
    Alike,
}

impl Why {
    pub fn name(self) -> &'static str {
        match self {
            Self::Moved => "moved",
            Self::OnIt => "on_it",
            Self::NotTheWords => "not_the_words",
            Self::NotFound => "not_found",
            Self::InSentence => "in_a_sentence",
            Self::Alike => "several_alike",
        }
    }
}

/// One letter of what was read, and where it is.
#[derive(Clone, Copy, Debug)]
struct Letter {
    c: char,
    at: Area,
}

/// Letters that the reader takes for each other count as the same, and so do large and small ones.
fn same(c: char) -> char {
    let c = match c {
        '×' | 'Ｘ' => 'x',
        '（' => '(',
        '）' => ')',
        '：' => ':',
        c => meant(c),
    };
    c.to_lowercase().next().unwrap_or(c)
}

fn chinese(c: char) -> bool {
    c as u32 > 0x2e80
}

fn latin(c: char) -> bool {
    c.is_ascii_alphanumeric()
}

/// The reader often leaves these out, or finds them in one row and not in the next. So they count neither in the name nor on the screen.
fn sign(c: char) -> bool {
    "_-‐–—·•…".contains(c)
}

/// Words in Latin letters come in one piece and are divided evenly.
fn letters(line: &[Word]) -> Vec<Letter> {
    let each = |w: &Word| {
        let (n, [x0, y0, x1, y1]) = (w.text.chars().count() as f64, w.at);
        w.text.chars().enumerate().map(|(i, c)| Letter { c: same(c), at: [x0 + (x1 - x0) * i as f64 / n, y0, x0 + (x1 - x0) * (i + 1) as f64 / n, y1] }).collect::<Vec<_>>()
    };
    line.iter().flat_map(each).filter(|l| !sign(l.c)).collect()
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 }
}

fn middle(a: Area) -> (f64, f64) {
    ((a[0] + a[2]) / 2.0, (a[1] + a[3]) / 2.0)
}

fn inside(p: (f64, f64), a: Area) -> bool {
    a[0] <= p.0 && p.0 <= a[2] && a[1] <= p.1 && p.1 <= a[3]
}

/// The name as it stands on the screen, without what programs like to leave out: how a file ends, and the letter to press.
fn bare(name: &str) -> Vec<char> {
    let mut name = name.trim();
    if let Some((front, end)) = name.rsplit_once('.')
        && ["png", "docx", "xlsx", "txt", "pdf", "url", "toml"].contains(&end)
    {
        name = front;
    }
    let short: Vec<char> = name.chars().collect();
    if let [front @ .., '(' | '（', c, ')' | '）'] = &short[..]
        && c.is_ascii_alphabetic()
        && !front.is_empty()
    {
        return bare(&front.iter().collect::<String>());
    }
    let all: Vec<char> = name.trim_end_matches('.').chars().filter(|&c| !c.is_whitespace() && !sign(c)).map(same).collect();
    // a sign, such as the little cross that closes something, is no word: there are many of them, and the reader finds only some
    if all.len() > LONGEST || !all.iter().any(|c| c.is_alphanumeric()) || all == ['x'] { vec![] } else { all }
}

/// By its description the thing is something small beside the words, or a place in a text: there the words do not say where to press.
fn beside_the_words(what: &str) -> bool {
    const NOT_THE_WORDS: [&str; 34] = [
        "输入框", "文本框", "搜索框", "下拉", "后面", "末尾", "行尾", "开头", "行首", "光标", "空白", "小叉", "叉号", "×", "复选", "方框", "勾选", "三角", "箭头", "圆点", "眼睛", "开关", "滑块",
        "checkbox", "arrow", "triangle", "toggle", "slider", "caret", "cursor", "text field", "input", "blank", "end of",
    ];
    let what = what.to_lowercase();
    NOT_THE_WORDS.iter().any(|w| what.contains(w))
}

struct Found {
    /// More is better: how much of the name was read, less what lies between it and the place.
    worth: f64,
    area: Area,
    /// All of it was read.
    whole: bool,
}

/// Every place near `at` where the name may stand. Half of the Chinese letters are enough if the others are there as something else;
/// digits and Latin letters all have to be right: 302 is not 305.
fn places(name: &[char], lines: &[Vec<Letter>], at: (f64, f64), scale: f64) -> Vec<Found> {
    let mut found = vec![];
    for l in lines.iter().filter(|l| !l.is_empty()) {
        let em = median(l.iter().map(|c| c.at[3] - c.at[1]).collect());
        let wide = |c: &char| em * if chinese(*c) { 1.05 } else { 0.55 };
        // where the first letter of the name would be; before the line if that one was not read
        for from in 1 - name.len() as i64..l.len() as i64 {
            let there = |i: usize| usize::try_from(from + i as i64).ok().and_then(|k| l.get(k));
            let right: Vec<usize> = (0..name.len()).filter(|&i| there(i).is_some_and(|c| c.c == name[i])).collect();
            let (Some(&first), Some(&last)) = (right.first(), right.last()) else { continue };
            let whole = right.len() == name.len();
            if right.len() * 2 < name.len() || name.iter().enumerate().any(|(i, &c)| latin(c) && !right.contains(&i)) {
                continue;
            }
            if !whole {
                let all: Option<Vec<_>> = (0..name.len()).map(there).collect();
                if all.is_none_or(|all| all.windows(2).any(|w| w[1].at[0] - w[0].at[2] > em * 0.6)) {
                    continue;
                }
            }
            let of = |i: usize| there(i).expect("it was read").at;
            let side = |k: usize, pick: fn(f64, f64) -> f64| right.iter().map(|&i| of(i)[k]).reduce(pick).expect("not empty");
            let area = [of(first)[0] - name[..first].iter().map(wide).sum::<f64>(), side(1, f64::min), of(last)[2] + name[last + 1..].iter().map(wide).sum::<f64>(), side(3, f64::max)];
            let m = middle(area);
            let (dx, dy) = ((m.0 - at.0).abs() / scale, (m.1 - at.1).abs() / scale);
            if dx <= REACH.0 && dy <= REACH.1 {
                found.push(Found { worth: right.len() as f64 / name.len() as f64 - (dx + 3.0 * dy) / 1200.0, area, whole });
            }
        }
    }
    found
}

/// It stands there by itself: no other Chinese letter close before or behind it, and a digit or Latin letter at its edge is not part of
/// something longer.
fn alone(name: &[char], lines: &[Vec<Letter>], a: Area, scale: f64) -> bool {
    let em = (a[3] - a[1]).max(8.0 * scale);
    let row = |c: &&Letter| (middle(c.at).1 - (a[1] + a[3]) / 2.0).abs() < em * 0.6;
    !lines.iter().flatten().filter(row).any(|c| {
        let [x0, _, x1, _] = c.at;
        let before = x1 <= a[0] + em * 0.4 && x1 > a[0] - em * 0.28;
        let behind = x0 >= a[2] - em * 0.4 && x0 < a[2] + em * 0.28;
        let joined = latin(name[0]) && (x1 - a[0]).abs() < em * 0.12 || latin(name[name.len() - 1]) && (x0 - a[2]).abs() < em * 0.12;
        chinese(c.c) && (before || behind) || latin(c.c) && joined
    })
}

/// Where to press: `at`, or the middle of the words near it. `name`: the words on the thing. `what`: what the model says about it. All places
/// count in pixels of the screen.
pub fn place(name: &str, what: &str, at: (f64, f64), read: &Lines, scale: f64) -> ((f64, f64), Why) {
    let name = bare(name);
    if name.is_empty() || beside_the_words(what) {
        return (at, Why::NotTheWords);
    }
    let lines: Vec<_> = read.iter().map(|l| letters(l)).collect();
    let found = places(&name, &lines, at, scale);
    // of two that are as good, the one that was read first
    let Some(best) = found.iter().reduce(|a, b| if b.worth > a.worth { b } else { a }) else { return (at, Why::NotFound) };
    if inside(at, best.area) || found.iter().any(|f| f.whole && inside(at, f.area)) {
        return (at, Why::OnIt);
    }
    if !alone(&name, &lines, best.area, scale) {
        return (at, Why::InSentence);
    }
    let (m, size) = (middle(best.area), (best.area[3] - best.area[1]).max(8.0 * scale));
    let elsewhere = |f: &&Found| (middle(f.area).0 - m.0).abs() > size || (middle(f.area).1 - m.1).abs() > size;
    if found.iter().filter(elsewhere).any(|f| !best.whole || f.whole && alone(&name, &lines, f.area, scale)) {
        return (at, Why::Alike);
    }
    (m, Why::Moved)
}

/// Make the reader ready, so that the first press does not wait for it. Whether there is one.
pub fn ready() -> bool {
    READER.ready()
}

/// The words around a place on the screen, in its pixels.
fn around(f: &Frame, at: (f64, f64), scale: f64) -> Result<Lines> {
    let side = |at: f64, half: f64, all: u32| {
        let (at, half) = (at.round(), (half * scale).round());
        ((at - half).max(0.0) as u32, (at + half).clamp(0.0, all as f64) as u32)
    };
    let ((x0, x1), (y0, y1)) = (side(at.0, HALF.0, f.w), side(at.1, HALF.1, f.h));
    anyhow::ensure!(x0 < x1 && y0 < y1, "the place is not on the picture");
    let k = (LARGER / scale).max(1.0);
    let size = (((x1 - x0) as f64 * k).round() as u32, ((y1 - y0) as f64 * k).round() as u32);
    let mut lines = READER.read(&f.part([x0, y0, x1, y1], size)?, size)?;
    for w in lines.iter_mut().flatten() {
        let [a, b, c, d] = w.at;
        w.at = [x0 as f64 + a / k, y0 as f64 + b / k, x0 as f64 + c / k, y0 as f64 + d / k];
    }
    Ok(lines)
}

/// Where to press on this picture, and an entry for the log that holds none of the words. Takes a few milliseconds.
pub fn put_right(f: &Frame, at: (f64, f64), name: &str, what: &str, scale: f64) -> ((f64, f64), &'static str, Duration) {
    let t0 = Instant::now();
    if bare(name).is_empty() || beside_the_words(what) {
        return (at, Why::NotTheWords.name(), t0.elapsed());
    }
    let (to, why) = match around(f, at, scale) {
        Ok(lines) => {
            let (to, why) = place(name, what, at, &lines, scale);
            (to, why.name())
        }
        Err(_) => (at, "no_reader"),
    };
    (to, why, t0.elapsed())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line of words in letters of 14 pixels: each word with where it begins.
    fn line(y: f64, words: &[(&str, f64)]) -> Vec<Word> {
        words.iter().map(|(t, x)| Word { text: (*t).into(), at: [*x, y - 7.0, x + t.chars().map(|c| if chinese(c) { 14.0 } else { 7.7 }).sum::<f64>(), y + 7.0] }).collect()
    }

    #[test]
    fn a_press_beside_a_word_goes_to_its_middle() {
        let menu = vec![line(20.0, &[("文", 100.0), ("件", 114.0), ("编", 150.0), ("辑", 164.0), ("视", 200.0), ("图", 214.0)])];
        assert_eq!(place("编辑", "顶上菜单栏里的编辑", (120.0, 24.0), &menu, 1.0), ((164.0, 20.0), Why::Moved));
        assert_eq!(place("编辑", "菜单", (155.0, 15.0), &menu, 1.0), ((155.0, 15.0), Why::OnIt), "whoever hits it is left alone");
        assert_eq!(place("帮助", "菜单", (155.0, 24.0), &menu, 1.0).1, Why::NotFound);
        assert_eq!(place("", "软盘样子的图标", (120.0, 24.0), &menu, 1.0).1, Why::NotTheWords);
        // too far away: that will be another one
        assert_eq!(place("编辑", "菜单", (155.0, 70.0), &menu, 1.0).1, Why::NotFound);
        assert_eq!(place("编辑", "菜单", (155.0, 70.0), &menu, 2.0).1, Why::Moved, "on a screen where everything is twice as large it is near");
        // the letter to press and how a file ends are often left out
        assert_eq!(place("编辑(E)", "菜单", (120.0, 24.0), &menu, 1.0).1, Why::Moved);
        assert_eq!((bare("报告.docx"), bare("发送（S）"), bare(" A B ")), (vec!['报', '告'], vec!['发', '送'], vec!['a', 'b']));
        for none in ["长".repeat(25), "×".into(), "X".into(), "+".into(), "…".into()] {
            assert_eq!(bare(&none), Vec::<char>::new(), "{none}");
        }
        assert_eq!(bare("7"), ['7'], "a key of the calculator");
        assert_eq!((bare("另存为..."), bare("a_b-c…")), (vec!['另', '存', '为'], vec!['a', 'b', 'c']));
    }

    #[test]
    fn numbers_have_to_be_right_in_every_digit() {
        let rooms = vec![line(20.0, &[("302", 100.0), ("会", 126.0), ("议", 140.0)]), line(50.0, &[("17:30", 300.0)])];
        assert_eq!(place("305会议", "", (90.0, 24.0), &rooms, 1.0).1, Why::NotFound);
        assert_eq!(place("302会议", "", (90.0, 24.0), &rooms, 1.0).1, Why::Moved);
        // it ends at the colon
        assert_eq!(place("17", "", (290.0, 50.0), &rooms, 1.0).1, Why::Moved);
        // 2 is not a part of 302, nor 30 of 302
        assert_eq!((place("2", "", (90.0, 20.0), &rooms[..1].to_vec(), 1.0).1, place("30", "", (90.0, 20.0), &rooms[..1].to_vec(), 1.0).1), (Why::InSentence, Why::InSentence));
    }

    /// The underscore was read in one row only. That must not draw the press away from the row it was on.
    #[test]
    fn a_sign_that_was_not_read_does_not_lead_to_the_next_row() {
        let files = vec![line(20.0, &[("发", 100.0), ("票", 114.0), ("2026", 134.0), (".pdf", 166.0)]), line(48.0, &[("发", 100.0), ("票", 114.0), ("_2026", 128.0), ("(1)", 170.0)])];
        let (to, why) = place("发票_2026", "", (80.0, 22.0), &files, 1.0);
        assert!(to.1 < 30.0, "{to:?} {why:?}");
    }

    #[test]
    fn what_is_not_clear_stays_where_it_was() {
        let at = (90.0, 24.0);
        let stays = |name: &str, what: &str, lines: &Lines, why| assert_eq!(place(name, what, at, lines, 1.0), (at, why), "{name}, {what}");
        let twice = vec![line(20.0, &[("启", 100.0), ("动", 114.0)]), line(50.0, &[("启", 100.0), ("动", 114.0)])];
        stays("启动", "按钮", &twice, Why::Alike);
        let sentence = vec![line(20.0, &[("点", 100.0), ("保", 114.0), ("存", 128.0), ("以", 142.0), ("后", 156.0)])];
        stays("保存", "按钮", &sentence, Why::InSentence);
        // one of the two letters was not read, and nothing stands in its place
        stays("保存", "按钮", &vec![line(20.0, &[("保", 100.0)])], Why::NotFound);
        // it was read as something else, and no other place looks like it
        assert_eq!(place("保存", "按钮", at, &vec![line(20.0, &[("保", 100.0), ("荐", 114.0)])], 1.0).1, Why::Moved);
        // the small thing beside the words, or a place in a text
        let row = vec![line(20.0, &[("网", 100.0), ("络", 114.0)])];
        for what in ["“网络”那一行前面的小三角", "网络右边的开关", "“网络”后面的输入框", "放光标到网络后面", "the arrow before it"] {
            stays("网络", what, &row, Why::NotTheWords);
        }
        assert_eq!(place("网络", "左侧列表里的网络", at, &row, 1.0).1, Why::Moved);
        assert_eq!(place("网络", "", at, &vec![], 1.0).1, Why::NotFound);
    }

    /// The same answers as the script with which the rules were tried: `experiments/first-look/alike.py` writes them down.
    #[test]
    #[ignore = "needs SAYHAND_PARITY, the file with what was read and what came of it"]
    fn as_it_was_tried() {
        let text = std::fs::read_to_string(std::env::var("SAYHAND_PARITY").unwrap()).unwrap();
        let (mut all, mut other) = (0, vec![]);
        for l in text.lines() {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            let n = |v: &serde_json::Value| v.as_f64().unwrap();
            let corner = (n(&v["corner"][0]), n(&v["corner"][1]));
            let word = |w: &serde_json::Value| Word { text: w[0].as_str().unwrap().into(), at: [corner.0 + n(&w[1]) / 2.0, corner.1 + n(&w[2]) / 2.0, corner.0 + n(&w[3]) / 2.0, corner.1 + n(&w[4]) / 2.0] };
            let lines: Lines = v["read"].as_array().unwrap().iter().map(|l| l.as_array().unwrap().iter().map(word).collect()).collect();
            let at = (n(&v["at"][0]), n(&v["at"][1]));
            let (to, why) = place(v["name"].as_str().unwrap(), "", at, &lines, 1.0);
            all += 1;
            if (to.0 - n(&v["to"][0])).abs() > 0.1 || (to.1 - n(&v["to"][1])).abs() > 0.1 {
                other.push(format!("{} {at:?}: {to:?} {why:?}, not {} {}", v["name"], v["to"], v["why"]));
            }
        }
        println!("{all} compared, {} are different\n{}", other.len(), other.join("\n"));
        assert!(all > 1000 && other.is_empty());
    }

    /// The reader itself, with real pictures of a screen. For every line of SAYHAND_PARITY the picture it is about is read anew.
    #[test]
    #[ignore = "needs SAYHAND_PARITY and the pictures it names, and a Windows that reads Chinese"]
    fn reads_what_the_script_has_read() {
        let text = std::fs::read_to_string(std::env::var("SAYHAND_PARITY").unwrap()).unwrap();
        assert!(ready());
        let (mut frames, mut all, mut as_tried, mut took) = (std::collections::HashMap::new(), 0, 0, vec![]);
        for l in text.lines() {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            if v["name"] == "" {
                continue;
            }
            let n = |v: &serde_json::Value| v.as_f64().unwrap();
            let f = frames.entry(v["pic"].as_str().unwrap().to_string()).or_insert_with_key(|p| Frame::load(std::path::Path::new(p)).unwrap());
            let (to, why, ms) = put_right(f, (n(&v["at"][0]), n(&v["at"][1])), v["name"].as_str().unwrap(), "", 1.0);
            all += 1;
            took.push(ms.as_secs_f64() * 1000.0);
            if (to.0 - n(&v["to"][0])).abs() < 3.0 && (to.1 - n(&v["to"][1])).abs() < 3.0 {
                as_tried += 1;
            } else {
                println!("{} at {}: {to:?} {why}, not {} {}", v["name"], v["at"], v["to"], v["why"]);
            }
        }
        took.sort_by(f64::total_cmp);
        println!("{as_tried} of {all} as the script; {:.1} ms, 95 % within {:.1} ms", took[all / 2], took[all * 95 / 100]);
        assert!(as_tried * 100 >= all * 97);
    }
}
