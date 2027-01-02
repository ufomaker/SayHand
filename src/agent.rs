//! The main loop between speech input, the model and the executor. Single-threaded state; everything else sends it events.
use crate::action::{ACT, Action, Pen, WATCH, WaitFor, aside, beside, draws, ends_the_answer, fields};
use crate::audio::{self, AudioEv, Source};
use crate::capture;
use crate::config::Config;
use crate::vision::{Ask, Target as Pressed, Vision, Link, ModelEv, Place as From};
use crate::frame::{FULL, Frame, FrameStore, Over, Rect, Settle};
use crate::displays::{self, View};
use crate::input_hook::{GuardEv, Touch};
use crate::executor::{ANY_WINDOW, Basis, Job, Kind, NOT_SEEN, Next, OUT_OF_REACH, Outcome, TARGET_CHANGED};
use crate::annotate::{self, Cmd, Effect, How, Ink, Look, P, Place, Seen, Shape, Stay};
use crate::ledger::{Hold, Ledger};
use crate::level_meter::{Hint, Monitor, db};
use crate::overlay::{Bar, Press, Tip};
use crate::{fast, keys, say, settings_window, ui};
use crate::log::Log;
use crate::laps::Laps;
use crate::snaps::Snaps;
use crate::film_store::Film;
use crate::frame_history::Pages;
use crate::sim::Sim;
use crate::phrases;
use crate::trouble::Trouble;
use crate::track::{Ids, News, Target, Tracker};
use crate::crops::{self, Whole};
use serde_json::json;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

#[path = "push_to_talk.rs"]
mod push_to_talk;
pub use push_to_talk::{Ears, Hearing};
use push_to_talk::{Talk, Unwritten};
#[path = "kept.rs"]
mod kept;
use kept::Kept;
#[path = "open_mic.rs"]
mod open_mic;
use open_mic::SoFar;
pub use open_mic::ListenEv;
#[path = "word_by_word.rs"]
mod word_by_word;
use open_mic::Talked;
#[path = "overtaken.rs"]
mod overtaken;
#[path = "in_between.rs"]
mod in_between;
#[path = "beside.rs"]
mod beside;
#[path = "answers.rs"]
mod answers;
#[path = "told.rs"]
mod told;
#[path = "marking.rs"]
mod marking;
#[path = "acting.rs"]
mod acting;
#[path = "consent.rs"]
mod consent;
#[path = "ending.rs"]
mod ending;
#[path = "on_time.rs"]
mod on_time;
#[path = "reason.rs"]
mod reason;
use reason::Reason;
use in_between::{Between, FOLLOWS};

/// Looks after a pause: a half sentence, a dictation or a risky request may be complete now. The first comes after `live.pause()`,
/// the second so much later.
const SILENCE_LOOKS: usize = 2;
const SECOND_LOOK: Duration = Duration::from_millis(800);
const PHRASE_SETTLED: Duration = Duration::from_millis(450);
/// So long after its end a task is cleared away, unless it stands by.
const DONE_CLEAR: Duration = Duration::from_secs(3);
/// Why a task goes: it was over; or what was said was never meant for us.
const WAS_OVER: &str = "完成";
const NOT_FOR_US: &str = "非指令";
/// So many times it may turn out that this was not meant for it. Then it is over.
const IN_VAIN: u32 = 2;
const CHATTER_CLEAR: Duration = Duration::from_secs(8);
/// Texts that were meant to stay are looked at twice after everything is done: after the second of these, and then after the first.
const TIDY_AFTER: [Duration; 2] = [Duration::from_secs(120), Duration::from_secs(30)];
/// So many looks at a screen that is still busy before the model is told for how long that has been so, and so many one after another before
/// it is only looked at now and then: after `WAIT_NET`, and twice as long every time.
const WAIT_TOLD: u32 = 2;
const WAIT_LOOKS: u32 = 6;
const WAIT_NET: Duration = Duration::from_secs(5);
/// A screen that has changed and then stands still for this long is looked at without waiting for the net. Every time that was for nothing
/// it has to stand still twice as long, so something that moves on every few seconds is soon left alone; beyond the last there is the net.
const STILL: Duration = Duration::from_millis(1500);
const STILL_MOST: Duration = Duration::from_secs(6);
/// Without an answer from the model, or with the line of the speech model gone, it is tried again later and later, at most this far apart and this often.
const RETRY_MOST: Duration = Duration::from_secs(60);
const RETRIES: u32 = 30;
/// An open task in which nothing is under way and nothing is waited for has stalled. In 592 logs, 547 such moments: whenever it went on by itself
/// that took 1.5 s at most, and what stood still for longer stayed so until the user did something.
const STALLED: Duration = Duration::from_secs(4);
/// One that takes the questions and does not answer may be back any moment, so it is not left alone for that long.
const QUIET_MOST: Duration = Duration::from_secs(20);
/// What was done before the present task, for "the same again" and for going on later. The last few are told with more of their steps.
const EARLIER: usize = 8;
const EARLIER_FOR: Duration = Duration::from_secs(2 * 3600);
const EARLIER_LAST: usize = 3;
const EARLIER_STEPS: [usize; 2] = [8, 2];
/// So many failures in a row, and the conversation goes on without the line.
const LINE_FAILURES: u32 = 3;
/// After that the line gets another chance.
const LINE_PAUSE: Duration = Duration::from_secs(60);
/// From so many answers in a row without mouse or keyboard on, the model is told how many there were.
const ONLY_LOOKING: u32 = 8;
/// From this share of its limit on, the model is told once that the old pictures are about to go.
const CLEARING_SHARE: f64 = 0.85;
/// However much a conversation begins with, there is room for this share of the limit on top of it.
const ROOM_SHARE: f64 = 0.5;
/// Whoever reads the log of a task for the first time gets about so many of its last lines in full, and of those before them what matters later.
/// The border moves in steps, so that most of the text stays as it was.
const LINES_IN_FULL: usize = 40;
const LINES_BLOCK: usize = 20;
/// The most of an old line, and of the words the user had said by then.
const OLD_LINE: usize = 100;
const WORDS_TOLD: usize = 80;
/// So often in a row it is asked again when nothing at all came back.
const NUDGES: u8 = 2;
/// Earlier screens the model wanted to see go along with this many questions; at most so many at a time.
const BACK_FOR: u32 = 3;
const BACK_MOST: usize = 4;
/// About as much one earlier screen takes in a conversation. It may get longer by that, or it would be begun anew right after looking back,
/// without what was looked up.
const BACK_TOKENS: u64 = 2500;
/// While a task is going on, a word counts for the talk nothing was done about with the pause before it, but with no more than this.
const PIECE: Duration = Duration::from_secs(2);
/// More talk than any limit: what is said is no part of the task any more.
const SHUT: Duration = Duration::MAX;
/// Between steps that are told on one line.
const THEN: &str = ", then ";
/// A finished mark is on the captured picture after this long.
const SHOWN: Duration = Duration::from_millis(150);
/// So long the screen gets to react to a click of the user.
const REACTED: Duration = Duration::from_millis(600);
/// And so long after the newest key, for the user may be typing a word.
const TYPED: Duration = Duration::from_millis(900);
/// "Listening" stands at the top of the screen for so long after the beginning.
const GREETING: Duration = Duration::from_millis(2500);

/// The rest of an answer is given up if nothing of it has come in for so long after its last step was done.
const ROW_WAIT: Duration = Duration::from_millis(500);
/// Where the next question waits for the end of the answer anyway, nothing is gained by that: GPT often sends nothing for seconds while it writes
/// a long text, and then all of it at once with the steps that follow.
const ROW_WAIT_ALONE: Duration = Duration::from_secs(8);
const HOTKEY: &str = "快捷键";
const STARTED: &str = "started";
/// Words that come so soon after the user has stopped everything were said before that.
const DEAF: Duration = Duration::from_millis(1000);
/// The result of a step that was written in a way the program does not know begins with this, and shows so much of it.
const UNREAD: &str = "not carried out: the program cannot read it";
const UNREAD_SHOWN: usize = 300;
/// Whoever has pressed or typed something in another program so short a time ago is still at it.
const OWN_HAND: Duration = Duration::from_secs(5);
/// The place it is to go to does not exist. At the edge, where it was moved to at first, there may be something else to press.
const BESIDE: &str = "not carried out: there is no such place on the picture";
/// An enlarged look has not found there what it wanted to press: something else would be pressed.
const NOT_THERE: &str = "not carried out: enlarged, that place does not show";
/// If it wants to press the same place all the same, it may. So near is the same.
const SAME_PLACE: i32 = 12;
/// Why steps were left out, for the model and for the user.
type Left = (&'static str, &'static str);
const SPOKE: Left = ("not done: the user spoke or took over first", "有新的输入");
const FAILED_BEFORE: Left = ("not done: the step before could not be done", "前一步失败");
const ELSE_FIRST: Left = ("not done: the user wanted something else first. If this is still wanted after that, go on with it from what the screen shows then", "已改为执行新指令");
const HALF: &str = "not shown: the user was still in the middle of the sentence. Answer all of it";
/// So the model is told of the end of a sentence that it had answered already.
const TAIL: &str = "Your answer is on the screen. Before it was there the user had said the end of that sentence, which you did not know yet:";
const TAIL_THEN: &str = "If that changes nothing and asks for nothing else, done; do not say the same again in other words.";
/// What a yes was asked for is done once. Pages take a while to answer to it, and until then it is not pressed again.
const TOO_SOON: &str = "held back, nothing was pressed: the user agreed to pressing here once, you did so";
const ANSWERED_BY: Duration = Duration::from_secs(10);
/// Every press is to be checked, and this one does not say what is there. So often in a row it is sent back for that: whoever has left it
/// out once goes on doing so, but learns it again when told.
const UNNAMED: &str = "not carried out: just before it is pressed the place is looked at enlarged, and for that its \"target\" is needed";
const UNNAMED_MOST: usize = 2;
/// And after so many in a row nobody stands in its way any more.
const NOT_THERE_MOST: usize = 2;
/// The ways in which the user stops a task.
const HOTKEY_STOP: &str = "连按两次 Esc";
const PRESSED_STOP: &str = "停止按钮";
const BEGUN: &str = "the user confirmed, and the steps you had ready for this were begun at once; see below what came of them, and do not do them again";
const SOMETHING_ELSE: &str = "the user did not confirm and said something else";
/// Without these words it might ask again and again while nobody is there.
const NOT_IN_TIME: &str = "not done: the user was asked and did not confirm within 10 seconds, which counts as a no. Leave it undone and do not ask for it again unless they say so; go on with what does not need it, or tell them that it was not done";
const NOT_AGAIN: &str = "not asked again: they did not confirm the last time and have said nothing since";
const CONFIRMED: &str = "the user confirmed; do exactly this step now, once";
const STOPPED: &str = "The user stopped this before it was finished.";
const FINISHED: &str = "It was finished.";
/// So many of the things the user has done while the work rested are told to the model, and kept.
const TOUCHES_TOLD: usize = 4;
const TOUCHES_KEPT: usize = 12;
/// What the user did themselves, and where; never which key.
type Touched = (Touch, Option<(i32, i32)>);

pub enum Ev {
    Listen(u64, ListenEv),
    Model(u64, (u32, u32), ModelEv),
    Executed(Outcome),
    Guard(GuardEv),
    ScreenWaited(u64),
    Audio(AudioEv),
    /// What marks point at has moved, or is gone.
    Track(News),
    /// What was said while the key was held, or what to tell the user instead; and the recording if it could not be written down.
    Written(u64, Result<String, String>, Unwritten),
    /// What has been said so far; the key is still held.
    SoFar(u64, SoFar),
    /// Whether somebody is speaking while the key is held, or what they said is not written down yet.
    Speaks(u64, bool),
    Typed(crate::console_input::Typed),
    /// The program goes on without this agent: with other settings, or not at all.
    Leave,
}

/// So much of what the model calls its target is kept.
const WHAT: usize = 40;
/// What a step tells that was carried out, with whatever there is to say about it.
const DONE: &str = "done";
/// A program without a window is taken to be starting for so long.
const STARTING: Duration = Duration::from_secs(20);
/// What is known about a program that was opened. Whether the window is the right one nobody can tell but the model.
const WINDOW_CAME: &str = "done; another window than before is in front now";
const NO_WINDOW_YET: &str = "later the window in front is still the one from before. If that is not the program, it is still starting, and opening it again \
may give a second one";
/// Scrolling has not moved anything. That is not to be seen on the next picture.
const STUCK: &str = "done, but nothing on the screen has moved: it is most likely at its end in this direction already, or what is under the pointer cannot be scrolled";

/// What has come of a step, for the program. The model reads `Step::result`, which says more; nobody has to find it out from those words.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Came {
    /// It is being done.
    Begun,
    /// It was carried out. Whether that has helped is for the model to see.
    Done,
    /// It was not, or it was broken off.
    Not,
    /// Neither: a practice run, a question to the user, or something the user or the program has done.
    Other,
}

struct Step {
    id: usize,
    flight: u64,
    text: String,
    /// The same for the user.
    label: String,
    private: bool,
    /// Only something of ours on the screen, nothing done to the computer.
    mark: bool,
    /// The mark this step has put on the screen.
    made: Option<String>,
    came: Came,
    result: String,
    /// The function call it comes from.
    call: String,
    /// Where it pressed.
    point: Option<(i32, i32)>,
    /// Nothing on the screen was seen to change after it.
    unmoved: bool,
    /// What it pressed, in the model's words.
    what: Option<String>,
    /// And whether that is small, so that it may well have been missed.
    small: bool,
    /// All of what it noted or answered.
    words: Option<String>,
    /// What was to be done to the computer, with the places on the virtual desktop. `text` has them as they are on the picture that is
    /// uploaded along with it, or the model would press where its picture has something else.
    acts: Vec<Action>,
    /// It opened a program, and by then no window of it had come: the one in front was still this one.
    behind: Option<(u64, Instant)>,
    /// This is no step of ours: what the user has done meanwhile, and where on the virtual desktop.
    theirs: Option<Vec<Touched>>,
}

/// One line of the log, and the last step it is about.
struct Line {
    step: usize,
    text: String,
}

/// Old steps in a row, told by how often each of them was done.
#[derive(Default)]
struct Few {
    from: usize,
    to: usize,
    last: String,
    names: Vec<(String, usize)>,
}

impl Few {
    fn add(&mut self, n: usize, name: &str, line: String) {
        if self.names.is_empty() {
            self.from = n;
        }
        (self.to, self.last) = (n, line);
        match self.names.iter_mut().find(|k| k.0 == name) {
            Some(k) => k.1 += 1,
            None => self.names.push((name.into(), 1)),
        }
    }

    fn told(&mut self) -> String {
        let few = std::mem::take(self);
        match few.names.len() {
            0 => String::new(),
            _ if few.from == few.to => format!("\n{}", few.last),
            _ => format!("\n{} to {}. {}", few.from, few.to, few.names.iter().map(|(n, k)| format!("{n} x{k}")).collect::<Vec<_>>().join(", ")),
        }
    }
}

/// The end of a longer text.
fn ending(s: &str, n: usize) -> String {
    match s.chars().count().checked_sub(n) {
        Some(over) if over > 0 => format!("…{}", s.chars().skip(over).collect::<String>().trim_start()),
        _ => s.into(),
    }
}

/// The beginning of a longer text.
fn clip(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => format!("{}…", s[..i].trim_end()),
        None => s.into(),
    }
}

impl Step {
    /// A name or a note.
    fn aside(&self) -> bool {
        aside(self.name())
    }

    /// Worth a line of its own long afterwards: what was written, opened, answered or noted, and what the user did.
    fn stays(&self) -> bool {
        self.aside() && self.name() != WATCH || self.theirs.is_some() || ["type_text", "open_app", "reply", "ask_confirm"].contains(&self.name())
    }

    /// What kind of step it is, by the name of the function. Of several in one line the first.
    fn name(&self) -> &str {
        self.text.split('(').next().unwrap_or_default()
    }

    /// Presses a mouse button once or twice at a place and lets it go.
    fn clicks(&self) -> bool {
        matches!(self.name(), "click" | "double_click" | "right_click")
    }

    /// Does nothing but let time go by.
    fn waits(&self) -> bool {
        matches!(self.name(), "wait" | "look_again" | "pause")
    }

    fn plain(id: usize, text: &str, label: &str, came: Came, result: &str) -> Self {
        Self { id, flight: 0, text: text.into(), label: label.into(), private: false, mark: false, made: None, came, result: result.into(), call: String::new(), point: None, unmoved: false, what: None, small: false, words: None, acts: vec![], behind: None, theirs: None }
    }

    /// From now on it is told with the places as they are on this picture.
    fn put_on(&mut self, frame: &Frame, sent: (u32, u32)) {
        if self.acts.iter().any(|a| a.point().is_some()) {
            let on = |a: &Action| a.clone().with_points(|p| frame.from_desktop(p.0 as f32, p.1 as f32, sent)).describe();
            self.text = self.acts.iter().map(on).collect::<Vec<_>>().join(THEN);
        }
        let Some(all) = self.theirs.as_ref().filter(|t| !t.is_empty()) else { return };
        let place = |p: (i32, i32)| {
            let (x, y) = frame.from_desktop(p.0 as f32, p.1 as f32, sent);
            if x >= 0 && y >= 0 && x < sent.0 as i32 && y < sent.1 as i32 { format!("at ({x}, {y})") } else { "on another screen".into() }
        };
        let mut did: Vec<String> = all.iter().map(|&(touch, at)| match (touch, at.map(place)) {
            (Touch::Key, _) => "typed something".into(),
            (Touch::Button, Some(p)) => format!("clicked {p}"),
            (Touch::Button, None) => "clicked, but that reached no program".into(),
            (Touch::Wheel, Some(p)) => format!("scrolled {p}"),
            (Touch::Wheel, None) => "scrolled, but that reached no program".into(),
        }).collect();
        did.dedup();
        let left = did.len().saturating_sub(TOUCHES_TOLD);
        let more = if left > 0 { "... " } else { "" };
        self.result = format!("{more}they {}; the screen may be different now, and what they have changed stays as they left it", did[left..].join(", then "));
    }

    /// The user does something more. A turn of the wheel and a word are many events, but one thing they do.
    fn also(&mut self, t: Touched) {
        if let Some(all) = &mut self.theirs {
            all.pop_if(|last| last.0 == t.0 && t.0 != Touch::Button);
            all.push(t);
            if all.len() > TOUCHES_KEPT {
                all.remove(0);
            }
        }
    }

    /// The step in words, for the model.
    fn told(&self) -> String {
        self.what.as_ref().map_or_else(|| self.text.clone(), |w| format!("{} on {w:?}", self.text))
    }
}

struct Task {
    id: u64,
    heard: String,
    steps: Vec<Step>,
    /// Last speech or finished step.
    touched: Instant,
    last_heard: Instant,
    finished: Option<Instant>,
    /// What it was called then, and how much had been said and done, in words and steps.
    was: Option<String>,
    over: (usize, usize),
    /// So much of it was another task, which stands on record already.
    recorded: (usize, usize),
    /// So many questions about new words have led to nothing since it was over, and how far the last of them had read.
    vain: (u32, usize),
    /// What the user did not say yes to in time, and how much of their words was there then.
    lapsed: (usize, Vec<String>),
    /// Speech since the last pause, for whole-phrase checks.
    utterance: String,
    phrase_checked: bool,
    /// When the first words came that no question with a picture has covered yet.
    unseen: Option<Instant>,
    /// What was said last counts as said to us.
    for_us: bool,
    /// How long people have talked since the model last took something up, or their words were last taken as meant for us.
    talked: Duration,
    /// Something was said after the task was over. Whether it is taken up again for that depends on whom it was meant for.
    more: bool,
    /// Something in this task was meant for us, so it is more than chatter.
    engaged: bool,
    silence_looks: usize,
    screen_waits: u32,
    /// There has been one look on top of these, for the screen had changed before the model said that it wants to wait for it.
    glanced: bool,
    /// So many looks were taken because the screen had come to rest, and the last question was one of them.
    stills: u32,
    still: bool,
    peeked: Instant,
    /// So many times in a row the model could not be reached.
    trouble: u32,
    /// Nothing more to do until the user speaks again.
    resting: bool,
    /// The user does the next step by hand, and is shown the one after it once they have.
    step: bool,
    /// What was agreed on goes on until the user says that it is over, so no time that passes ends it.
    lasting: bool,
    /// So many times has the user taken over since they last spoke to us.
    taken: u32,
    /// So much of what was heard was meant for us.
    meant: usize,
    /// Answers in a row that did nothing with mouse or keyboard, since the last words.
    only_looked: u32,
    /// The last answer has called no function and only written something. It is told so with the next question.
    wrote: bool,
    /// So often has it been asked again because nothing came of an answer. After that something has to happen first.
    nudged: u8,
    /// How much of what was heard was known when a question was asked, so that every step can be told with the words it came from.
    knew: std::collections::BTreeMap<u64, usize>,
    /// The last answer that the user could read, and how much had been said by then.
    replied: Option<(u64, usize)>,
    /// So much of what was heard has led to a step or an answer.
    led: usize,
    /// So much of it was known to an answer that is there by now, whatever that has made of it.
    read: usize,
    /// So much of it had been heard when the model wanted to wait for the user although nothing had come of the words, and was asked again.
    pressed: usize,
    /// Something is going on on the screen that has to be over first: the last look at it, and what it showed.
    waiting: Option<(Instant, Arc<Frame>)>,
    waiting_since: Instant,
    /// So soon the model wants to look again; None: once it is over there, or now and then.
    look_in: Option<Duration>,
    /// Earlier screens the model wants to see, and with how many more questions.
    back: Vec<(i32, Arc<Vec<u8>>)>,
    back_for: u32,
    /// When the user last said something that was certainly for us.
    spoken: Instant,
    /// The model could not be reached: when to try again.
    again: Option<Instant>,
    /// The newest answer that wanted to press something was sent back because its target had changed.
    sent_back: bool,
    /// Where it wanted to press something that a second look did not find there, since the last press.
    not_there: Vec<(i32, i32)>,
    /// How many presses were sent back because nobody knew what they were for.
    unnamed: usize,
    /// Where something was pressed because the user had agreed to it, and when that was last done.
    agreed: Vec<((i32, i32), Instant)>,
    /// The newest words are a whole sentence: they were typed, or the key was let go after them.
    whole: bool,
    /// Somebody goes on speaking, or more is on its way.
    open: bool,
    /// When the first question of this task was asked, what the model had cost until then, and how many answers there were since.
    begun: Option<(Instant, f64)>,
    answers: u32,
    /// The user has been told what it took.
    told: bool,
    /// The last name the model gave it.
    called: Option<String>,
}

impl Task {
    /// Whether it wants to press there although it has been told that a second look did not find it at that place.
    fn insists(&self, p: (i32, i32)) -> bool {
        self.not_there.len() >= NOT_THERE_MOST || self.not_there.iter().any(|o| (o.0 - p.0).abs().max((o.1 - p.1).abs()) <= SAME_PLACE)
    }

    /// So long ago what the user had agreed to was pressed here, and the screen has not answered yet.
    /// None: with the enter key, which presses whatever was pressed last.
    fn too_soon(&self, p: Option<(i32, i32)>) -> Option<Duration> {
        let since: Vec<_> = self.steps.iter().rev().filter(|s| !s.acts.is_empty()).take_while(|s| s.unmoved).filter_map(|s| s.point).collect();
        let here = |a: &&((i32, i32), Instant)| p.is_none_or(|p| close_by(a.0, p)) && since.iter().any(|&q| close_by(a.0, q));
        self.agreed.iter().filter(here).map(|a| a.1.elapsed()).min().filter(|&ago| ago < ANSWERED_BY)
    }

    fn new(id: u64, whole: bool) -> Self {
        let now = Instant::now();
        Self {
            id,
            heard: String::new(),
            steps: vec![],
            touched: now,
            last_heard: now,
            finished: None,
            was: None,
            over: (0, 0),
            recorded: (0, 0),
            vain: (0, 0),
            lapsed: (0, vec![]),
            utterance: String::new(),
            phrase_checked: true,
            unseen: None,
            for_us: false,
            talked: Duration::ZERO,
            more: false,
            engaged: false,
            silence_looks: 0,
            screen_waits: 0,
            glanced: false,
            stills: 0,
            still: false,
            peeked: now,
            agreed: vec![],
            trouble: 0,
            resting: false,
            step: false,
            lasting: false,
            taken: 0,
            meant: 0,
            only_looked: 0,
            wrote: false,
            nudged: 0,
            knew: Default::default(),
            replied: None,
            led: 0,
            read: 0,
            pressed: 0,
            waiting: None,
            waiting_since: now,
            look_in: None,
            back: vec![],
            back_for: 0,
            spoken: now,
            again: None,
            sent_back: false,
            not_there: vec![],
            unnamed: 0,
            whole,
            open: false,
            begun: None,
            answers: 0,
            told: false,
            called: None,
        }
    }

    /// How long ago the newest words came, and what can be heard now. Only facts: whether more will follow nobody knows, not even from a key that
    /// is still held.
    fn silence(&self) -> String {
        let ms = self.last_heard.elapsed().as_millis();
        if self.open { format!("The last of these words came {ms} ms ago, and somebody is speaking right now") } else if self.whole { format!("That was said completely, {ms} ms ago") } else { format!("Silence since the last word: {ms} ms") }
    }

    /// Whatever is waited for from now on is something else.
    fn wait_anew(&mut self) {
        (self.screen_waits, self.glanced, self.stills, self.still) = (0, false, 0, false);
    }

    /// The user has said something to us.
    fn spoken_to(&mut self) {
        self.meant = self.heard.len();
        self.spoken = Instant::now();
        // talk in the background does not count, only words for us
        (self.only_looked, self.taken) = (0, 0);
        self.talked = Duration::ZERO;
    }

    /// An answer to these words has led to something.
    fn led_to(&mut self, heard: usize) {
        self.led = self.led.max(heard);
    }

    /// Nothing is left to do.
    fn ends(&mut self) {
        // to say so once more is not to have done anything
        if self.finished.is_none() {
            self.vain = (0, 0);
        }
        (self.finished, self.over) = (Some(Instant::now()), (self.led, self.steps.len()));
    }

    /// What the executor still holds down, as far as the steps say.
    fn holding(&self) -> Vec<&str> {
        let since = self.steps.iter().rposition(|s| s.name() == "release" && s.came == Came::Done).map_or(0, |i| i + 1);
        self.steps[since..].iter().filter(|s| s.came == Came::Done).filter_map(|s| if let [Action::Hold { keys }] = &s.acts[..] { Some(keys.as_str()) } else { None }).collect()
    }

    /// What was said from this place on. Should the place ever lie inside a character, all of that character was: rather heard twice than
    /// lost.
    fn since(&self, at: usize) -> &str {
        &self.heard[self.heard.floor_char_boundary(at)..]
    }

    /// Words that were not meant for us go, and what was done about them goes with them: it must not count for the words that come next.
    fn forget_talk(&mut self) {
        self.heard.truncate(self.meant);
        self.unseen = None;
        self.led = self.led.min(self.meant);
        self.read = self.read.min(self.meant);
        self.pressed = self.pressed.min(self.meant);
        self.vain.1 = self.vain.1.min(self.meant);
        self.over.0 = self.over.0.min(self.meant);
        self.recorded.0 = self.recorded.0.min(self.meant);
        self.replied = self.replied.map(|(f, heard)| (f, heard.min(self.meant)));
    }

    /// Something has already been done about everything that was said.
    fn dealt_with(&self) -> bool {
        self.led > 0 && self.nothing_new(self.since(self.led))
    }

    /// All that was said has been answered on the screen, and nothing was done since. So the user is looking at that.
    fn answered(&self) -> bool {
        let last = self.steps.iter().rfind(|s| !s.aside() && s.theirs.is_none()).map(Step::name);
        self.dealt_with() && last.is_some_and(|n| ["reply", "ask_confirm", "draw", "label", "edit_text", "move_mark", "restyle"].contains(&n))
    }

    /// Something was said since an answer last knew all the words, while the work was going on.
    fn spoken_up(&self) -> bool {
        self.finished.is_none() && self.led > 0 && self.read > 0 && !self.nothing_new(self.since(self.read))
    }

    /// These words say nothing that could change what was decided before them: "吧。" after "擦掉". In a dictation every word counts,
    /// but there has to be one.
    fn nothing_new(&self, words: &str) -> bool {
        words.is_empty() || phrases::is_tail(words) && !self.steps.iter().any(|s| s.name() == "type_text")
    }

    /// Answers so far that did something, however many steps each had, without those that only drew or wrote on the screen.
    #[cfg(test)]
    fn acts(&self) -> usize {
        self.steps.iter().filter(|s| !s.mark).map(|s| s.flight).collect::<std::collections::BTreeSet<_>>().len()
    }

    /// `screens`: one line about the displays, empty when there is only one.
    fn prompt(&self, screens: &str, seen: &Seen) -> String {
        let mut s = if screens.is_empty() { String::new() } else { format!("{screens}\n") };
        s += &self.said("What the user has said in this task", &self.heard);
        s += "Steps so far:";
        if self.steps.is_empty() {
            s += " none";
        }
        // a mark is described where the marks are listed; the log only says that it was made. Everything that changed one afterwards stays
        // as it was, and so does the last of several drawings of the same mark: that is how the model knows what it has corrected already.
        let there = |id: &str| seen.marks.iter().any(|m| m.id == id);
        let short = |i: usize, id: &str| {
            let same = |s: &Step| s.made.as_deref() == Some(id);
            let (before, after) = (self.steps[..i].iter().any(same), self.steps[i + 1..].iter().any(same));
            after || there(id) && !before || self.steps[i].name() == "reply" && seen.past.iter().any(|p| p.id == id)
        };
        s + &self.story(&self.lines(true, short))
    }

    /// The log, and between its lines what the user had said by then. Told apart, nobody can see whether the last words have been answered, and
    /// a conversation that began after the answer gave it once more (2026-12-30: 12 times in 11 minutes).
    fn story(&self, lines: &[Line]) -> String {
        let (mut s, mut words, mut few) = (String::new(), 0, Few::default());
        let old = lines.len().saturating_sub(LINES_IN_FULL) / LINES_BLOCK * LINES_BLOCK;
        for (i, l) in lines.iter().enumerate() {
            let st = &self.steps[l.step];
            let known = self.knew.get(&st.flight).map_or(words, |k| self.heard.floor_char_boundary(*k));
            if known > words {
                let new = self.heard[words..known].trim();
                if !new.is_empty() {
                    s += &format!("{}\n   The user: {}", few.told(), ending(new, WORDS_TOLD));
                }
                words = known;
            }
            if i < old && !st.stays() {
                few.add(i + 1, st.name(), clip(&l.text, OLD_LINE));
                continue;
            }
            s += &format!("{}\n{}", few.told(), if i < old && !st.aside() { clip(&l.text, OLD_LINE) } else { l.text.clone() });
        }
        s += &few.told();
        let (tail, new) = self.after_it(lines.last().map_or(0, |l| self.steps[l.step].flight), words);
        if words > 0 && !tail.is_empty() {
            s += &format!("\n{TAIL} {}\n{TAIL_THEN}", ending(tail, WORDS_TOLD));
        }
        match (words, new.is_empty()) {
            (0, _) => {}
            (_, true) if !tail.is_empty() => {}
            (_, true) => s += "\nThe user has said nothing more since that was decided",
            (_, false) => s += &format!("\nSince then the user has said: {}", ending(new, WORDS_TOLD)),
        }
        s
    }

    /// What was said since `from`, which this answer did not know: what had been said when it could be read, and what came after that.
    fn after_it(&self, flight: u64, from: usize) -> (&str, &str) {
        let read = self.replied.filter(|a| a.0 == flight).map_or(from, |a| a.1.max(from));
        let (from, read) = (self.heard.floor_char_boundary(from), self.heard.floor_char_boundary(read));
        (self.heard[from..read].trim(), self.heard[read..].trim())
    }

    fn said(&self, what: &str, words: &str) -> String {
        format!("{what}: {words}\n{}\n", self.silence())
    }

    /// The log line by line. What one answer has put on the screen goes on one line if `short` says so, by the names of the marks.
    /// `notes`: with the names and what the model wrote down for later.
    fn lines(&self, notes: bool, short: impl Fn(usize, &str) -> bool) -> Vec<Line> {
        let mut all: Vec<Line> = vec![];
        // the names so far on a line that can still grow, and what they belong to
        let mut open: Option<(u64, &str, String)> = None;
        for (i, st) in self.steps.iter().enumerate().filter(|(_, s)| notes || !s.aside()) {
            let Some(id) = st.made.as_ref().filter(|id| short(i, id)) else {
                open = None;
                all.push(Line { step: i, text: format!("{}. {} -> {}", all.len() + 1, st.told(), st.result) });
                continue;
            };
            let mut name = format!("{} {id:?}", st.name());
            if st.text.ends_with("finished=false)") {
                name += " (finished=false)";
            }
            let names = match open.take().filter(|o| o.0 == st.flight && o.1 == st.result) {
                Some((_, _, names)) => {
                    all.pop();
                    format!("{names}, {name}")
                }
                None => name,
            };
            all.push(Line { step: i, text: format!("{}. {names} -> {}", all.len() + 1, st.result) });
            open = Some((st.flight, &st.result, names));
        }
        all
    }
}

/// How things stood when a question was asked. What has come since then is news to whoever goes on from its answer.
#[derive(Clone)]
struct Known {
    task: u64,
    heard: usize,
    steps: usize,
    frame: Arc<Frame>,
    /// The picture was as sharp as it can be.
    sharp: bool,
    /// The newest of the earlier screens.
    page: i32,
    /// The earlier screens that the conversation has seen with this question.
    back: Vec<i32>,
    /// Somebody was speaking.
    open: bool,
    /// It was certain that nothing more would follow.
    whole: bool,
    /// The last step was to wait for something that may not be on the picture yet.
    awaits: bool,
    /// It was the user's turn, or the screen's, before this was asked.
    rested: bool,
    /// It has been told that the old pictures are about to go.
    clearing: bool,
    /// How long the conversation was with its first answer. None: this begins one.
    base: Option<u64>,
    /// The user's preferences it has been told.
    preferences: Arc<str>,
    asked: Instant,
}

/// A part of the screen of which the model wants to see, with the next picture, what has been there.
struct Filmed {
    flight: u64,
    /// Two corners on the desktop.
    part: [(i32, i32); 2],
    /// When the picture was taken that the model had in front of it.
    seen: Instant,
}

/// The answer from which the conversation goes on.
struct Head {
    flight: u64,
    at: From,
    calls: Vec<(String, String)>,
    tokens: u64,
    /// So many of them it has had from its first answer on.
    base: u64,
    known: Known,
    /// Nobody was waiting for it any more when it came, so nothing of it was done.
    void: bool,
}

/// A task that is over, was put off or was stopped.
struct Past {
    at: Instant,
    task: Task,
    ending: &'static str,
}

struct Flight {
    t0: Instant,
    why: Reason,
    basis: Basis,
    /// None for a question over the line: its answer is read to the end in any case, so that its cost is known.
    abort: Option<AbortHandle>,
    /// Only where nothing goes on from an answer: it ends as soon as nobody waits for it any more, see `see_out`.
    cancel: Option<AbortHandle>,
    known: Known,
    /// Something came of it, so that it is part of the conversation.
    won: bool,
    /// Some output arrived.
    got: bool,
    /// Its step was carried out; only more of them and the usage report are still to come.
    used: bool,
    /// Done was accepted. Only notes and the end of the stream still count.
    accepted_done: bool,
    hedged: bool,
    waits: Option<WaitFor>,
    /// One of its steps was not done and has to be decided anew, so there is nothing to wait for on the screen either.
    left_out: bool,
    /// Newest sign that more steps of this answer are on their way.
    alive: Instant,
    /// Newest sign of anything at all.
    heard_of: Instant,
    /// Some of it could not be read, and the model has to be told.
    misread: bool,
    /// So many milliseconds until it began to do something.
    first: Option<u64>,
    /// What it has thought so far, if that can be heard.
    thoughts: String,
    /// It has only written something, and that has been seen to.
    spoke: bool,
    /// Asked while the steps of another answer were being done.
    between: Option<Between>,
}

impl Drop for Flight {
    fn drop(&mut self) {
        if let Some(a) = &self.abort {
            a.abort();
        }
    }
}

struct Acting {
    flight: u64,
    generation: u64,
    /// What the step being done goes by.
    basis: Basis,
    running: Option<usize>,
    /// The picture the whole answer was decided on.
    seen: Basis,
    /// These words are known to whoever has decided that it is done like this.
    heard: usize,
    /// The user was asked before it and has said yes, as before something that cannot be taken back.
    agreed: bool,
    /// More steps of the same answer, in desktop coordinates. They are done one after another without asking in between. Whether they had
    /// the effect they were meant to have is for the model to say, from the next picture.
    queue: VecDeque<Queued>,
    /// Nothing more is taken from this answer: what follows cannot have been decided on that picture, or needs the user's word.
    closed: bool,
    /// The executor is through with what there is, and since then the rest of the answer is awaited.
    idle: Option<Instant>,
    /// The window in front when the newest step began.
    front: u64,
    /// Where this answer has pressed so far.
    pressed: Vec<(i32, i32)>,
    /// It is carried out even where its targets have changed since.
    insist: bool,
    /// Where its own texts and filled shapes lay that it has wiped: what is under them nobody has seen yet.
    wiped: Vec<[f32; 4]>,
}

impl Acting {
    /// `a`: in desktop coordinates.
    fn unseen(&self, a: &Action) -> bool {
        a.places().any(|p| self.wiped.iter().any(|r| annotate::holds(r, (p.0 as f32, p.1 as f32))))
    }
}

struct Queued {
    action: Action,
    call: String,
    target: Option<Pressed>,
}

/// Only for the log: would it have been right to press all the same?
struct HeldBack {
    step: usize,
    at: Instant,
    point: (i32, i32),
}

/// For the log.
fn told_in_numbers(r: Option<crate::frame::Recolored>) -> serde_json::Value {
    let short = |v: f64| (v * 100.0).round() / 100.0;
    r.map_or(serde_json::Value::Null, |r| json!({"changed": short(r.changed), "alike": r.alike.map(short), "contrast": [short(r.contrast.0), short(r.contrast.1)], "shift": r.shift.map(short)}))
}

fn close_by(p: (i32, i32), q: (i32, i32)) -> bool {
    (p.0 - q.0).abs() <= 16 && (p.1 - q.1).abs() <= 16
}

/// Both do the same at the same place.
fn alike(a: &Action, b: &Action) -> bool {
    let at = |s: &Action| match *s {
        Action::Click { x, y } => Some((0, (x, y))),
        Action::DoubleClick { x, y } => Some((1, (x, y))),
        Action::RightClick { x, y } => Some((2, (x, y))),
        _ => None,
    };
    match (at(a), at(b)) {
        (Some((i, p)), Some((j, q))) => i == j && close_by(p, q),
        (None, None) => a == b,
        _ => false,
    }
}

/// How long to wait before the `n`th try.
fn later(n: u32) -> Duration {
    Duration::from_secs(1 << n.min(6)).min(RETRY_MOST)
}

/// The picture on which a mark was put where it is.
struct Placed {
    id: String,
    /// Tells this place of the mark from earlier ones.
    stamp: u64,
    frame: Arc<Frame>,
    /// What it points at has gone.
    lost: bool,
}

impl Flight {
    fn new(why: Reason, basis: Basis, known: Known, abort: Option<AbortHandle>) -> Self {
        let now = Instant::now();
        Self { t0: now, why, basis, abort, cancel: None, known, won: false, got: false, used: false, accepted_done: false, hedged: false, waits: None, left_out: false, alive: now, heard_of: now, misread: false, first: None, thoughts: String::new(), spoke: false, between: None }
    }

    /// Only looks after the marks.
    fn looks(&self) -> bool {
        self.why.after_marks()
    }

    /// For the log: one that is given up never tells how much it has thought.
    fn so_far(&self, id: u64, log: &Log) -> serde_json::Value {
        json!({"id": id, "ms": self.t0.elapsed().as_millis() as u64, "thoughts": log.thoughts(&self.thoughts)})
    }
}

/// An answer that draws or writes, while it arrives.
struct Marking {
    flight: u64,
    why: Reason,
    /// The mark whose points or words are still on their way.
    open: Option<String>,
    /// The answer being written: its id and where it starts.
    reply: Option<(String, P)>,
    /// There is something new to see, worth a look whether it came out well.
    drew: bool,
    /// All of that was a reply, which the program has found a place for itself.
    only_replied: bool,
    /// Nothing but wiping so far.
    only_wiped: bool,
}

/// What a pen draws through these points of the desktop.
fn shape(pen: Pen, p: &[P], scale: f32) -> Option<Shape> {
    let (a, b) = (*p.first()?, *p.last()?);
    let around = || {
        let mut r = p.iter().fold([a.0, a.1, a.0, a.1], |r, p| [r[0].min(p.0), r[1].min(p.1), r[2].max(p.0), r[3].max(p.1)]);
        // a single point is still something to go around
        for k in 0..2 {
            let short = (16.0 * scale - (r[k + 2] - r[k])).max(0.0) / 2.0;
            (r[k], r[k + 2]) = (r[k] - short, r[k + 2] + short);
        }
        r
    };
    match pen {
        Pen::Circle => Some(Shape::Circle(around())),
        Pen::Box => Some(Shape::Box(around())),
        _ if p.len() < 2 || a == b && p.len() == 2 => None,
        Pen::Arrow => Some(Shape::Arrow(a, b)),
        Pen::Line => Some(Shape::Line(p.to_vec())),
    }
}

struct Confirm {
    what: String,
    step: usize,
    since: Instant,
    heard: usize,
    /// The answer it comes from.
    flight: u64,
    /// What that was decided on and which marks were on the picture; None if something had come up that it did not know about.
    asked: Option<(consent::Asked, Vec<String>)>,
    /// What it has written down for a yes. It arrives after the question.
    then: Vec<Action>,
}

struct Session {
    id: u64,
    audio_tx: mpsc::UnboundedSender<Vec<i16>>,
    _audio: Option<audio::Capture>,
    _screen: Option<capture::Capture>,
    up: bool,
}

pub struct Opts {
    pub source: Source,
    pub sim: Option<Arc<Sim>>,
    pub execute: bool,
    /// Play the wav while the session is still connecting, as a real microphone would.
    pub early_audio: bool,
    /// Leave after the wav ended and everything is quiet, or after this long.
    pub once: Option<Duration>,
    pub autostart: bool,
    /// The microphone already shown to the user at the start.
    pub mic: String,
    /// Test only: pretend the user clicks this long after the first word.
    pub touch: VecDeque<(Duration, Option<(i32, i32)>)>,
    /// Test only: pretend the user types these, each once the one before is done.
    pub say: VecDeque<String>,
}

pub struct Agent {
    pub cfg: Config,
    pub view: Arc<View>,
    /// The display shown in the newest picture.
    display: usize,
    /// The display the model asked for, until its picture arrives.
    switching: Option<usize>,
    pub log: Log,
    pub ledger: Ledger,
    pub vision: Arc<Vision>,
    pub store: Arc<FrameStore>,
    pages: Arc<Pages>,
    /// None: nobody wants to look back.
    film: Option<Arc<Film>>,
    pub generation: Arc<AtomicU64>,
    pub jobs: std::sync::mpsc::Sender<Job>,
    pub tx: mpsc::UnboundedSender<Ev>,
    pub opts: Opts,
    hearing: Hearing,
    /// Presses of the key to talk with whose words have not been passed on yet.
    talks: VecDeque<Talk>,
    /// Where the taskbar is on the display with this point.
    taskbar: fn((i32, i32)) -> Option<[i32; 4]>,
    /// The last recording that could not be written down.
    unwritten: Unwritten,
    /// What the user has typed so far.
    typing: String,
    /// A question that waits for the first picture.
    put_off: Option<Reason>,
    /// Pictures from before this moment are too old to go by.
    fresh: Option<Instant>,
    session: Option<Session>,
    task: Task,
    flights: BTreeMap<u64, Flight>,
    /// Where the conversation goes on from, if there is one.
    head: Option<Head>,
    /// Answers that were given up before their end; it may still come.
    tails: BTreeMap<u64, overtaken::Tail>,
    /// Answers that nobody waits for any more, but that are given to their end: why they were given up. For the log.
    gone: BTreeMap<u64, &'static str>,
    laps: Laps,
    snaps: Snaps,
    /// A press that was held back because its target had changed.
    held_back: Option<HeldBack>,
    /// What became of steps that were not even begun: the answer, the function call, the kind of step, the result.
    fates: Vec<(u64, String, String, String)>,
    /// A question that waits for the end of the answer it follows from.
    held: Option<(Instant, Reason)>,
    line_failures: u32,
    /// This model answers without a function even though it has been told how to answer.
    writes: bool,
    line_failed: Instant,
    /// So many of the next pictures are to be sharp: the model has asked for one, and whoever reads small print seldom needs it only once.
    sharp: u32,
    /// The part of the screen it wants to see enlarged, and the answer that asked for it.
    closer: Option<(u64, Vec<[i32; 4]>)>,
    /// So many parts of the screen have been shown enlarged: each has a number of its own, by which the model says that a place is on it.
    enlarged: i64,
    /// The place it wanted to watch.
    filmed: Option<Filmed>,
    /// What the user reads at the top of the screen.
    name: Option<String>,
    bar: Option<Bar>,
    /// What the ball was told last.
    face: ui::Face,
    /// The microphone is to be open all the time, but the user has switched it off and types: until it is wanted again there is a session without it.
    quiet: bool,
    /// Since when somebody listens.
    greeted: Instant,
    tip: Tip,
    /// It has been told to stay on the screen.
    stays: bool,
    /// When the last task that is gone by now was done; None if it ended in another way.
    was_done: Option<Instant>,
    /// The user has stopped everything; until they say something new nothing is begun.
    stopped: bool,
    /// Nobody listens until the user wants it again, see `Face::off`.
    off: bool,
    acting: Option<Acting>,
    pub ink: Ink,
    /// Set while the answer in `acting` draws.
    marking: Option<Marking>,
    placed: Vec<Placed>,
    tracker: Tracker,
    /// Since when something that a mark points at is gone, and when the model last got a picture.
    lost_since: Instant,
    looked: Instant,
    /// Since when an open task has stood still, see `stands_still`.
    stood: Option<Instant>,
    /// Look at the screen again once it is ready: since when that is wanted, and why.
    look: Option<(Instant, Reason)>,
    /// The screen before the user clicked.
    before_click: Option<Arc<Frame>>,
    /// Marks the user closed, and when.
    closed: Vec<(String, Instant)>,
    replies: u32,
    /// How many steps each answer had that did something.
    rows: Vec<usize>,
    /// When the user took over, and how much had been heard by then.
    paused: Option<(Instant, usize)>,
    /// When the user last pressed something themselves.
    touch: Instant,
    /// Whether they have a button of the mouse down.
    drags: fn() -> bool,
    next: Arc<Next>,
    confirm: Option<Confirm>,
    dirty: bool,
    deaf_until: Instant,
    last_voice: Instant,
    /// The microphone was opened with the button beside the line and not with the key: when there was last a voice, and whether there was one at all.
    by_hand: Option<(Instant, bool)>,
    /// It is the user's turn; and when that began they were not doing anything with their own hand in another program, nor since then.
    turn: bool,
    at_rest: bool,
    /// When they last did.
    own_hand: Option<Instant>,
    /// The user has been told that something is wrong.
    troubled: bool,
    /// So often it was asked again because nothing came, since the service last gave a sign or the user said something new.
    unheard: u32,
    reconnects: u32,
    /// The line of the speech model is gone: when to connect again.
    reopen: Option<Instant>,
    /// Looks at left-over texts still to come, and when something was last drawn or written.
    tidy: (usize, Instant),
    wav_ended: Option<Instant>,
    monitor: Monitor,
    mic: String,
    mic_lost: bool,
    /// Chunks and overruns since the last `mic_level` line in the log, and when that was.
    mic_stats: (u32, u32, f32, Instant),
    counter: u64,
    practice: bool,
    /// Tasks that are over or were put off.
    past: VecDeque<Past>,
    /// With an open microphone: somebody is speaking, or what they said is not here yet.
    coming: bool,
    /// With an open microphone: what is said is written down while it is being said, see `word_by_word`; it is certain that these are all
    /// the words; and when the sentence began that the last of them belong to.
    letters: bool,
    written: bool,
    sentence: Option<Instant>,
    talk: Talked,
    /// There was nothing to do with what was said last, while something is agreed on that lasts: they tell something, or want nothing done.
    keeps_still: bool,
    /// When the connections were last used, or made ready.
    warmed: Instant,
    /// What is kept about the user.
    kept: Kept,
}

pub struct Parts {
    pub cfg: Config,
    pub view: Arc<View>,
    pub log: Log,
    pub ledger: Ledger,
    pub vision: Arc<Vision>,
    pub store: Arc<FrameStore>,
    pub pages: Arc<Pages>,
    pub film: Option<Arc<Film>>,
    pub generation: Arc<AtomicU64>,
    pub next: Arc<Next>,
    pub tip: Tip,
    pub jobs: std::sync::mpsc::Sender<Job>,
    pub tx: mpsc::UnboundedSender<Ev>,
    pub ink: Ink,
    pub opts: Opts,
    pub hearing: Hearing,
    pub memory: Option<crate::memory::Memory>,
}

/// The instructions say how large a text of ours usually is, as a part of the screen. Where that is far off, because the display has another shape
/// or scaling, it is said in pixels.
fn usual_text(screen: (u32, u32), scale: f32, sent: (u32, u32)) -> String {
    // one line with the space around it, and one Chinese character
    let (line, letter) = (40.0 * scale / screen.1 as f32, crate::annotate::FONT * scale / screen.0 as f32);
    if (0.02..=0.05).contains(&line) && (0.004..=0.015).contains(&letter) {
        return String::new();
    }
    format!(" On this screen a line of text of yours in the normal size is {:.0} pixels high, and a Chinese character {:.0} wide.", line * sent.1 as f32, letter * sent.0 as f32)
}

impl Agent {
    pub fn new(p: Parts) -> Self {
        let now = Instant::now();
        let snaps = Snaps::start(&p.cfg.log);
        let Parts { cfg, view, log, ledger, vision, store, pages, film, generation, next, tip, jobs, tx, ink, opts, hearing, memory } = p;
        // tests must not depend on this computer, nor on what the user is doing meanwhile
        let taskbar: fn((i32, i32)) -> Option<[i32; 4]> = if opts.sim.is_some() || cfg!(test) { |_| None } else { displays::taskbar };
        let drags: fn() -> bool = if opts.sim.is_some() || cfg!(test) { || false } else { || crate::input::real_buttons_held(&[]) };
        let (practice, off) = (!opts.execute && opts.sim.is_none(), !opts.autostart);
        let news = tx.clone();
        let tracker = Tracker::start(store.clone(), ink.watch.clone(), move |n| news.send(Ev::Track(n)).is_ok());
        Self {
            practice,
            display: view.want(),
            view,
            switching: None,
            cfg,
            log,
            ledger,
            vision,
            store,
            pages,
            film,
            generation,
            jobs,
            tx,
            opts,
            session: None,
            task: Task::new(1, matches!(hearing, Hearing::Held(_))),
            hearing,
            talks: VecDeque::new(),
            taskbar,
            unwritten: None,
            typing: String::new(),
            put_off: None,
            fresh: None,
            flights: BTreeMap::new(),
            head: None,
            tails: BTreeMap::new(),
            gone: BTreeMap::new(),
            laps: Laps::default(),
            snaps,
            held_back: None,
            fates: vec![],
            held: None,
            line_failures: 0,
            writes: false,
            line_failed: Instant::now(),
            sharp: 0,
            closer: None,
            enlarged: 0,
            filmed: None,
            name: None,
            bar: None,
            face: Default::default(),
            quiet: false,
            greeted: now,
            tip,
            stays: false,
            was_done: None,
            stopped: false,
            off,
            acting: None,
            ink,
            marking: None,
            placed: Vec::new(),
            tracker,
            lost_since: now,
            looked: now,
            stood: None,
            look: None,
            before_click: None,
            closed: vec![],
            replies: 0,
            rows: vec![],
            paused: None,
            touch: now,
            drags,
            next,
            confirm: None,
            dirty: false,
            deaf_until: now,
            last_voice: now,
            by_hand: None,
            turn: false,
            at_rest: false,
            own_hand: None,
            troubled: false,
            unheard: 0,
            reconnects: 0,
            reopen: None,
            tidy: (0, now),
            wav_ended: None,
            monitor: Monitor::new(now),
            mic: "测试音频".into(),
            mic_lost: false,
            mic_stats: (0, 0, 0.0, now),
            counter: 1,
            past: VecDeque::new(),
            coming: false,
            letters: false,
            written: true,
            sentence: None,
            talk: Talked::new(),
            keeps_still: false,
            warmed: now,
            kept: Kept::new(memory),
        }
    }

    /// Something is wrong, and there is a button for it.
    fn trouble(&mut self, x: Trouble) {
        self.log.ev("trouble", json!({"what": format!("{x:?}")}));
        self.troubled = true;
        ui::front(ui::Front::Trouble(Some(x)));
    }

    fn no_trouble(&mut self) {
        if std::mem::take(&mut self.troubled) {
            ui::front(ui::Front::Trouble(None));
        }
    }

    /// Whose service hears the user.
    fn ears(&self) -> crate::config::Api {
        match self.hearing.ears() {
            Some(Ears::Writer(t)) => t.api(),
            _ => crate::config::Api::OpenAi,
        }
    }

    fn next_id(&mut self) -> u64 {
        self.counter += 1;
        self.counter
    }

    pub async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Ev>) {
        let t0 = Instant::now();
        let mut tick = tokio::time::interval(Duration::from_millis(40));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        if self.opts.autostart {
            self.open_session();
        }
        // what was left when the program was closed the last time
        self.write_up();
        let ctrl_c = tokio::signal::ctrl_c();
        tokio::pin!(ctrl_c);
        #[cfg(windows)]
        let mut closing = tokio::signal::windows::ctrl_close().ok();
        #[cfg(not(windows))]
        let mut closing: Option<()> = None;
        loop {
            tokio::select! {
                Some(ev) = rx.recv() => {
                    if matches!(ev, Ev::Leave) {
                        // what the user did last counts for whatever comes after this
                        self.show_bar();
                        break;
                    }
                    self.on(ev)
                }
                _ = tick.tick() => {
                    self.on_tick();
                    if let Some(max) = self.opts.once {
                        let idle = self.flights.is_empty() && self.acting.is_none() && self.look.is_none() && !self.listening() && self.put_off.is_none() && !self.kept.pending() && self.task.touched.elapsed() > Duration::from_secs(4);
                        let over = self.wav_ended.is_some_and(|t| t.elapsed() > Duration::from_secs(4)) && idle && self.confirm.is_none();
                        if over || t0.elapsed() > max || (self.session.is_none() && !self.kept.pending() && t0.elapsed() > Duration::from_secs(1)) {
                            break;
                        }
                    }
                }
                _ = &mut ctrl_c => break,
                _ = async {
                    #[cfg(windows)]
                    match &mut closing {
                        Some(c) => drop(c.recv().await),
                        None => std::future::pending().await,
                    }
                    #[cfg(not(windows))]
                    {
                        let _ = &mut closing;
                        std::future::pending::<()>().await;
                    }
                } => break,
            }
        }
        self.drop_work();
        self.kept.leaves();
        let task = std::mem::replace(&mut self.task, Task::new(0, false));
        if task.engaged {
            self.remember(task, false);
        }
        ui::live(String::new());
        // a session of GPT Live says at its end what it has cost
        if matches!(self.hearing, Hearing::Open(Ears::Live(_))) && self.session.take().is_some() {
            let _ = tokio::time::timeout(Duration::from_secs(6), async {
                while let Some(ev) = rx.recv().await {
                    if matches!(ev, Ev::Listen(_, ListenEv::Down { .. })) {
                        break;
                    }
                }
            })
            .await;
        }
        let (run, today, total) = self.ledger.spent();
        let (all, rows, most) = (self.rows.len(), self.rows.iter().filter(|n| **n > 1).count(), self.rows.iter().max().copied().unwrap_or(0));
        self.log.ev("exit", json!({"usd": run, "acting_answers": all, "with_several_steps": rows, "most_steps": most}));
        say!("费用：本次 ${run:.4}，今日 ${today:.3}，累计 ${total:.3}");
        if self.vision.auth.plan().is_some() {
            say!("模型请求使用 ChatGPT 订阅（不按 API 扣费；API 等价估算 ${:.4}，非实际扣费）。5 小时/每周剩余限额与重置时间请查看：{}", self.ledger.worth(), crate::chatgpt::USAGE);
        }
    }

    fn on(&mut self, ev: Ev) {
        match ev {
            Ev::Listen(id, e) => {
                if self.session.as_ref().is_some_and(|s| s.id == id) {
                    self.on_listen(e)
                }
            }
            Ev::Model(id, size, e) => self.on_model(id, size, e),
            Ev::Executed(o) => self.on_executed(o),
            Ev::Guard(g) => self.on_guard(g),
            Ev::ScreenWaited(task) => {
                if task == self.task.id && self.flights.is_empty() && self.acting.is_none() {
                    self.screen_ready();
                }
            }
            Ev::Audio(e) => self.on_audio(e),
            Ev::Track(n) => self.on_track(n),
            Ev::Written(id, words, left) => self.on_written(id, words, left),
            Ev::SoFar(id, s) => self.on_so_far(id, s),
            Ev::Speaks(id, more) => self.on_speaks(id, more),
            Ev::Typed(t) => self.on_typed(t),
            Ev::Leave => {}
        }
        self.show_bar();
    }

    /// What stands at the top of the screen while something is going on: what the model calls it, and the button that stops it. It is there
    /// from the moment the user has said what they want until it is done, and as long as it is our turn something in it moves.
    fn bar(&self) -> Option<Bar> {
        if !self.session.as_ref().is_some_and(|s| s.up) {
            return None;
        }
        let t = &self.task;
        let at_work = self.at_work();
        // as long as the name is there, everything that is said goes to the model
        let named = self.name.is_some() && self.open();
        // the first answer may take a while, and until then nothing else shows that the user was heard
        // but where people talk to each other, it would come and go with every sentence of theirs
        let asked = self.whole() || !self.among_others() && !self.flights.is_empty();
        // it goes on after the end, if that is certain
        let again = self.stands_by() && t.for_us && !self.among_others() && self.flights.values().any(|f| !f.looks() && f.known.heard > t.over.0);
        let working = (self.begun() || asked) && t.engaged && (t.finished.is_none() || again) && (at_work || named) && self.confirm.is_none();
        let text = match &self.name {
            _ if self.recording() => return Some(self.at_the_top("聆听中", working, false)),
            _ if self.listening() && !self.key_is_down() => return Some(self.at_the_top("正在转写", working, true)),
            _ if !working && !self.whole() && self.greeted.elapsed() < GREETING => return Some(self.at_the_top("聆听中", false, false)),
            _ if !working => return None,
            Some(n) => n,
            None if t.step => "等待用户操作",
            None => "执行中",
        };
        Some(self.at_the_top(text, true, at_work && !t.step && self.paused.is_none()))
    }

    /// It is our turn, or the user is to do a step that belongs to it.
    fn at_work(&self) -> bool {
        let t = &self.task;
        (!t.resting || t.waiting.is_some() || t.step) && (self.paused.is_none() || self.goes_on_after().is_some())
    }

    /// The model has taken the task up.
    fn begun(&self) -> bool {
        self.acting.is_some() || self.name.is_some() || self.task.steps.iter().any(|s| s.flight > 0)
    }

    /// Whether a task is going on decides what becomes of the words, if the user wants it so. Whoever holds a key while speaking means us anyway.
    fn by_task(&self) -> bool {
        self.cfg.live.open_task && !self.whole()
    }

    /// A task is going on: the model has taken it up and has not said that it is over. Whatever is said now goes to the model, which knows
    /// what was agreed on, and not only what sounds like a request. It is not for ever, for a model may forget to say that it is through.
    fn open(&self) -> bool {
        self.by_task() && self.task.engaged && (self.task.finished.is_none() || self.stands_by()) && self.begun() && !self.talked_enough()
    }

    /// It is over, but the user may just be looking at what came of it, and go on from there.
    fn stands_by(&self) -> bool {
        self.by_task() && self.task.finished.is_some() && self.task.vain.0 < IN_VAIN
    }

    /// New words after the end have led to nothing.
    fn in_vain(&mut self, read: usize) {
        self.task.vain = (self.task.vain.0 + 1, read);
        self.log.ev("in_vain", json!({"times": self.task.vain.0}));
    }

    /// It is over, and there is nothing new that the model could be asked about.
    fn settled(&self) -> bool {
        self.task.finished.is_some() && !(self.task.more && self.stands_by())
    }

    /// The task was over already when this was asked.
    fn after_the_end(&self, id: u64) -> bool {
        self.task.finished.is_some_and(|t| self.flights.get(&id).is_some_and(|f| f.known.asked > t))
    }

    /// The model does something again in a task that was over, so it goes on, under the name it had.
    fn goes_on(&mut self) {
        if self.task.finished.take().is_some() {
            self.log.ev("goes_on", json!({"name": self.task.was.is_some()}));
            (self.task.more, self.task.vain) = (false, (0, 0));
            self.name = self.name.take().or(self.task.was.take());
        }
    }

    /// The model gives what is wanted now a name. If that is not the one it had, the task that stood by is over for good, and this is another.
    fn goes_on_as(&mut self, name: &str) {
        if self.task.called.as_deref() != Some(name) {
            self.log.ev("another_task", json!({}));
            self.put_on_record(&self.task, self.task.over, FINISHED);
            (self.task.recorded, self.task.begun, self.task.answers) = (self.task.over, Some((Instant::now(), self.ledger.model())), 0);
        }
        self.goes_on();
    }

    /// People have talked for so long without the model doing anything about it that they cannot mean us.
    fn talked_enough(&self) -> bool {
        let most = self.cfg.live.task_talk_s;
        self.task.talked >= if most == 0 || self.task.lasting { SHUT } else { Duration::from_secs(most) }
    }

    /// The model does something about these words, so they were meant for us, whatever was thought of them.
    fn taken_up(&mut self, heard: usize) {
        if self.by_task() {
            self.task.meant = self.task.meant.max(heard.min(self.task.heard.len()));
            self.task.talked = Duration::ZERO;
        }
    }

    fn at_the_top(&self, text: &str, stop: bool, moves: bool) -> Bar {
        let d = self.view.displays().get(self.display).copied();
        Bar { text: text.into(), stop, moves, screen: d.map_or([0, 0, 1920, 1080], |d| [d.x, d.y, d.w as i32, d.h as i32]), scale: d.map_or(1.0, |d| d.scale as f32 / 100.0) }
    }

    /// What the user wanted is not done yet, whether it is our turn or theirs.
    fn under_way(&self) -> bool {
        self.task.engaged && self.task.finished.is_none() && self.task.talked != SHUT && self.begun()
    }

    /// So long a task stands by once it is done, counted from the last word, the last touch of the user and the end itself. Whoever has had a page
    /// opened reads it first and then goes on, so what is said goes to the model as if it were not over yet.
    fn standby(&self) -> Duration {
        Duration::from_secs(self.cfg.session.stand_by_s)
    }

    /// Our pointer waits where it did something last as long as there is something to do, or to say yes to. Then it goes home, however long the
    /// task itself stands by: a pointer that stays out looks as if there were more to come. Only work brings it out.
    fn pointer_stays(&self) -> bool {
        let wait = Duration::from_secs_f64(self.cfg.mouse.rest_s);
        let lately = [self.task.finished, self.was_done].iter().flatten().any(|t| t.elapsed() < wait);
        self.under_way() && (self.at_work() || self.confirm.is_some()) || self.stays && lately
    }

    /// The same and more for the ball of the interface.
    fn face(&self) -> ui::Face {
        // where the user has switched the microphone off nobody listens
        let s = self.session.as_ref().filter(|_| !self.quiet);
        let (up, live) = (s.is_some_and(|s| s.up), !matches!(self.hearing, Hearing::Held(_)));
        ui::Face {
            bar: self.bar(),
            open: s.is_some(),
            up,
            off: self.off,
            live,
            hears: self.recording() || self.coming,
            mic: if live { up } else { self.recording() },
            typed_only: matches!(self.hearing, Hearing::Held(None)),
            question: self.confirm.as_ref().map(|c| ui::Question { what: c.what.clone(), until: c.since + ui::TO_CONFIRM }),
            lost: self.reopen.is_some(),
            yours: self.turn && self.at_rest,
        }
    }

    /// It is done, or the model has said what it had to say. Nothing goes on, nothing is waited for, and there is no step the user is to do.
    fn users_turn(&self) -> bool {
        let t = &self.task;
        (self.settled() || t.finished.is_none() && t.resting) && !t.step && t.waiting.is_none() && t.again.is_none() && !self.troubled
            && self.paused.is_none() && self.confirm.is_none() && self.acting.is_none() && self.talks.is_empty() && self.flights.values().all(|f| f.looks())
    }

    fn show_bar(&mut self) {
        let turn = self.users_turn();
        if turn != std::mem::replace(&mut self.turn, turn) {
            self.at_rest = self.own_hand.is_none_or(|t| t.elapsed() > OWN_HAND);
        }
        if ui::has_front() {
            let face = self.face();
            if face != self.face {
                self.face = face.clone();
                ui::front(ui::Front::Face(face));
            }
        }
        let bar = self.bar();
        let stays = self.pointer_stays();
        if stays != std::mem::replace(&mut self.stays, stays) {
            if stays { self.tip.stay() } else { self.tip.leave() }
        }
        if bar == self.bar {
            return;
        }
        self.log.ev("bar", json!({"what": match &bar { None => "off", Some(b) if !b.stop => "listening", _ if self.name.is_some() => "name", _ => "working" }, "moves": bar.as_ref().is_some_and(|b| b.moves)}));
        if self.cfg.screen.stop_button {
            self.tip.bar(bar.clone());
        }
        self.bar = bar;
    }

    // ---- session ----

    fn open_session(&mut self) {
        self.off = false;
        if self.ledger.exhausted() {
            say!("已达到费用上限（[budget]）");
            self.trouble(Trouble::Budget);
            return;
        }
        if let Some(p) = self.vision.auth.plan() {
            p.go();
        }
        let id = self.next_id();
        let (audio_tx, audio_rx) = mpsc::unbounded_channel();
        let mut s = Session { id, audio_tx, _audio: None, _screen: None, up: false };
        if !self.whole() && (matches!(self.opts.source, Source::Mic(_)) || self.opts.early_audio) && !self.open_audio(&mut s) {
            return;
        }
        if self.opts.sim.is_none() {
            s._screen = Some(capture::start(self.store.clone(), self.cfg.screen.fps, self.view.clone()));
        }
        if self.open_mic() {
            self.open_ears(id, audio_rx);
        } else {
            self.open_whole(&mut s);
        }
        let vision = self.vision.clone();
        if let Some(l) = self.line() {
            l.open();
        }
        tokio::spawn(async move { vision.warm().await });
        self.session = Some(s);
        self.last_voice = Instant::now();
        self.log.ev("session_open", json!({}));
        if self.whole() {
            self.play();
        }
    }

    fn open_audio(&mut self, s: &mut Session) -> bool {
        let tx = self.tx.clone();
        match audio::start(&self.opts.source, s.audio_tx.clone(), move |e| drop(tx.send(Ev::Audio(e)))) {
            Ok(a) => {
                s._audio = Some(a);
                true
            }
            Err(e) => {
                say!("无法打开麦克风：{e:#}");
                self.trouble(Trouble::NoMic);
                false
            }
        }
    }

    fn on_audio(&mut self, e: AudioEv) {
        if matches!(e, AudioEv::Opened(_) | AudioEv::Level(_)) {
            self.mic_is_open();
        }
        match e {
            AudioEv::Opened(m) => {
                self.log.ev("mic_open", json!({"name": m.name, "default": m.default, "rate": m.rate, "channels": m.channels, "format": m.format}));
                // the one announced at the start needs no second line
                let (back, m2) = (std::mem::take(&mut self.mic_lost), m.to_string());
                if back || m2 != self.opts.mic {
                    say!("麦克风{}：{m2}", if back { "已恢复" } else { "" });
                    self.opts.mic = m2;
                }
                if back {
                    self.no_trouble();
                }
                self.mic = m.name;
            }
            AudioEv::Level(l) => {
                self.monitor.level(l);
                let s = &mut self.mic_stats;
                (s.0, s.2) = (s.0 + 1, s.2.max(l));
            }
            AudioEv::Glitch => self.mic_stats.1 += 1,
            AudioEv::Lost(why) => {
                self.log.ev("mic_lost", json!({"why": why}));
                if !std::mem::replace(&mut self.mic_lost, true) {
                    say!("麦克风中断：{why}，正在重新打开");
                    self.trouble(Trouble::NoMic);
                }
            }
            AudioEv::Ended => {
                self.wav_ended = Some(Instant::now());
                self.log.ev("wav_end", json!({}));
                if self.opts.autostart {
                    self.on_talk(false);
                }
            }
        }
    }

    /// The live line, finished captions, and a word when speech gets lost on the way.
    fn show(&mut self, now: Instant) {
        let up = self.session.as_ref().is_some_and(|s| s.up);
        let state = match &self.session {
            Some(_) if self.whole() => self.listening_line(),
            Some(s) if s.up => self.monitor.live_line(self.paused.is_some()),
            Some(_) => "○ 连接中".into(),
            None if self.reopen.is_some() => "○ 语音连接已断开，等待重连".into(),
            None if self.whole() => self.listening_line(),
            None => format!("○ 未开始，{} 开始", keys::pretty(&self.cfg.hotkeys.toggle)),
        };
        let (run, today, _) = self.ledger.spent();
        // a cheap model moves nothing in the first two places
        let digits = if run < 0.1 { 4 } else { 2 };
        ui::live(format!("{}  ${run:.digits$} / 今日 ${today:.2}  {state}", self.cfg.provider.label()));
        if let Some(c) = self.monitor.caption(now) {
            say!("{c}");
        }
        // whoever only listens while a key is held knows without hints whether there was anything to hear
        if !up || self.whole() {
            return;
        }
        if self.mic_stats.3.elapsed() > Duration::from_secs(5) {
            let (chunks, glitches, loudest, _) = std::mem::replace(&mut self.mic_stats, (0, 0, 0.0, now));
            self.log.ev("mic_level", json!({"chunks": chunks, "overruns": glitches, "loudest_db": db(loudest)}));
        }
        let max = db(self.monitor.loudest);
        let Some(h) = self.monitor.hint(now) else { return };
        // a wav file ends in silence, which is no muted microphone
        if h == Hint::Muted && self.wav_ended.is_some() {
            return;
        }
        self.log.ev("mic_hint", json!({"hint": format!("{h:?}"), "loudest_db": max}));
        let which = concat!("用 ", env!("CARGO_PKG_NAME"), " mic 检查各麦克风的音量");
        if matches!(h, Hint::Muted | Hint::Silent) {
            self.trouble(Trouble::Silent);
        }
        match h {
            Hint::Silent => say!("麦克风“{}”完全静音，{which}", self.mic),
            Hint::Quiet => say!("未检测到语音，最大音量 {max} dB，{which}"),
            Hint::Muted => say!("麦克风“{}”已静音", self.mic),
        }
    }

    fn close_session(&mut self, why: &str) {
        self.quiet = false;
        if self.session.take().is_some() {
            self.talks.clear();
            self.stop_task(why);
            // whoever switches us off wants the screen back; otherwise there may be something left to read
            self.ink.post(Cmd::Fade { after: Duration::from_secs(if why == HOTKEY { 1 } else { 30 }) });
            self.log.ev("session_closed", json!({"why": why}));
            say!("○ 会话已关闭（{why}）");
        }
    }

    fn on_listen(&mut self, e: ListenEv) {
        match e {
            ListenEv::Up { ms } => {
                self.log.ev("ears_up", json!({"ms": ms}));
                let back = std::mem::take(&mut self.reconnects) > 0;
                self.no_trouble();
                self.monitor = Monitor::new(Instant::now());
                say!("● 已开始，{}", self.how_to_talk());
                if let Some(mut s) = self.session.take() {
                    s.up = true;
                    self.greeted = Instant::now();
                    if s._audio.is_none() {
                        self.open_audio(&mut s);
                    }
                    self.session = Some(s);
                }
                if back {
                    self.after_the_break();
                }
            }
            ListenEv::Words { text, began, ended, more } => self.on_words(&text, began, ended, more),
            ListenEv::Coming(more) => self.on_coming(more),
            ListenEv::Letters(on) => self.letters = on,
            ListenEv::Pause(ended) => self.on_pause(ended),
            ListenEv::Closed => self.written = true,
            ListenEv::Warn(e) => {
                say!("！{e}");
                if let Some(x) = Trouble::of(&e, self.ears()) {
                    self.trouble(x);
                }
            }
            ListenEv::Down { error } => {
                self.session = None;
                self.log.ev("ears_down", json!({"error": error}));
                if let Some(e) = error {
                    say!("语音连接断开：{e}");
                    self.reconnects += 1;
                    let known = Trouble::of(&e, self.ears());
                    if matches!(self.opts.source, Source::Wav(_)) || self.reconnects > RETRIES || known.is_some_and(Trouble::lasts) {
                        self.stop_task("语音连接断开");
                        self.reconnects = 0;
                        if let Some(x) = known {
                            self.trouble(x);
                        }
                    } else if self.reconnects <= 3 {
                        self.open_session();
                    } else {
                        // the task is kept: a network that is gone for a while is no reason to give it up
                        self.reopen = Some(Instant::now() + later(self.reconnects - 3));
                    }
                }
            }
        }
    }

    /// The line is there again. While it was gone nothing could be asked.
    fn after_the_break(&mut self) {
        let going = self.task.engaged && self.task.finished.is_none() && !self.task.resting;
        if going && self.acting.is_none() && self.flights.is_empty() && self.look.is_none() {
            self.ask(Reason::NextStep);
        }
    }

    // ---- listening ----

    /// Words of somebody who may still be speaking, and may not mean us.
    fn take_down(&mut self, text: &str, began: Instant, ended: Instant, end_ms: u64) {
        let (now, by_task) = (Instant::now(), self.by_task());
        let t = &mut self.task;
        if began.saturating_duration_since(t.last_heard) > open_mic::LINE_GAP {
            t.utterance.clear();
        }
        t.talked = t.talked.saturating_add((ended - began).max(ended.saturating_duration_since(t.last_heard).min(PIECE)));
        t.utterance += text;
        t.heard += text;
        t.phrase_checked = false;
        if !t.nothing_new(text) {
            t.unseen.get_or_insert(now);
            self.laps.words(began, ended);
        }
        (t.last_heard, t.touched) = (ended, now);
        // what is done is not taken up again for the tail of its sentence
        if t.finished.is_none() || !t.nothing_new(text) {
            t.silence_looks = 0;
            // a task that is over is not going on again because somebody in the room says something
            if by_task {
                t.more |= t.finished.is_some();
            } else {
                t.finished = None;
            }
        }
        self.log.ev("heard", json!({"text": self.log.private(text), "end_ms": end_ms}));
    }

    /// Of who has spoken nothing is known but the words, so they count as said to us. Whether there is anything to do is for the model at work to
    /// say. `whole`: that was most likely all of it.
    fn said_to_us(&mut self, whole: bool) {
        self.log.ev("decision", json!({"whole": whole}));
        self.task.for_us = true;
        self.spoken_to();
        self.stopped = false;
        self.take_up_again();
        if !self.go_on() || self.settled() {
            return; // nothing new was said since then
        }
        let len = self.task.heard.len();
        if !whole || self.flights.values().any(|f| !f.used && f.known.heard == len) {
            return; // not certain yet, or these words are already being looked at
        }
        self.task.engaged = true;
        if let Some(c) = &self.confirm {
            // still answering the question, or already asking for something else? a few characters belong to the answer
            let said = self.task.since(c.heard);
            if said.chars().count() < 6 || [said, &self.task.utterance].iter().any(|s| phrases::is_confirm(s)) {
                return;
            }
            self.answer(false, SOMETHING_ELSE);
        }
        self.ask(Reason::Speech);
    }

    /// More was said after the task was over, and it is for us. As long as it stands by, the model says whether it goes on.
    fn take_up_again(&mut self) {
        if !self.stands_by() && std::mem::take(&mut self.task.more) {
            self.task.finished = None;
        }
    }

    /// After the user has taken over, only new words go on with the task.
    fn go_on(&mut self) -> bool {
        let Some((since, at)) = self.paused else { return true };
        // the tail of a sentence spoken while grabbing the mouse does not count as "go on"
        if self.task.heard.len() == at || self.task.last_heard < since + Duration::from_millis(800) {
            return false;
        }
        self.paused = None;
        self.log.ev("resume", json!({}));
        say!("▶ 继续");
        // an answer to a picture from before may do what the user has done by now; one that only draws is in nobody's way
        let draws = self.marking.is_some();
        self.drop_flights(|f| !draws && !f.looks() && f.known.asked < since);
        true
    }

    /// How long the user has to keep still before it goes on by itself; None: it waits for their words. Whoever takes over again and again
    /// has something of their own to do, so it takes longer every time.
    fn goes_on_after(&self) -> Option<Duration> {
        let s = self.cfg.session.go_on_s;
        (s > 0.0).then(|| Duration::from_secs_f64(s) * (1 << self.task.taken.saturating_sub(1).min(3)))
    }

    /// The user has let go of mouse and keyboard, and has not said that it is over. The model sees what they did, and says how to go on.
    /// Moving the mouse is nothing: whoever reads along does that all the time.
    fn hands_off(&mut self, quiet: Duration) {
        if self.paused.is_some() && (self.drags)() {
            self.touch = Instant::now();
        }
        let still = self.paused.is_some() && self.goes_on_after().is_some_and(|d| self.touch.elapsed() >= d);
        // whoever is speaking may be saying that it is over
        let speaks = crate::type_box::is_open() || self.listening() || quiet < self.cfg.live.pause();
        if !still || speaks || self.acting.is_some() || self.confirm.is_some() || self.session.as_ref().is_none_or(|s| !s.up) {
            return;
        }
        self.paused = None;
        self.log.ev("resume", json!({"by": "itself", "taken": self.task.taken}));
        say!("▶ 继续");
        // an answer to a picture from before may do what the user has done by now
        self.drop_flights(|_| true);
        self.ask(Reason::HandsOff);
    }

    /// Words that were not meant for us go. Every place in the text that somebody keeps has to go back with them.
    fn forget_talk(&mut self) {
        self.task.forget_talk();
        self.laps.forget();
        let (id, len) = (self.task.id, self.task.heard.len());
        if let Some(p) = &mut self.paused {
            p.1 = p.1.min(len);
        }
        if let Some(c) = &mut self.confirm {
            c.heard = c.heard.min(len);
        }
        for k in self.flights.values_mut().map(|f| &mut f.known).chain(self.tails.values_mut().map(|t| &mut t.known)).chain(self.head.as_mut().map(|h| &mut h.known)) {
            if k.task == id {
                k.heard = k.heard.min(len);
            }
        }
    }

    // ---- asking the model ----

    /// The line for one long conversation, if there is to be one.
    fn line(&self) -> Option<&crate::conversation::Line> {
        let usable = self.line_failures < LINE_FAILURES || self.line_failed.elapsed() > LINE_PAUSE;
        self.vision.line.as_ref().filter(|_| self.cfg.model.session && usable)
    }

    /// So long nothing more has to be heard before somebody looks whether that was all.
    fn pause_after_words(&self) -> Duration {
        self.cfg.live.pause() + SECOND_LOOK * self.task.silence_looks as u32
    }

    fn ask(&mut self, why: Reason) {
        // new words do not wait for the end of a long row of steps
        let between = self.may_ask_between(why);
        let why = if between { Reason::Between } else { why };
        let looks = why.after_marks();
        // while the user has the mouse, the model may still draw along with what they say
        let along = self.along(why);
        if self.session.is_none() || self.paused.is_some() && !looks && !along || self.confirm.is_some() {
            self.put_off = None;
            return;
        }
        if self.task.heard.trim().is_empty() && (why != Reason::Tidy || self.past.is_empty()) {
            return;
        }
        // to go on from an answer it has to be there completely
        if why.follows() && self.held.is_none() && self.flights.values().any(|f| f.won && f.abort.is_none()) {
            self.held = Some((Instant::now(), why));
            return;
        }
        self.held = None;
        self.let_hang(self.first_patience());
        let most = self.cfg.model.max_parallel;
        // whoever has the steps being done has been answered
        if self.acting.is_some() && !between || self.flights.values().filter(|f| !f.hedged && !(between && f.used)).count() >= most && !self.give_way(why) {
            self.dirty = true;
            return;
        }
        let Some(frame) = self.picture() else {
            return if self.whole() || self.open_mic() { self.put_off(why) } else { say!("尚无画面") };
        };
        self.put_off = None;
        self.look_up_what_is_kept();
        let mut conn = self.line().and_then(|l| {
            l.open();
            l.number()
        });
        if self.head.as_ref().is_some_and(|h| Some(h.at.conn) != conn || h.tokens > self.room(h) + h.known.back.len() as u64 * BACK_TOKENS) {
            self.begin_anew("too long, or the connection is a new one");
        }
        // a question that does not wait for the one before it goes a way of its own and tells everything; the conversation goes on after it
        conn.take_if(|_| self.lane_taken());
        let several = self.view.displays().len() > 1;
        if self.vision.case.screens != several {
            Arc::make_mut(&mut self.vision).case.screens = several;
        }
        // what the conversation has seen already is not sent once more
        let mut seen = self.head.as_ref().filter(|_| conn.is_some()).map_or(vec![], |h| h.known.back.clone());
        let mut back = if looks { vec![] } else { self.task.back.clone() };
        back.retain(|b| !seen.contains(&b.0));
        seen.extend(back.iter().map(|b| b.0));
        // without a memory of earlier pictures each of them has to be a good one
        // and the answer whose steps are being done has had the good one it wanted
        let small = self.vision.case.small && conn.is_some() && (between || self.sharp == 0);
        let size = self.vision.size(&frame, small);
        let scale = self.view.scale(frame.display) as f64;
        let views = if looks { vec![] } else { self.views(&frame, size) };
        let t = Instant::now();
        let film = if looks { None } else { self.looked_back(&frame, size) };
        let took = t.elapsed().as_millis() as u64;
        let images = 1 + back.len() + views.len() + film.as_ref().map_or(0, |f| f.images());
        let Some(hold) = self.ledger.hold(&self.cfg.provider.model, &self.cfg.provider.tier, images) else {
            self.close_session("达到费用上限");
            return self.trouble(Trouble::Budget);
        };
        if let Some(f) = &film {
            self.film_shown(f);
        }
        let head = self.head.take_if(|_| conn.is_none());
        self.dirty = false;
        if !looks {
            self.laps.asked();
        }
        (self.look, self.before_click, self.task.again) = (None, None, None);
        self.looked = Instant::now();
        let spent = self.ledger.model();
        self.task.begun.get_or_insert((self.looked, spent));
        // a look at the marks does not take the task up again
        let rested = self.task.resting;
        self.task.resting &= looks;
        if !looks {
            self.task.more = false;
            self.task.unseen = None;
            (self.task.waiting, self.task.step) = (None, false);
            self.task.back_for = self.task.back_for.saturating_sub(1);
            if self.task.back_for == 0 {
                self.task.back.clear();
            }
        }
        if why == Reason::Speech {
            self.task.wait_anew();
        }
        let starting = self.starting();
        let id = self.next_id();
        let front = self.foreground();
        let basis = Basis { frame: frame.clone(), foreground: front, marks: self.ink.watch.rev(), insist: false, under: front };
        // said with a question that is asked anyway, and again only if nothing came of that one
        let full = self.head.as_ref().map_or(0, |h| (self.room(h) as f64 * CLEARING_SHARE) as u64);
        let told = self.head.as_ref().is_some_and(|h| h.known.clearing);
        let clearing = !told && !looks && self.head.as_ref().is_some_and(|h| h.tokens > full);
        let awaits = why == Reason::NextStep && (starting || self.task.steps.last().is_some_and(|s| matches!(s.acts[..], [Action::Wait { on: WaitFor::Screen }] | [Action::Wait { on: WaitFor::Again(_) }, ..])));
        // what comes of the step being done is still news to it
        let under_way = self.acting.as_ref().and_then(|a| a.running).and_then(|id| self.task.steps.iter().position(|s| s.id == id));
        let since = self.head.as_ref().filter(|h| h.known.task == self.task.id).map_or(0, |h| h.known.heard);
        let known = Known { task: self.task.id, heard: self.task.heard.len(), steps: under_way.unwrap_or(self.task.steps.len()), frame: frame.clone(), sharp: !small || self.cfg.provider.small_height == FULL, page: self.pages.newest(), back: seen, open: self.task.open, whole: self.task.whole, awaits, rested, clearing: told || clearing, base: self.head.as_ref().map(|h| h.base), preferences: self.preferences(), asked: self.looked };
        self.log.ev("ask", json!({"id": id, "why": why.name(), "heard": self.task.heard.chars().count(), "new": self.task.since(since).chars().count(), "after_last_word": self.task.last_heard.elapsed().as_millis() as u64, "images": images, "height": size.1, "stays_large": !small && (1..=self.cfg.model.stay_large).contains(&self.sharp), "parts": views.iter().map(|v| v.area).collect::<Vec<_>>(), "film": film.as_ref().map(|f| json!({"looks": f.looks(), "form": format!("{:?}", f.form), "ms": took})), "screen": frame.display + 1,
            "line": conn, "from": self.head.as_ref().map(|h| h.flight), "tokens": self.head.as_ref().map(|h| h.tokens)}));
        let layout = displays::layout(&self.view.displays(), frame.display, self.keys_elsewhere());
        self.task.steps.iter_mut().chain(self.past.iter_mut().flat_map(|p| p.task.steps.iter_mut())).for_each(|s| s.put_on(&frame, size));
        let mut text = match &self.head {
            Some(h) => {
                let moved = h.known.frame.display != frame.display && !layout.is_empty();
                self.preferences_news(&h.known.preferences) + &self.news(h) + &if moved { format!("\n{layout}") } else { String::new() } + &self.pages.list(&frame, h.known.page)
            }
            None => self.preferences_text() + &self.task.prompt(&layout, &self.ink.watch.seen()) + &self.earlier() + &self.records_text() + &self.pages.list(&frame, 0),
        };
        text += &self.marks_text(&frame, size);
        let cross = self.doubtful(&frame).filter(|_| !looks);
        if cross.is_some() {
            text += &format!("\n{}", self.vision.prompts.note("crossed", &[]));
        }
        text += &self.notes(why, clearing);
        if between {
            text += &self.row_text(&frame, size);
        }
        text += &self.state(&frame, size);
        let link = conn.map(|conn| Link {
            conn,
            from: self.head.as_ref().map(|h| h.at.clone()),
            results: self.head.as_ref().map_or(vec![], |h| self.results(h)),
        });
        if conn.is_none() && !looks {
            // nothing goes on from an answer, so nothing else would ever end it
            self.filmed = None;
        }
        let ask = Ask { frame, cross, back, text, views, film, size, scale, link };
        self.launch(id, why, ask, hold, basis, known);
        if between {
            self.asked_between(id);
        }
        self.head = self.head.take().or(head);
    }

    /// The program that was opened last has no window yet, as far as anybody can tell.
    fn starting(&mut self) -> bool {
        let front = self.foreground();
        let Some(st) = self.task.steps.iter_mut().rfind(|s| !s.mark && !s.aside() && !s.waits()) else { return false };
        let Some((behind, since)) = st.behind else { return false };
        if front != behind {
            st.behind = None;
            if st.came == Came::Done {
                st.result = WINDOW_CAME.into();
            }
        }
        front == behind && since.elapsed() < STARTING
    }

    /// A question of which nothing is heard for this long is asked once more; if that brings nothing either, the next time comes twice as late.
    fn patience(&self) -> Duration {
        let first = self.first_patience();
        (first * (1 << self.unheard.min(5))).min(RETRY_MOST.max(first))
    }

    /// The first is not given up for the second, so that one can only win. Replayed with the times of a day of trouble at DeepSeek, giving up after
    /// 2.5 s made everything twice as slow.
    fn first_patience(&self) -> Duration {
        self.vision.silence(Duration::from_millis(self.cfg.model.hedge_ms))
    }

    /// These words are for us. How long the service has been silent about earlier ones does not count for new ones.
    fn spoken_to(&mut self) {
        let new = self.task.heard.len() > self.task.meant;
        self.task.spoken_to();
        if new {
            self.from_the_start();
        }
    }

    /// Ask as if nothing had gone wrong.
    fn from_the_start(&mut self) {
        (self.unheard, self.task.trouble, self.task.again, self.task.nudged) = (0, 0, None, 0);
    }

    /// What hangs may still answer, but it takes nobody's place any more. True if there was something.
    fn let_hang(&mut self, after: Duration) -> bool {
        // one that can be heard thinking is not late
        let (ponders, heard) = (self.vision.ponders(), self.vision.lenient());
        self.flights.values_mut().filter(|f| !ponders && !f.looks() && !f.got && !f.hedged && if heard { f.heard_of } else { f.t0 }.elapsed() > after).map(|f| f.hedged = true).count() > 0
    }

    /// New words in a task that is going on, whoever they are meant for.
    fn along(&self, why: Reason) -> bool {
        why.listens() && self.task.unseen.is_some() && self.open()
    }

    /// So long may the conversation become. What it began with is there again however often it is begun anew, and in a long task that alone is more
    /// than the limit: after some 550 steps every question began one, at eight times the price, and forgot that it had just looked closely.
    fn room(&self, h: &Head) -> u64 {
        let keep = self.cfg.provider.keep_tokens;
        keep.max(h.base + (keep as f64 * ROOM_SHARE) as u64)
    }

    /// The conversation goes on from this answer.
    fn adopt(&mut self, flight: u64, known: Known, at: Option<From>, calls: Vec<(String, String)>, tokens: u64) {
        let Some(at) = at.filter(|_| self.head.as_ref().is_none_or(|h| h.flight < flight)) else { return };
        // those that were looked up with this very answer are still to be shown
        self.task.back.retain(|b| !known.back.contains(&b.0));
        if self.task.back.is_empty() {
            self.task.back_for = 0;
        }
        if known.sharp {
            self.sharp = self.sharp.saturating_sub(1);
        }
        self.closer.take_if(|c| c.0 < flight);
        self.filmed.take_if(|f| f.flight < flight);
        self.fates.retain(|f| f.0 >= flight);
        self.head = Some(Head { flight, at, calls, tokens, base: known.base.unwrap_or(tokens), known, void: false });
    }

    /// The next question tells in words what has been, without the old pictures.
    fn begin_anew(&mut self, why: &str) {
        if let Some(h) = self.head.take() {
            self.log.ev("anew", json!({"why": why, "tokens": h.tokens}));
        }
    }

    /// Give up these questions. The answers that something came of may still have their end to come.
    fn drop_flights(&mut self, which: impl Fn(&Flight) -> bool) {
        self.drop_for("", which);
    }

    /// `why`: for the log.
    fn drop_for(&mut self, why: &'static str, which: impl Fn(&Flight) -> bool) {
        for (id, f) in std::mem::take(&mut self.flights) {
            if !which(&f) {
                self.flights.insert(id, f);
                continue;
            }
            if !f.used {
                let mut v = f.so_far(id, &self.log);
                (v["for"], v["asked"]) = (why.into(), f.why.name().into());
                if !why.is_empty() {
                    self.laps.given_up();
                }
                if why == overtaken::WINDOW {
                    self.snaps.keep(&self.log, id, "voided", [("asked", Some(f.basis.frame.clone())), ("now", self.store.latest())]);
                }
                self.log.ev("given_up", v);
            }
            self.see_out(id, &f, why);
        }
    }

    /// While somebody talks to us, new words are looked at with a picture from time to time. While a task is going on, all words are.
    fn ask_meanwhile(&mut self) {
        let every = Duration::from_millis(self.cfg.live.ask_every_ms);
        if every.is_zero() || self.all_there() || self.among_others() || self.task.unseen.is_none_or(|t| t.elapsed() < every) || !self.task.for_us && !self.open() {
            return;
        }
        // whoever is at work, or about to look, sees the new words with the next question anyway
        let paused = self.paused.is_some() && !self.open();
        let busy = self.acting.is_some() || self.look.is_some_and(|l| !self.can_wait(l.1)) || self.held.is_some() || paused || self.confirm.is_some();
        let asked = self.flights.values().filter(|f| f.got || !self.can_wait(f.why));
        if busy || self.settled() || self.task.trouble > 4 || asked.count() >= self.cfg.model.max_parallel || self.picture().is_none() {
            return;
        }
        self.task.engaged = true;
        self.ask(Reason::Meanwhile);
    }

    /// What was still on its way when the question was asked is there now, such as a page that has loaded. The new picture is asked about at
    /// once: the older answer still counts if it does something, and if it only wants to wait for this, nothing has been lost.
    fn ask_afresh(&mut self, now: Instant) {
        let asked = || self.flights.values();
        let busy = self.acting.is_some() || self.marking.is_some() || self.paused.is_some() || self.confirm.is_some() || self.look.is_some() || self.held.is_some();
        if !self.keeps_both() || busy || asked().count() > 2 || asked().any(|f| f.looks() || f.used) {
            return;
        }
        let Some(newest) = asked().max_by_key(|f| f.t0) else { return };
        // once for every step, and only while nothing has come of the older answer
        if !newest.known.awaits || newest.got {
            return;
        }
        // it can be read as soon as it stands there, whatever still moves beside it
        if self.store.something_rests(&newest.basis.frame, Duration::from_millis(self.cfg.screen.quiet_ms), now) {
            self.ask_beside();
        }
    }

    fn launch(&mut self, id: u64, why: Reason, ask: Ask, hold: Hold, basis: Basis, known: Known) {
        let lined = ask.link.is_some();
        let (vision, tx) = (self.vision.clone(), self.tx.clone());
        let h = tokio::spawn(async move { vision.ask(ask, hold, |size, e| drop(tx.send(Ev::Model(id, size, e)))).await });
        let abort = (!lined).then(|| h.abort_handle());
        let mut f = Flight::new(why, basis, known, abort);
        f.cancel = (lined && !self.cfg.provider.remembers()).then(|| h.abort_handle());
        self.task.knew.insert(id, f.known.heard);
        self.flights.insert(id, f);
    }

    /// The display with the window that has the keyboard, if another one is looked at.
    fn keys_elsewhere(&self) -> Option<usize> {
        let now = match &self.opts.sim {
            Some(s) => s.in_front(),
            None if cfg!(test) => displays::Front::default(),
            None => displays::front(&self.view.displays()),
        };
        self.view.keys_elsewhere(now)
    }

    fn foreground(&self) -> u64 {
        // tests must not depend on what the user is doing meanwhile
        self.opts.sim.as_ref().map_or_else(|| if cfg!(test) { 0 } else { crate::input::real_foreground() }, |s| s.foreground())
    }

    /// What is still there of the conversation is not certain, so the next question tells everything again.
    fn line_failed(&mut self) {
        self.begin_anew("failed");
        (self.line_failures, self.line_failed) = (self.line_failures + 1, Instant::now());
        if self.line_failures == LINE_FAILURES {
            say!("长连接不可用，改用单次请求");
        }
    }

    /// Nothing came of the last answer. It is asked again, later and later if that goes on.
    /// `known`: what the user can do something about.
    fn once_more(&mut self, why: Reason, what: &str, known: Option<Trouble>) {
        match self.task.trouble {
            ..=2 => self.ask(why),
            n if n <= RETRIES => {
                let most = if matches!(known, Some(Trouble::Quiet(_))) { QUIET_MOST } else { RETRY_MOST };
                self.task.again = Some(Instant::now() + later(n - 2).min(most));
                if let Some(x) = known {
                    self.trouble(x);
                }
            }
            _ => {
                self.task.resting = true;
                say!("{what}，已停止当前任务");
                self.trouble(known.unwrap_or(Trouble::Lost));
            }
        }
    }

    /// The task is open, and nobody is at work on it any more. It is asked how to go on, the second time without the conversation that has led to
    /// nothing; if nothing comes of that either, the user is told instead of watching a screen on which nothing happens.
    fn nudge(&mut self, what: &str) {
        self.task.nudged = self.task.nudged.saturating_add(1);
        let again = self.task.nudged <= NUDGES;
        self.log.ev("stalled", json!({"what": what, "again": again}));
        if again {
            if self.task.nudged > 1 {
                self.begin_anew("nothing came of it twice");
            }
            return self.ask(Reason::NextStep);
        }
        self.task.resting = true;
        // talk that it never took up is nobody's task, and neither is what was said after the end
        if (self.begun() || self.whole()) && self.task.finished.is_none() {
            say!("模型未返回下一步，已停止");
            self.trouble(Trouble::Lost);
        }
    }

    /// Nothing is under way in a task that is not done, and nothing is waited for: neither the screen nor the user, nor a moment they have agreed on.
    fn stands_still(&self) -> bool {
        let t = &self.task;
        let calm = self.acting.is_none() && self.flights.is_empty() && self.look.is_none() && self.held.is_none() && self.put_off.is_none() && self.switching.is_none();
        let turn = t.resting || t.step || t.lasting || t.waiting.is_some() || t.again.is_some() || self.confirm.is_some() || self.paused.is_some();
        let talks = self.listening() || self.speaking() || t.last_heard.elapsed() < self.cfg.live.pause();
        let there = self.reopen.is_none() && self.session.as_ref().is_some_and(|s| s.up);
        t.engaged && t.finished.is_none() && self.begun() && calm && !turn && !talks && there
    }

    /// The user has pressed the button beside a trouble, or has done something about it.
    fn try_again(&mut self) {
        self.from_the_start();
        self.no_trouble();
        self.let_hang(self.patience());
        if self.session.is_none() {
            (self.reopen, self.reconnects) = (None, 0);
            self.open_session();
        } else if self.task.engaged && self.task.finished.is_none() && self.flights.values().all(|f| f.hedged) && self.acting.is_none() {
            self.task.resting = false;
            self.ask(Reason::Retry);
        }
    }

    /// The model wants to see the screen again once what is going on there is over. That may have happened while it was still thinking
    /// about the picture it has `seen`; then nothing more may come, and it is enough that the screen is at rest.
    fn wait_for_screen(&mut self, why: Reason, seen: Option<&Arc<Frame>>) {
        let now = Instant::now();
        let news = seen.zip(self.store.latest()).is_some_and(|(f, l)| !self.store.calm(now).blind && self.store.differs(f, &l, now));
        if self.task.screen_waits == 0 && !self.task.glanced {
            self.task.waiting_since = now;
        }
        if self.task.look_in.is_some() {
            self.task.glanced = true;
            return self.look_now_and_then(seen);
        }
        // the first look that comes at once is not one of those that wait, so a slow screen is waited for as long as ever
        let glance = news && !self.task.glanced;
        // the pauses only grow with the looks the wait itself has taken, not with those that came from talk or from a screen that stood still
        let extra = std::mem::take(&mut self.task.still) || self.task.screen_waits > 0 && why.listens();
        if glance {
            self.task.glanced = true;
        } else if !extra {
            self.task.screen_waits += 1;
        }
        if self.task.screen_waits > WAIT_LOOKS && !glance {
            if self.task.screen_waits == WAIT_LOOKS + 1 {
                say!("… 等待画面变化");
            }
            return self.look_now_and_then(seen);
        }
        let (store, tx, task) = (self.store.clone(), self.tx.clone(), self.task.id);
        let q = Duration::from_millis(self.cfg.screen.quiet_ms);
        let patient = Settle::patient(q);
        let (since, s) = if news { (now - q, Settle { first: q, max: patient.max + q, ..patient }) } else { (now, patient) };
        let log = self.log.clone();
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let over = store.wait(since, s, || false);
            let _ = tx.send(Ev::ScreenWaited(task));
            log.ev("waited", json!({"ms": t0.elapsed().as_millis() as u64, "over": over.name(), "news": news}));
        });
    }

    /// What has changed since the picture the model has `seen` is news to it, also if that happened while it was still thinking.
    fn look_now_and_then(&mut self, seen: Option<&Arc<Frame>>) {
        let Some(f) = seen.cloned().or_else(|| self.store.latest()) else { return };
        self.task.waiting = Some((Instant::now(), f));
        self.task.resting = true;
        self.log.ev("waiting", json!({"looks": self.task.screen_waits, "look_in_ms": self.task.look_in.map(|t| t.as_millis() as u64)}));
    }

    /// While the user has the mouse only the marks are in question.
    fn screen_ready(&mut self) {
        self.ask(if self.paused.is_some() { Reason::Clicked } else { Reason::Screen });
    }
}

#[cfg(test)]
#[path = "agent_tests.rs"]
mod tests;
