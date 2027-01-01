//! What the user sees of us while the interface is there: a ball at the upper edge with our pointer set into it, and beside it what is going on.
//! The user may drag it: it stays at the left, in the middle or at the right, always on the screen their mouse is on.
//! When there is something to do the pointer flies out, leaves a gap, and comes back into it when that is over.
//! Both windows let clicks through and are left out of captures. The mouse hook finds out whether the user means one of the buttons;
//! only while no work can go on, and there is no hook, the ball takes the clicks itself.
//! All sizes are in units: pixels at 100 % scaling.
use crate::annotate::{COMES, Draw, Measure, Rgb};
#[cfg(windows)]
use crate::annotate_window::Dib;
use crate::annotate_window::D2;
use crate::ease::curve;
use crate::key::Safe;
use crate::overlay::{Bar, Pointer, Press, StopButton, free_part, scaling};
use crate::quota::BallQuota;
use crate::trouble::Trouble;
use crate::type_box::{self, Room, Said, Size, Sizes, TypeBox};
use crate::ui::{Face, Front, TO_CONFIRM, t};
use anyhow::{Context, Result};
#[cfg(windows)]
use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};
#[cfg(windows)]
use windows::Win32::Foundation::*;
#[cfg(windows)]
use windows::Win32::Graphics::Dwm::DwmFlush;
#[cfg(windows)]
use windows::Win32::Graphics::Gdi::*;
#[cfg(windows)]
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::*;
#[cfg(windows)]
use windows::core::{HSTRING, w};

/// Height of the white strip, and how far below the edge it is.
const HIGH: f32 = 44.0;
const TOP: f32 = 12.0;
/// The button that opens the microphone, in the lower right corner while the user types.
const MIC: f32 = 30.0;
/// The little cross that sends the ball away: how large it is, and where from the upper right corner of the strip, or of the ball alone.
const CROSS: f32 = 20.0;
const CROSS_AT: (f32, f32) = (-3.0, 1.0);
const CROSS_ALONE: f32 = 3.0;
/// The picture of the ball: side, and where it is in the strip. `MID`: the middle of the ball in it, `TIP`: the tip of the pointer.
const FRAME: f32 = 54.0;
const LEFT: f32 = -4.0;
const MID: f32 = 0.45;
const TIP: f32 = 0.36;
/// How high the pointer is while it is in the ball.
const IN_BALL: f32 = 34.2;
/// Every picture has so much free space around it.
const ROOM: f32 = 8.0;
/// Where the words begin, and how wide they and those below them may get.
const WORDS: f32 = 57.0;
const WIDE: f32 = 250.0;
const NOTE_WIDE: f32 = 300.0;
/// What is beside the text at the right while the user types. And the text itself: how wide, how high its letters, and how many lines there may be
/// before it goes on with the next of these. The last ones take what the screen has.
const SIDE: f32 = 45.0;
const TYPED: [(f32, f32, u32); 7] = [(112.0, FONT, 1), (290.0, FONT, 8), (520.0, FONT, 14), (820.0, FONT, 999), (1120.0, FONT, 999), (1120.0, 12.0, 999), (1500.0, 10.5, 999)];
const FONT: f32 = 14.0;
/// Free space between the ball and the edges of the screen at the sides, and below the longest text.
const GAP: f32 = 16.0;
/// Free space for the shadow.
const SHADOW: f32 = 44.0;
/// More of a text than this is not shown.
const NOTE_HIGH: f32 = 220.0;

const INK: Rgb = Rgb(34, 37, 45);
const SOFT: Rgb = Rgb(241, 242, 244);
const DARK: Rgb = Rgb(44, 48, 58);
const WHITE: Rgb = Rgb(255, 255, 255);
const SUB: Rgb = Rgb(100, 103, 113);
const SHADE: Rgb = Rgb(24, 28, 38);
const SLATE: Rgb = Rgb(74, 79, 91);

/// How long a few words stay, and how to begin.
const NOTE_STAYS: Duration = Duration::from_secs(5);
const TROUBLE_STAYS: Duration = Duration::from_secs(12);
const HINT_STAYS: Duration = Duration::from_millis(3600);
/// The button shows that it was pressed, then it says that it is over.
const PRESSED_FOR: Duration = Duration::from_millis(190);
const STOPPED_STAYS: Duration = Duration::from_millis(1600);
/// So long the pointer takes on its way home, and catches up on its way out: the work does not wait for it.
const HOME: f32 = 0.9;
const CATCH_UP: f32 = 0.24;
const TAP: f32 = 0.5;
/// So long the strip wobbles when it gets longer or higher under what is typed.
const WOBBLE: f32 = 0.5;
/// The ring that says how much time is left.
const SHINE: Rgb = Rgb(118, 146, 255);
/// The pointer on its way, everything as a part of how high it is: how far its edge is from its middle, all around in steps of five degrees, how far
/// from there its tip is, both ways, and the thin light line around it that makes it easy to find on something dark.
const RAYS: [f32; 72] = [
    0.55, 0.533, 0.47, 0.407, 0.359, 0.326, 0.293, 0.275, 0.257, 0.246, 0.257, 0.276, 0.293, 0.321, 0.359, 0.407, 0.47, 0.533, 0.55, 0.543, 0.502, 0.448, 0.398, 0.368,
    0.339, 0.323, 0.306, 0.294, 0.287, 0.278, 0.277, 0.273, 0.275, 0.276, 0.282, 0.287, 0.299, 0.309, 0.324, 0.351, 0.374, 0.41, 0.451, 0.517, 0.578, 0.59, 0.578, 0.518,
    0.452, 0.41, 0.375, 0.344, 0.324, 0.31, 0.295, 0.288, 0.278, 0.277, 0.276, 0.273, 0.278, 0.278, 0.288, 0.295, 0.307, 0.319, 0.34, 0.369, 0.399, 0.443, 0.503, 0.543,
];
const MIDDLE: f32 = 0.421;
const LINE: f32 = 0.062;
const LIGHT: Rgb = Rgb(236, 239, 246);
/// While it moves quickly it draws itself together to a dot, so large and in this time, and opens again where it has arrived.
const DOT: f32 = 0.3;
const GATHERS: f32 = 0.026;
const OPENS: f32 = 0.13;
const SOFTLY: [f32; 4] = [0.3, 0.0, 0.2, 1.0];
/// The dot gets long: it reaches back to where it was so long ago, but never further than so many times its height.
const REACHES: Duration = Duration::from_millis(36);
const LONGEST: f32 = 31.0;
/// The hand moves it every few milliseconds, the screen shows more pictures than that. So long behind the hand it is always between two of its steps.
const LATE: Duration = Duration::from_millis(8);
/// The ball goes to the next place when it is pulled so far to that side (units), or thrown: then it counts how far it would fly in this time. A hand
/// that moves less than `STEADY` has not pulled at all.
const PULLED: f32 = 60.0;
const FLIES: f32 = 0.25;
const STEADY: f32 = 24.0;
/// The speed of the hand is taken from its way in this time.
const LATELY: Duration = Duration::from_millis(60);
/// A spring takes it to its place, so strong, and has it there after this time.
const DRAWS: f32 = 15.0;
const GLIDES: f32 = 0.8;
/// So long the mouse has to be on another screen before the ball goes there too.
const MOVES_OVER: Duration = Duration::from_millis(200);
/// So long it has to be the user's turn before the box opens again for whoever has typed: our pointer is on its way home by then.
const YOUR_TURN: Duration = Duration::from_millis(350);
/// How long the ball flies out of the window to its place.
const ARRIVES: f32 = 0.9;

/// Whether there is anything behind the ball.
#[derive(Clone, Debug, PartialEq)]
pub enum Engine {
    /// Nothing to work with yet: there is no ball.
    Off,
    Starting,
    On,
    /// It could not start: what to say, what the button beside it says, and why.
    Trouble { text: String, button: String, why: String },
}

/// What the user wants.
#[derive(Clone, Debug, PartialEq)]
pub enum Wish {
    Press(Press),
    /// The button beside this was pressed.
    Mend(Trouble),
    /// They have begun to type into the box that had opened by itself.
    Writes,
    /// This was typed.
    Line(String),
    /// From now on the ball stays here.
    Place(Slot),
}

/// Where the ball is at the upper edge of a screen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Slot {
    Left,
    #[default]
    Middle,
    Right,
}

impl Slot {
    const ALL: [(Self, &str); 3] = [(Self::Left, "left"), (Self::Middle, "middle"), (Self::Right, "right")];

    /// Where the left end of something so wide (units) is on this screen: x, y, width, height in pixels. So it gets longer to the right, to both
    /// sides, or to the left.
    fn left(self, screen: [i32; 4], k: f32, w: f32) -> f32 {
        let along = match self {
            Self::Left => 0.0,
            Self::Middle => 0.5,
            Self::Right => 1.0,
        };
        screen[0] as f32 + GAP * k + (screen[2] as f32 - (2.0 * GAP + w) * k) * along
    }

    /// Where something so wide goes that was here with its left end when it was taken, and is let go so far (pixels) from there: a short pull to one
    /// side is enough for the next place there, and thrown it goes on. `flies`: how far it would.
    fn thrown(self, was: f32, pull: (f32, f32), flies: f32, screen: [i32; 4], k: f32, w: f32) -> Self {
        let (lands, left) = (pull.0 + flies, |s: Self| s.left(screen, k, w));
        // neither a click with an unsteady hand nor a pull downwards means one of the sides
        if pull.0.abs() < STEADY * k || lands.abs() < (PULLED * k).max(pull.1.abs() / 2.0) {
            return self;
        }
        let there = |s: &Self| (left(*s) - was) * lands.signum() > k;
        let next = Self::ALL.map(|s| s.0).into_iter().filter(there).min_by(|a, b| (left(*a) - was).abs().total_cmp(&(left(*b) - was).abs()));
        Some(Self::nearest(was + lands, screen, k, w)).filter(there).or(next).unwrap_or(self)
    }

    /// The one that is nearest when something so wide is let go with its left end here.
    fn nearest(x: f32, screen: [i32; 4], k: f32, w: f32) -> Self {
        let far = |s: Self| (s.left(screen, k, w) - x).abs();
        Self::ALL.map(|s| s.0).into_iter().min_by(|a, b| far(*a).total_cmp(&far(*b))).unwrap_or_default()
    }

    fn file() -> Option<std::path::PathBuf> {
        Some(Safe::usual()?.folder().join("ball"))
    }

    /// Where the user has put it, whichever version of the program that was.
    pub fn kept() -> Self {
        let name = Self::file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
        Self::ALL.iter().find(|s| s.1 == name.trim()).map_or(Self::default(), |s| s.0)
    }

    pub fn keep(self) {
        let (Some(file), Some((_, name))) = (Self::file(), Self::ALL.iter().find(|s| s.0 == self)) else { return };
        let _ = file.parent().map(std::fs::create_dir_all);
        // then it is in the middle again the next time, and nothing else is lost
        let _ = std::fs::write(file, name);
    }
}

// ---- what is shown ----

/// What stands at the right end.
#[derive(Clone, Debug, PartialEq)]
enum Right {
    Nothing,
    Stop,
    Answer,
    Mend(String),
}

/// What the ball does.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pose {
    Rest,
    Hear,
    Think,
    /// Grey.
    Off,
}

#[derive(Clone, Debug, PartialEq)]
struct Look {
    text: String,
    note: String,
    right: Right,
    pose: Pose,
    /// There is a button that opens the microphone.
    mic: bool,
    typing: Option<Room>,
}

impl Look {
    fn ball(pose: Pose) -> Self {
        Self { text: String::new(), note: String::new(), right: Right::Nothing, pose, mic: false, typing: None }
    }

    fn words(text: &str, right: Right, pose: Pose) -> Self {
        Self { text: text.into(), right, ..Self::ball(pose) }
    }

    /// The ball stands alone, without anything white behind it.
    fn bare(&self) -> bool {
        self.text.is_empty() && self.note.is_empty() && self.typing.is_none()
    }
}

/// Everything the ball knows.
struct State {
    face: Face,
    engine: Engine,
    note: Option<(String, Instant)>,
    hint: Option<(String, Instant)>,
    trouble: Option<(Trouble, Instant)>,
    typing: Option<Room>,
    /// What is going on was typed, and whether it has begun. When it is over they may go on typing, without pressing the ball again.
    typed: Option<bool>,
    /// When the user stopped it, and what was to be seen then.
    stopped: Option<(Instant, Look)>,
    /// The user does not want to see it as long as nothing goes on.
    hidden: bool,
    /// Optional compact quota/budget readout shown beside or below status.
    quota: Option<BallQuota>,
}

impl State {
    /// None: there is no ball.
    fn look(&self, now: Instant) -> Option<Look> {
        let fresh = |t: Instant, stays| now.saturating_duration_since(t) < stays;
        let f = &self.face;
        let mut look = match (&self.engine, &self.stopped) {
            (Engine::Off, _) => return None,
            (Engine::Trouble { text, button, why }, _) => return Some(Look { note: why.clone(), ..Look::words(text, Right::Mend(button.clone()), Pose::Off) }),
            _ if self.typing.is_some() => Look { typing: self.typing, mic: !f.typed_only && !f.mic, ..Look::ball(Pose::Rest) },
            (_, Some((at, was))) if fresh(*at, PRESSED_FOR) => return Some(was.clone()),
            (_, Some((at, _))) if fresh(*at, STOPPED_STAYS) => return Some(Look::words(t("已停止", "Stopped"), Right::Nothing, Pose::Off)),
            (Engine::Starting, _) => Look::ball(Pose::Think),
            (Engine::On, _) => self.at_work(now),
        };
        if let Some((text, _)) = self.note.as_ref().filter(|n| look.note.is_empty() && fresh(n.1, NOTE_STAYS)) {
            look.note = text.clone();
        }
        let bare = look.bare();
        // Attach passive compact quota badge only when idle and unobstructed.
        if bare
            && !self.hidden
            && !f.mic
            && look.note.is_empty()
            && self.typing.is_none()
            && let Some(q) = &self.quota
            && !q.text.is_empty()
        {
            look.text = q.text.clone();
        }
        // whoever is listened to can see it, always
        (!self.hidden || !bare || f.mic).then_some(look)
    }

    fn at_work(&self, now: Instant) -> Look {
        let f = &self.face;
        if let Some(q) = &f.question {
            return Look::words(&q.what, Right::Answer, Pose::Rest);
        }
        if let Some((x, _)) = self.trouble.filter(|x| now.saturating_duration_since(x.1) < TROUBLE_STAYS) {
            return Look::words(&x.text(), if x.cure().is_some() { Right::Mend(x.button().into()) } else { Right::Nothing }, Pose::Off);
        }
        if f.lost {
            return Look::words(t("语音未连接", "Voice is offline"), Right::Mend(t("连接", "Connect").into()), Pose::Off);
        }
        if let Some(b) = f.bar.as_ref().filter(|b| b.stop || !f.live) {
            let pose = if f.hears { Pose::Hear } else if b.moves { Pose::Think } else { Pose::Rest };
            return Look::words(short(&b.text), if b.stop || f.mic { Right::Stop } else { Right::Nothing }, pose);
        }
        if let Some((text, _)) = self.hint.as_ref().filter(|h| now.saturating_duration_since(h.1) < HINT_STAYS) {
            return Look::words(text, Right::Nothing, Pose::Rest);
        }
        match (f.live, f.open, f.up) {
            (true, true, true) => Look::words(t("聆听中", "Listening"), Right::Stop, if f.hears { Pose::Hear } else { Pose::Rest }),
            (true, true, false) => Look::ball(Pose::Think),
            (_, false, _) => Look::ball(Pose::Off),
            _ if f.mic => Look::words(t("聆听中", "Listening"), Right::Stop, Pose::Hear),
            _ => Look::ball(if f.hears { Pose::Hear } else { Pose::Rest }),
        }
    }

    /// When the look changes without anybody saying anything.
    fn next(&self, now: Instant) -> Option<Duration> {
        let left = |since: Option<Instant>, stays: Duration| since.and_then(|s| (s + stays).checked_duration_since(now));
        let stopped = self.stopped.as_ref().map(|s| s.0);
        [left(stopped, PRESSED_FOR), left(stopped, STOPPED_STAYS), left(self.note.as_ref().map(|n| n.1), NOTE_STAYS), left(self.trouble.map(|x| x.1), TROUBLE_STAYS), left(self.hint.as_ref().map(|h| h.1), HINT_STAYS)].into_iter().flatten().min()
    }

    fn told(&mut self, f: Front) {
        match f {
            Front::Face(face) => {
                let (old, now) = (&self.face, Instant::now());
                if face.mic && !old.mic || face.bar.is_some() && old.bar.is_none() || face.question.is_some() {
                    // it goes on already
                    self.stopped = None;
                } else if self.stopped.is_none() && !self.hidden && self.trouble.is_none() && old.live && old.open && !face.open && !face.lost {
                    // switched off in some other way than with the button
                    self.stopped = Some((now.checked_sub(PRESSED_FOR).unwrap_or(now), Look::ball(Pose::Off)));
                }
                if face.hears && !old.hears || face.bar.is_some() && old.bar.is_none() {
                    // they try it again
                    self.trouble = None;
                }
                if face.hears && !old.hears {
                    // and would rather talk
                    self.typed = None;
                }
                if !face.yours && self.typed.is_some() {
                    self.typed = Some(true);
                }
                self.face = face;
            }
            Front::Trouble(x) => self.trouble = x.map(|x| (x, Instant::now())),
            Front::Note(text) => self.note = Some((text, Instant::now())),
        }
    }

    /// The user has pressed the button. That is to be seen at once, whatever the work still has to finish.
    fn stop(&mut self, now: Instant) {
        if self.stopped.as_ref().is_none_or(|s| now.saturating_duration_since(s.0) > STOPPED_STAYS)
            && let Some(was) = self.look(now)
        {
            self.stopped = Some((now, Look { pose: Pose::Off, ..was }));
        }
    }

    /// Nothing is being done that the user has to see, so the ball may go.
    fn idle(&self) -> bool {
        let f = &self.face;
        self.engine == Engine::On && f.question.is_none() && !f.bar.as_ref().is_some_and(|b| b.stop)
    }

    /// How far the button is with going in and coming out, 0 to 1.
    fn pushed(&self, now: Instant) -> Option<f32> {
        let (at, _) = self.stopped.as_ref()?;
        Some(now.saturating_duration_since(*at).as_secs_f32() / PRESSED_FOR.as_secs_f32()).filter(|p| *p < 1.0)
    }

    /// The ball gives a start when it is over.
    fn start(&self, now: Instant) -> f32 {
        let since = |at: &Instant| now.saturating_duration_since(*at).as_secs_f32() - PRESSED_FOR.as_secs_f32();
        self.stopped.as_ref().map(|s| since(&s.0) / 0.3).filter(|p| (0.0..1.0).contains(p)).map_or(0.0, |p| (std::f32::consts::PI * p).sin())
    }
}

/// The bar says it at more length, for those who read it in the terminal as well.
fn short(text: &str) -> &str {
    match text {
        "聆听中" => t("聆听中", "Listening"),
        "执行中" => t("执行中", "Working"),
        "正在转写" => t("识别中", "Transcribing"),
        "等待用户操作" => t("等待操作", "Your turn"),
        other => other,
    }
}

// ---- where everything is ----

/// In units from the top left corner of the strip.
#[derive(Clone, Debug, PartialEq)]
struct Layout {
    w: f32,
    h: f32,
    top: f32,
    text: String,
    text_w: f32,
    note: String,
    /// Left, top, width, height.
    note_at: [f32; 4],
    /// The button that opens the microphone, if there is one; and the middle of the little cross, whether or not that is to be seen.
    mic: Option<[f32; 4]>,
    cross: (f32, f32),
    /// What can be pressed, and what is written on it.
    buttons: Vec<(Press, [f32; 4], String)>,
}

/// `k`: pixels per unit; texts are measured as they will be drawn.
fn layout(l: &Look, m: &impl Measure, k: f32) -> Layout {
    if let Some(r) = &l.typing {
        let (mut w, line) = (WORDS + r.wide as f32 / k + SIDE, HIGH + (r.rows - 1) as f32 * r.row as f32 / k);
        // what they are told while they type, or was just before, stands below that
        let (mut h, mut note_at) = (line, [0.0; 4]);
        if !l.note.is_empty() {
            let (nw, nh) = m.text(&l.note, FONT * k, NOTE_WIDE * k);
            let (nw, nh) = (nw / k, (nh / k).min(NOTE_HIGH));
            (w, h, note_at) = (w.max(WORDS + nw + 24.0), line + nh + 8.0, [WORDS, line - 3.0, nw + 1.0, nh]);
        }
        let mic = l.mic.then_some([w - 7.0 - MIC, line - 7.0 - MIC, MIC, MIC]);
        return Layout { w, h, top: TOP, text: String::new(), text_w: 0.0, note: l.note.clone(), note_at, mic, cross: (w + CROSS_AT.0, CROSS_AT.1), buttons: vec![] };
    }
    let wide = |s: &str| m.text(s, FONT * k, 1e4).0 / k;
    let (mut text, mut note) = (l.text.clone(), l.note.clone());
    // what the user has to agree to is never cut off
    if l.right == Right::Answer && wide(&text) > WIDE {
        note = std::mem::replace(&mut text, t("需要确认", "Please confirm").into());
    }
    if wide(&text) > WIDE {
        while !text.is_empty() && wide(&format!("{text}…")) > WIDE {
            text.pop();
        }
        text.push('…');
    }
    let text_w = if text.is_empty() { 0.0 } else { wide(&text) };
    let end = WORDS + text_w;
    let (yes, no) = (t("确认", "Yes"), t("取消", "No"));
    let mut buttons = vec![];
    let mut w = match &l.right {
        _ if text.is_empty() => HIGH,
        Right::Nothing => end + 18.0,
        Right::Stop => end + 50.0,
        Right::Answer => end + 14.0 + 54.0 + 6.0 + 54.0 + 6.0,
        Right::Mend(b) => end + 14.0 + wide(b) + 26.0 + 6.0,
    };
    let (mut h, mut note_at) = (HIGH, [0.0; 4]);
    if !note.is_empty() {
        let (nw, nh) = m.text(&note, FONT * k, NOTE_WIDE * k);
        let (nw, nh, y) = (nw / k, (nh / k).min(NOTE_HIGH), if text.is_empty() { 11.0 } else { 41.0 });
        w = w.max(WORDS + nw + 24.0);
        h = (y + nh + 11.0).max(HIGH);
        note_at = [WORDS, y, nw + 1.0, nh];
    }
    match &l.right {
        Right::Stop => buttons.push((Press::Stop, [w - HIGH, 0.0, HIGH, HIGH], String::new())),
        Right::Answer => {
            buttons.push((Press::Yes, [w - 60.0, 6.0, 54.0, 32.0], yes.into()));
            buttons.push((Press::No, [w - 120.0, 6.0, 54.0, 32.0], no.into()));
        }
        Right::Mend(b) => {
            let bw = wide(b) + 26.0;
            buttons.push((Press::Mend, [w - bw - 6.0, 6.0, bw, 32.0], b.clone()));
        }
        Right::Nothing => {}
    }
    let cross = (w + if l.bare() { CROSS_ALONE } else { CROSS_AT.0 }, CROSS_AT.1);
    Layout { w, h, top: TOP, text, text_w, note, note_at, mic: None, cross, buttons }
}

impl Layout {
    /// What can be pressed, on the desktop. While the user types the strip belongs to the box they type in. `cross`: it is to be seen.
    fn areas(&self, slot: Slot, screen: [i32; 4], k: f32, typing: bool, cross: bool) -> Vec<(Press, [i32; 4])> {
        let (x, y) = (slot.left(screen, k, self.w), screen[1] as f32 + self.top * k);
        let on = |[l, t, w, h]: [f32; 4]| [(x + l * k) as i32, ((y + t * k) as i32).max(screen[1]), (x + (l + w) * k).ceil() as i32, (y + (t + h) * k).ceil() as i32];
        let whole = (if typing { Press::Field } else { Press::Ball }, on([0.0, 0.0, self.w, self.h]));
        let half = CROSS / 2.0 + 2.0;
        let cross = cross.then(|| (Press::Hide, on([self.cross.0 - half, self.cross.1 - half, 2.0 * half, 2.0 * half])));
        // easier to hit than it looks
        let mic = self.mic.map(|[l, t, w, h]| (Press::Mic, on([l - 4.0, t - 4.0, w + 8.0, h + 8.0])));
        cross.into_iter().chain(mic).chain(self.buttons.iter().map(|(p, r, _)| (*p, on(*r)))).chain([whole]).collect()
    }
}

/// The sizes for what is typed on a screen that is so large in pixels.
fn sizes([w, h]: [i32; 2], k: f32) -> Sizes {
    let most = w as f32 / k - 2.0 * GAP - WORDS - SIDE;
    let mut all: Vec<Size> = vec![];
    for (wide, font, rows) in TYPED {
        let s = Size { wide: (wide.min(most) * k) as i32, font: font * k, rows };
        // on a small screen two of them may be the same
        all.pop_if(|l| l.wide == s.wide && l.font == s.font && l.rows > 1);
        all.push(s);
    }
    Sizes { all, below: h - ((TOP + HIGH + GAP) * k) as i32 }
}

/// Where the text that needs so much room is to be seen, on the desktop, in a strip with its corner here (pixels) that is so large (units) at
/// this moment: between the ball and the microphone.
fn field((x, y): (f32, f32), (w, h): (f32, f32), r: Room, k: f32) -> [i32; 4] {
    let edge = (HIGH * k - r.row as f32) / 2.0;
    let (right, low) = ((WORDS * k + r.wide as f32).min((w - SIDE) * k), (edge + (r.rows as i32 * r.row) as f32).min(h * k - edge));
    [x + WORDS * k, y + edge, x + right, y + low].map(|v| v.round() as i32)
}

// ---- movement ----

const SPRING: [f32; 4] = [0.32, 1.25, 0.5, 1.0];
const EVEN: [f32; 4] = [0.45, 0.05, 0.25, 1.0];
const PLAIN: [f32; 4] = [0.25, 0.1, 0.25, 1.0];

/// So long a spring needs to come to rest.
const SWINGS: f32 = 0.62;

/// A spring that is let go, from 0 to 1 while `t` does the same: too far, back, and there.
fn swing(t: f32) -> f32 {
    let (soft, quick, s) = (0.52f32, 13.0, SWINGS * t);
    let d = quick * (1.0 - soft * soft).sqrt();
    let left = (-soft * quick * s).exp() * ((d * s).cos() + soft * quick / d * (d * s).sin());
    1.0 - left * (1.0 - t.powi(4))
}

#[derive(Clone, Copy)]
enum By {
    Curve([f32; 4]),
    Swing,
    /// Drawn to its place by a spring, but first it goes on as quickly (per second) as it was let go.
    Thrown(f32),
}

/// A number on its way to another.
struct Glide {
    from: f32,
    to: f32,
    since: Instant,
    secs: f32,
    by: By,
}

impl Glide {
    fn new(at: f32, secs: f32, by: [f32; 4]) -> Self {
        Self { from: at, to: at, since: Instant::now() - Duration::from_secs(9), secs, by: By::Curve(by) }
    }

    fn swinging(at: f32) -> Self {
        Self { by: By::Swing, ..Self::new(at, SWINGS, PLAIN) }
    }

    fn at(&self, now: Instant) -> f32 {
        let s = now.saturating_duration_since(self.since).as_secs_f32();
        let t = s / self.secs;
        if t >= 1.0 || self.from == self.to {
            return self.to;
        }
        let far = match self.by {
            By::Curve(c) => curve(c, t),
            By::Swing => swing(t),
            By::Thrown(speed) => {
                let off = self.from - self.to;
                return self.to + (off + (speed + DRAWS * off) * s) * (-DRAWS * s).exp();
            }
        };
        self.from + (self.to - self.from) * far
    }

    fn go(&mut self, to: f32, now: Instant) {
        if to != self.to {
            (self.from, self.to, self.since) = (self.at(now), to, now);
        }
    }

    /// The same, in another time than usual.
    fn turn(&mut self, to: f32, secs: f32, now: Instant) {
        (self.from, self.to, self.since, self.secs) = (self.at(now), to, now, secs);
    }

    /// Let go here with this speed. It never flies past its place, however hard it is thrown.
    fn throw(&mut self, from: f32, to: f32, speed: f32, now: Instant) {
        let most = DRAWS * (to - from);
        let speed = if speed * most > 0.0 { speed.abs().min(most.abs()).copysign(most) } else { speed };
        (self.from, self.to, self.since, self.by) = (from, to, now, By::Thrown(speed));
    }

    fn jump(&mut self, to: f32) {
        (self.from, self.to) = (to, to);
    }

    fn moves(&self, now: Instant) -> bool {
        self.from != self.to && now.saturating_duration_since(self.since).as_secs_f32() < self.secs
    }
}

// ---- drawing ----

/// Premultiplied BGRA.
#[derive(Clone)]
struct Picture {
    w: usize,
    h: usize,
    px: Vec<u8>,
}

impl Picture {
    fn new(w: usize, h: usize) -> Self {
        Self { w, h, px: vec![0; w * h * 4] }
    }

    /// One of the pictures that came with the program, so many pixels wide.
    fn read(png: &[u8], side: usize) -> Result<Self> {
        let mut im = image::load_from_memory(png)?.into_rgba32f();
        // edges stay clean only if colors count as much as they are solid
        for p in im.pixels_mut() {
            let a = p.0[3];
            p.0[..3].iter_mut().for_each(|c| *c *= a);
        }
        let im = image::imageops::resize(&im, side as u32, side as u32, image::imageops::FilterType::Lanczos3);
        let to = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let px = im.pixels().flat_map(|p| {
            let a = p.0[3].clamp(0.0, 1.0);
            [to(p.0[2].min(a)), to(p.0[1].min(a)), to(p.0[0].min(a)), to(a)]
        });
        Ok(Self { w: side, h: side, px: px.collect() })
    }

    /// Lay one pixel on top; `c` is premultiplied, 0 to 255.
    fn over(&mut self, i: usize, c: [f32; 4]) {
        let p = &mut self.px[i * 4..][..4];
        let rest = 1.0 - c[3] / 255.0;
        for (p, c) in p.iter_mut().zip(c) {
            *p = (c + *p as f32 * rest).round().min(255.0) as u8;
        }
    }

    /// A shape given by the distance of a point to its edge, negative inside.
    fn fill(&mut self, [x0, y0, x1, y1]: [f32; 4], color: Rgb, alpha: f32, away: impl Fn(f32, f32) -> f32) {
        let (xs, ys) = ((x0 - 1.0).max(0.0) as usize..((x1 + 2.0).max(0.0) as usize).min(self.w), (y0 - 1.0).max(0.0) as usize..((y1 + 2.0).max(0.0) as usize).min(self.h));
        for y in ys {
            for x in xs.clone() {
                let a = (0.5 - away(x as f32 + 0.5, y as f32 + 0.5)).clamp(0.0, 1.0) * alpha;
                if a > 0.0 {
                    self.over(y * self.w + x, [color.2 as f32 * a, color.1 as f32 * a, color.0 as f32 * a, 255.0 * a]);
                }
            }
        }
    }

    fn round(&mut self, r: [f32; 4], radius: f32, color: Rgb, alpha: f32) {
        self.fill([r[0], r[1], r[0] + r[2], r[1] + r[3]], color, alpha, |x, y| rounded(r, radius, x, y));
    }

    /// Everything that is no further from something than this.
    fn lay(&mut self, f: &Field, around: f32, color: Rgb, alpha: f32) {
        for (i, d) in f.away.iter().enumerate().filter(|(_, d)| **d < around + 0.5) {
            let a = (0.5 + around - d).min(1.0) * alpha;
            self.over(i, [color.2 as f32 * a, color.1 as f32 * a, color.0 as f32 * a, 255.0 * a]);
        }
    }

    /// A line with round ends.
    fn line(&mut self, a: (f32, f32), b: (f32, f32), thick: f32, color: Rgb, alpha: f32) {
        let (r, d) = (thick / 2.0, (b.0 - a.0, b.1 - a.1));
        let around = [a.0.min(b.0) - r, a.1.min(b.1) - r, a.0.max(b.0) + r, a.1.max(b.1) + r];
        self.fill(around, color, alpha, |x, y| {
            let t = (((x - a.0) * d.0 + (y - a.1) * d.1) / (d.0 * d.0 + d.1 * d.1).max(1e-6)).clamp(0.0, 1.0);
            (x - a.0 - d.0 * t).hypot(y - a.1 - d.1 * t) - r
        });
    }

    /// Another picture on top, `side` pixels wide with its corner at `at`. `mask`: how much of it may be seen at each pixel.
    fn stamp(&mut self, p: &Picture, at: (f32, f32), side: f32, alpha: f32, mask: Option<&[u8]>) {
        if alpha <= 0.0 || side < 1.0 {
            return;
        }
        let (step, tall) = (p.w as f32 / side, side * p.h as f32 / p.w as f32);
        let get = |x: i32, y: i32, c: usize| if x < 0 || y < 0 || x >= p.w as i32 || y >= p.h as i32 { 0.0 } else { p.px[(y as usize * p.w + x as usize) * 4 + c] as f32 };
        for y in at.1.floor().max(0.0) as usize..((at.1 + tall).ceil().max(0.0) as usize).min(self.h) {
            for x in at.0.floor().max(0.0) as usize..((at.0 + side).ceil().max(0.0) as usize).min(self.w) {
                let (u, v) = ((x as f32 + 0.5 - at.0) * step - 0.5, (y as f32 + 0.5 - at.1) * step - 0.5);
                let (i, j, fu, fv) = (u.floor() as i32, v.floor() as i32, u - u.floor(), v - v.floor());
                let k = alpha * mask.map_or(1.0, |m| m[y * self.w + x] as f32 / 255.0);
                let c = std::array::from_fn(|c| ((get(i, j, c) * (1.0 - fu) + get(i + 1, j, c) * fu) * (1.0 - fv) + (get(i, j + 1, c) * (1.0 - fu) + get(i + 1, j + 1, c) * fu) * fv) * k);
                self.over(y * self.w + x, c);
            }
        }
    }
}

/// Distance to the edge of a rectangle with round corners (left, top, width, height), negative inside.
fn rounded([l, t, w, h]: [f32; 4], r: f32, x: f32, y: f32) -> f32 {
    let r = r.min(w / 2.0).min(h / 2.0);
    let (qx, qy) = ((x - l - w / 2.0).abs() - w / 2.0 + r, (y - t - h / 2.0).abs() - h / 2.0 + r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// The white strip with its shadow, and how much of each pixel it covers. `r`: left, top, width, height in pixels.
fn strip(w: usize, h: usize, r: [f32; 4], k: f32, alpha: f32) -> (Picture, Vec<u8>) {
    let (mut p, mut mask) = (Picture::new(w, h), vec![0; w * h]);
    if alpha <= 0.0 {
        return (p, mask);
    }
    // how dark a blurred edge is at this distance from it
    let soft = |d: f32, blur: f32| 1.0 / (1.0 + (1.7 * d / (blur / 2.0 * k)).exp());
    let round = HIGH / 2.0 * k;
    let one = |x: usize, y: usize| {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let d = rounded(r, round, fx, fy);
        let cover = (0.5 - d).clamp(0.0, 1.0);
        let dark = if cover >= 1.0 {
            0.0
        } else {
            let near = 0.2 * (0.5 - d + 0.5 * k).clamp(0.0, 1.0);
            let low = 0.1 * soft(rounded(r, round, fx, fy - 2.0 * k), 5.0);
            let far = 0.2 * soft(rounded(r, round, fx, fy - 10.0 * k), 28.0);
            1.0 - (1.0 - near) * (1.0 - low) * (1.0 - far)
        };
        let under = dark * (1.0 - cover);
        let c = |s: u8| ((255.0 * cover + s as f32 * under) * alpha).round() as u8;
        ([c(SHADE.2), c(SHADE.1), c(SHADE.0), ((cover + under) * alpha * 255.0).round() as u8], (cover * alpha * 255.0).round() as u8)
    };
    // between the round corners all of a line is the same, and with a long text that is most of the picture
    let (from, to) = (((r[0] + round).ceil().max(0.0) as usize).min(w), ((r[0] + r[2] - round).floor().max(0.0) as usize).min(w));
    for y in 0..h {
        let mut put = |x: usize, (c, m): ([u8; 4], u8)| {
            p.px[(y * w + x) * 4..][..4].copy_from_slice(&c);
            mask[y * w + x] = m;
        };
        if from < to {
            let same = one(from, y);
            (from..to).for_each(|x| put(x, same));
        }
        (0..from).chain(to.max(from)..w).for_each(|x| put(x, one(x, y)));
    }
    (p, mask)
}

/// The pictures that came with the program, for one scaling.
struct Pictures {
    ball: Picture,
    light: Picture,
    pen: Picture,
    ball_off: Picture,
    pen_off: Picture,
}

impl Pictures {
    fn new(k: f32) -> Result<Self> {
        let home = ((FRAME + 2.0 * ROOM) * k).round() as usize;
        Ok(Self {
            ball: Picture::read(include_bytes!("../assets/ball.png"), home)?,
            light: Picture::read(include_bytes!("../assets/light.png"), home)?,
            pen: Picture::read(include_bytes!("../assets/pen.png"), home)?,
            ball_off: Picture::read(include_bytes!("../assets/ball-off.png"), home)?,
            pen_off: Picture::read(include_bytes!("../assets/pen-off.png"), home)?,
        })
    }
}

/// Words as a picture. Drawn on white, where they will stand, or on the color of the button.
fn words(d2: &mut D2, text: &str, w: f32, h: f32, color: Rgb, k: f32, center: bool, on: Rgb) -> Result<Picture> {
    let area = [0.0, 0.0, (w * k).ceil().max(1.0), (h * k).ceil().max(1.0)];
    let l = d2.layer(&[Draw::Text { area, text: text.into(), font: FONT * k, pad: (0.0, 0.0), center, color, plate: Some(on), alpha: 1.0 }], area)?;
    Ok(Picture { w: l.w as usize, h: l.h as usize, px: l.px })
}

// ---- windows ----

#[cfg(windows)]
thread_local! {
    /// Where the user has pressed, while the ball takes clicks itself, and whether with the right button.
    static PRESSED: Cell<Option<(i32, i32, bool)>> = const { Cell::new(None) };
}

#[cfg(windows)]
extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_LBUTTONDOWN | WM_RBUTTONUP => {
            let mut p = POINT { x: l.0 as i16 as i32, y: (l.0 >> 16) as i16 as i32 };
            if unsafe { ClientToScreen(h, &mut p) }.as_bool() {
                PRESSED.set(Some((p.x, p.y, m == WM_RBUTTONUP)));
            }
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(h, m, w, l) },
    }
}

/// A window that shows a picture of ours, and nothing where that is clear.
#[cfg(windows)]
struct Glass {
    hwnd: HWND,
    dib: Option<Dib>,
    shown: bool,
    takes: bool,
}

#[cfg(windows)]
impl Glass {
    fn new(name: &str) -> Result<Self> {
        unsafe {
            let class = HSTRING::from(name);
            let module = GetModuleHandleW(None)?;
            // registering twice is harmless
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: module.into(), lpszClassName: windows::core::PCWSTR(class.as_ptr()), hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default() });
            let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
            let hwnd = CreateWindowExW(ex, &class, w!("SayHand"), WS_POPUP, 0, 0, 0, 0, None, None, Some(module.into()), None)?;
            // refused on old versions of Windows; then it would only be a small thing in our screenshots
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            Ok(Self { hwnd, dib: None, shown: false, takes: false })
        }
    }

    /// Whether clicks stop here.
    fn take_clicks(&mut self, yes: bool) {
        if std::mem::replace(&mut self.takes, yes) != yes {
            unsafe {
                let ex = GetWindowLongW(self.hwnd, GWL_EXSTYLE);
                SetWindowLongW(self.hwnd, GWL_EXSTYLE, if yes { ex & !(WS_EX_TRANSPARENT.0 as i32) } else { ex | WS_EX_TRANSPARENT.0 as i32 });
            }
        }
    }

    fn take_pressed(&self) -> Option<(i32, i32, bool)> {
        PRESSED.take()
    }

    fn show(&mut self, p: &Picture, at: (i32, i32), alpha: f32) -> Result<()> {
        #[cfg(test)]
        tests::film(self.hwnd, tests::Seen::Picture(p, at, alpha));
        let (w, h) = (p.w as i32, p.h as i32);
        if self.dib.as_ref().is_none_or(|d| d.w < w || d.h < h) {
            let old = self.dib.as_ref().map_or((0, 0), |d| (d.w, d.h));
            self.dib = Some(Dib::new(old.0.max((w + 127) / 128 * 128), old.1.max((h + 127) / 128 * 128))?);
        }
        let dib = self.dib.as_ref().expect("made above");
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: (255.0 * alpha.clamp(0.0, 1.0)) as u8, AlphaFormat: AC_SRC_ALPHA as u8 };
        unsafe {
            for (y, row) in p.px.chunks_exact(p.w * 4).enumerate() {
                std::ptr::copy_nonoverlapping(row.as_ptr(), dib.bits.add(y * dib.w as usize * 4), row.len());
            }
            UpdateLayeredWindow(self.hwnd, None, Some(&POINT { x: at.0, y: at.1 }), Some(&SIZE { cx: w, cy: h }), Some(dib.dc), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA)?;
            if !std::mem::replace(&mut self.shown, true) {
                SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW)?;
            }
        }
        Ok(())
    }

    fn hide(&mut self) {
        if std::mem::take(&mut self.shown) {
            #[cfg(test)]
            tests::film(self.hwnd, tests::Seen::Gone);
            let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        }
    }
}

#[cfg(windows)]
impl Drop for Glass {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

#[cfg(target_os = "macos")]
struct Glass {
    inner: crate::macos::ball::Glass,
    shown: bool,
    takes: bool,
}

#[cfg(target_os = "macos")]
impl Glass {
    fn new(name: &str) -> Result<Self> {
        Ok(Self { inner: crate::macos::ball::Glass::new(name)?, shown: false, takes: false })
    }

    fn take_clicks(&mut self, yes: bool) {
        self.takes = yes;
        self.inner.take_clicks(yes);
    }

    fn take_pressed(&self) -> Option<(i32, i32, bool)> {
        self.inner.take_pressed()
    }

    fn show(&mut self, p: &Picture, at: (i32, i32), alpha: f32) -> Result<()> {
        let r = self.inner.show(&p.px, p.w, p.h, at, alpha);
        self.shown = self.inner.shown;
        r
    }

    fn hide(&mut self) {
        self.inner.hide();
        self.shown = self.inner.shown;
    }
}

// ---- the pointer ----

/// How far each pixel of a picture is from something, negative inside.
struct Field {
    w: usize,
    h: usize,
    away: Vec<f32>,
}

impl Field {
    fn new(w: usize, h: usize) -> Self {
        Self { w, h, away: vec![f32::MAX; w * h] }
    }

    fn near(&mut self, xs: (f32, f32), y: usize, away: impl Fn(f32, f32) -> f32) {
        for x in xs.0.max(0.0) as usize..((xs.1 + 1.0).max(0.0) as usize).min(self.w) {
            let d = &mut self.away[y * self.w + x];
            *d = d.min(away(x as f32 + 0.5, y as f32 + 0.5));
        }
    }

    /// A shape with these corners, counting so much around it.
    fn shape(&mut self, corners: &[(f32, f32)], around: f32) {
        let edge = corners.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |e, p| [e[0].min(p.0), e[1].min(p.1), e[2].max(p.0), e[3].max(p.1)]);
        for y in (edge[1] - around).max(0.0) as usize..((edge[3] + around + 1.0).max(0.0) as usize).min(self.h) {
            self.near((edge[0] - around, edge[2] + around), y, |x, y| {
                let (mut least, mut inside, mut a) = (f32::MAX, false, corners[corners.len() - 1]);
                for &b in corners {
                    let (dx, dy, px, py) = (b.0 - a.0, b.1 - a.1, x - a.0, y - a.1);
                    let t = ((px * dx + py * dy) / (dx * dx + dy * dy).max(1e-6)).clamp(0.0, 1.0);
                    least = least.min((px - dx * t).hypot(py - dy * t));
                    if (a.1 > y) != (b.1 > y) && x < a.0 + dx * (y - a.1) / dy {
                        inside = !inside;
                    }
                    a = b;
                }
                if inside { -least } else { least }
            });
        }
    }

    /// A stripe through these points, so thick (from its middle) at each of them, counting so much around it.
    fn stripe(&mut self, points: &[((f32, f32), f32)], around: f32) {
        for p in points.windows(2) {
            let [(a, thick), (b, thin)] = [p[0], p[1]];
            let (r, d) = (thick.max(thin) + around, (b.0 - a.0, b.1 - a.1));
            let long = (d.0 * d.0 + d.1 * d.1).max(1e-6);
            for y in (a.1.min(b.1) - r).max(0.0) as usize..((a.1.max(b.1) + r + 1.0).max(0.0) as usize).min(self.h) {
                // only the part of the stripe that is as high as this row
                let at = |v: f32| if d.1.abs() < 1e-3 { None } else { Some(((v - a.1) / d.1).clamp(0.0, 1.0)) };
                let (s, t) = (at(y as f32 - r).unwrap_or(0.0), at(y as f32 + 1.0 + r).unwrap_or(1.0));
                let (x0, x1) = (a.0 + d.0 * s, a.0 + d.0 * t);
                self.near((x0.min(x1) - r, x0.max(x1) + r), y, |x, y| {
                    let (px, py) = (x - a.0, y - a.1);
                    let t = ((px * d.0 + py * d.1) / long).clamp(0.0, 1.0);
                    (px - d.0 * t).hypot(py - d.1 * t) - thick - (thin - thick) * t
                });
            }
        }
    }
}

/// Our pointer while it is not in the ball.
struct Flight {
    glass: Glass,
    /// Where the work has it.
    at: Option<(i32, i32)>,
    /// Where it was put lately and when, the newest last.
    way: VecDeque<(Instant, (f32, f32))>,
    /// When it left the ball, how far from there the work began, how much of the size it has in the ball it had then, and how long it takes to
    /// catch up.
    off: (Instant, (f32, f32), f32, f32),
    /// Since when it writes a text. The one who draws that draws it as well, once it is there.
    lent: Option<Instant>,
    /// On its way home: since when, and from where.
    leaving: Option<(Instant, (f32, f32))>,
    tapped: Option<Instant>,
    busy: Instant,
    stays: bool,
    /// So long after the last thing it did it goes home by itself, unless a task is going on.
    rest: Duration,
    /// How high it is (units), on a screen with this scaling. It may be on another screen than the ball.
    high: f32,
    k: f32,
    /// How it looks in the ball.
    gloss: Picture,
    /// How much of it is a dot.
    dot: Glide,
    /// Nothing but the pointer itself was drawn last, here.
    plain: Option<(f32, f32)>,
}

impl Flight {
    fn new(high: f32, rest: Duration) -> Result<Self> {
        let now = Instant::now();
        // the window with our marks goes right under the one of this class
        let glass = Glass::new("sayhand pointer")?;
        let gloss = Picture::read(include_bytes!("../assets/pen.png"), (2.0 * (FRAME + 2.0 * ROOM)) as usize)?;
        Ok(Self { glass, at: None, way: VecDeque::new(), off: (now, (0.0, 0.0), 0.0, CATCH_UP), lent: None, leaving: None, tapped: None, busy: now, stays: false, rest, high, k: 1.0, gloss, dot: Glide::new(0.0, OPENS, SOFTLY), plain: None })
    }

    /// So high (units) from now on, on a screen with this scaling.
    fn sized(&mut self, high: f32, k: f32) {
        if (high, k) != (self.high, self.k) {
            (self.high, self.k, self.plain) = (high, k, None);
        }
    }

    /// It is not in the ball.
    fn out(&self) -> bool {
        self.at.is_some()
    }

    /// `home`: where its tip is while it is in the ball, on the desktop.
    fn go(&mut self, x: i32, y: i32, home: (f32, f32)) {
        let (now, to) = (Instant::now(), (x as f32, y as f32));
        self.busy = now;
        if self.at.is_none() || self.leaving.is_some() {
            let (from, t) = self.leaving.take().map_or((home, 1.0), |l| self.on_the_way(l, home, now));
            self.off = (now, (from.0 - to.0, from.1 - to.1), t, CATCH_UP);
            self.way.clear();
        }
        if self.lent.take().is_some() {
            // the work begins where it was writing
            (self.off.1, self.off.2) = ((0.0, 0.0), 0.0);
            self.way.clear();
            self.dot.jump(1.0);
        }
        self.at = Some((x, y));
        // until now it has stood where it was
        if let Some(&(since, last)) = self.way.back() && now.saturating_duration_since(since) > LATE {
            self.way.push_back((now - LATE, last));
        }
        self.way.push_back((now, to));
        while self.way.len() > 2 && now.saturating_duration_since(self.way[1].0) > LATE + REACHES {
            self.way.pop_front();
        }
    }

    /// Fly there as a dot, and write.
    fn lend(&mut self, x: i32, y: i32, home: (f32, f32)) {
        let (now, to) = (Instant::now(), (x as f32, y as f32));
        let (from, grown) = self.seen(home, now).unwrap_or((home, 1.0));
        (self.at, self.leaving, self.busy, self.lent) = (Some((x, y)), None, now, Some(now));
        self.off = (now, (from.0 - to.0, from.1 - to.1), grown, COMES);
        self.way = [(now, to)].into();
        self.dot.turn(1.0, GATHERS, now);
    }

    /// Nothing more to write: the dot opens here.
    fn back(&mut self, x: i32, y: i32) {
        let now = Instant::now();
        (self.at, self.busy, self.lent) = (Some((x, y)), now, None);
        (self.off.1, self.off.2) = ((0.0, 0.0), 0.0);
        self.way = [(now, (x as f32, y as f32))].into();
        self.dot.jump(1.0);
        self.dot.turn(0.0, OPENS, now);
    }

    /// The text has it now.
    fn writes(&self, now: Instant) -> bool {
        // a little later than it is drawn there, so that it is never missing
        self.lent.is_some_and(|t| now.saturating_duration_since(t).as_secs_f32() > COMES + 0.02)
    }

    /// Where the work had it at this moment, between two places it was put.
    fn put(&self, t: Instant) -> Option<(f32, f32)> {
        let t = t - LATE;
        let i = self.way.partition_point(|p| p.0 <= t);
        let Some(&(from, a)) = i.checked_sub(1).and_then(|i| self.way.get(i)) else { return self.way.front().map(|p| p.1) };
        let Some(&(to, b)) = self.way.get(i) else { return Some(a) };
        let s = (t - from).as_secs_f32() / (to - from).as_secs_f32().max(1e-6);
        Some((a.0 + (b.0 - a.0) * s, a.1 + (b.1 - a.1) * s))
    }

    fn on_the_way(&self, (since, from): (Instant, (f32, f32)), home: (f32, f32), now: Instant) -> ((f32, f32), f32) {
        let t = (now.saturating_duration_since(since).as_secs_f32() / HOME).min(1.0);
        let s = curve(EVEN, t);
        ((from.0 + (home.0 - from.0) * s, from.1 + (home.1 - from.1) * s), t)
    }

    /// How much is left of the way out of the ball to where the work is.
    fn left(&self, now: Instant) -> f32 {
        1.0 - curve([0.2, 0.7, 0.3, 1.0], (now.saturating_duration_since(self.off.0).as_secs_f32() / self.off.3).min(1.0))
    }

    /// Where it is seen, and how far along on its way home.
    fn seen(&self, home: (f32, f32), now: Instant) -> Option<((f32, f32), f32)> {
        self.at?;
        if let Some(l) = self.leaving {
            return Some(self.on_the_way(l, home, now));
        }
        let (at, left) = (self.put(now)?, self.left(now));
        Some(((at.0 + self.off.1.0 * left, at.1 + self.off.1.1 * left), 0.0))
    }

    /// Where it has just been, from here back, and how long that is.
    fn tail(&self, home: (f32, f32), now: Instant) -> (Vec<(f32, f32)>, f32) {
        const STEPS: u32 = 18;
        let (mut out, mut long, most): (Vec<(f32, f32)>, f32, f32) = (vec![], 0.0, LONGEST * self.high * self.k);
        for i in 0..=STEPS {
            let Some((mut p, _)) = self.seen(home, now - REACHES * i / STEPS) else { break };
            if let Some(&last) = out.last() {
                let (dx, dy) = (p.0 - last.0, p.1 - last.1);
                let (step, room) = (dx.hypot(dy), most - long);
                if step > room {
                    p = (last.0 + dx * room / step, last.1 + dy * room / step);
                }
                long += step.min(room);
            }
            out.push(p);
            if long >= most {
                break;
            }
        }
        (out, long)
    }

    fn moves(&self, now: Instant) -> bool {
        let lately = |t: Instant, d: Duration| now.saturating_duration_since(t) < d;
        let moves = || self.leaving.is_some() || self.tapped.is_some() || self.dot.to > 0.0 || self.dot.moves(now) || lately(self.off.0, Duration::from_secs_f32(self.off.3));
        self.at.is_some() && if self.writes(now) { self.glass.shown } else { moves() || self.way.back().is_some_and(|p| lately(p.0, LATE + REACHES)) }
    }

    fn leave(&mut self, home: (f32, f32), now: Instant) {
        // while it writes it stays, and goes some time after it is back
        if self.leaving.is_none() && self.lent.is_none() && let Some((at, _)) = self.seen(home, now) {
            self.leaving = Some((now, at));
        }
    }

    /// Show it where it is now. `k`: the scaling of the ball. True: it has arrived there.
    fn draw(&mut self, k: f32, home: (f32, f32), now: Instant) -> bool {
        if self.leaving.is_none() && !self.stays && self.at.is_some() && now.saturating_duration_since(self.busy) > self.rest {
            self.leave(home, now);
        }
        if self.writes(now) {
            self.glass.hide();
            (self.plain, self.tapped) = (None, None);
            return false;
        }
        let Some((at, t)) = self.seen(home, now) else { return false };
        if t >= 1.0 {
            self.glass.hide();
            (self.at, self.leaving, self.tapped, self.plain) = (None, None, None, None);
            self.way.clear();
            self.dot.jump(0.0);
            return true;
        }
        let tap = self.tapped.map(|t| now.saturating_duration_since(t).as_secs_f32() / TAP).filter(|t| *t < 1.0);
        if tap.is_none() {
            self.tapped = None;
        }
        // the quicker it moves the more of a dot it is
        let (tail, long) = self.tail(home, now);
        let much = ((long / self.k - 24.0) / 66.0).clamp(0.0, 1.0);
        if much > self.dot.to {
            self.dot.turn(much, GATHERS, now);
        } else if long / self.k < 8.0 && self.dot.to > 0.0 && self.lent.is_none() {
            self.dot.turn(0.0, OPENS, now);
        }
        let round = self.dot.at(now);
        if tap.is_none() && t == 0.0 && round == 0.0 && self.plain == Some(at) && self.glass.shown {
            return false;
        }
        // on its way home it grows into the size it has in the ball, and coming out of it the other way round
        let line = (LINE * self.high * self.k).max(1.1);
        let own = self.high * self.k - 2.0 * line;
        let there = t + self.off.2 * if t > 0.0 { 0.0 } else { self.left(now) };
        let press = tap.map_or(1.0, |t| if t < 0.4 { 0.9 } else { 1.0 });
        let h = (own + (IN_BALL * k - own) * there) * press;
        let mid = (at.0 + MIDDLE * h * (1.0 - round), at.1 + MIDDLE * h * (1.0 - round));
        let corners: Vec<_> = RAYS.iter().enumerate().map(|(i, r)| {
            let (r, (sin, cos)) = ((r + (DOT - r) * round) * h, (i as f32 * 5.0).to_radians().sin_cos());
            (mid.0 + r * cos, mid.1 + r * sin)
        }).collect();
        // nothing of the stripe is seen before the pointer is nearly a dot
        let thick = DOT * h * ((round - 0.4) / 0.6).max(0.0);
        let mut gone = 0.0;
        let stripe: Vec<_> = tail.iter().enumerate().map(|(i, p)| {
            gone += if i == 0 { 0.0 } else { (p.0 - tail[i - 1].0).hypot(p.1 - tail[i - 1].1) };
            (*p, thick * (1.0 - gone / long.max(1e-3)))
        }).filter(|_| thick > 0.0 && long > 2.0).collect();
        let (around, wave) = (line + 1.5, tap.map(|t| 0.75 * h * (0.25 + 0.75 * curve(PLAIN, t))));
        let edge = corners.iter().map(|p| (*p, 0.0)).chain(stripe.iter().copied()).chain(wave.map(|r| (at, r))).fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |e, (p, r)| {
            let r = r + around;
            [e[0].min(p.0 - r), e[1].min(p.1 - r), e[2].max(p.0 + r), e[3].max(p.1 + r)]
        });
        let corner = (edge[0].floor(), edge[1].floor());
        let from = |p: (f32, f32)| (p.0 - corner.0, p.1 - corner.1);
        let mut p = Picture::new((edge[2] - corner.0).ceil() as usize, (edge[3] - corner.1).ceil() as usize);
        if let (Some(r), Some(t)) = (wave, tap) {
            let hot = from(at);
            p.fill([hot.0 - r, hot.1 - r, hot.0 + r, hot.1 + r], INK, 0.45 * (1.0 - t), |x, y| (x - hot.0).hypot(y - hot.1) - r);
        }
        let mut f = Field::new(p.w, p.h);
        f.shape(&corners.into_iter().map(from).collect::<Vec<_>>(), around);
        f.stripe(&stripe.into_iter().map(|(p, r)| (from(p), r)).collect::<Vec<_>>(), around);
        p.lay(&f, line, LIGHT, 1.0 - t);
        p.lay(&f, 0.0, INK, 1.0);
        if t > 0.0 && round < 1.0 {
            // the light on it comes back
            let (whole, tip) = (FRAME + 2.0 * ROOM, ROOM + TIP * FRAME);
            let (side, hot) = (whole / IN_BALL * h, from(at));
            p.stamp(&self.gloss, (hot.0 - tip / whole * side, hot.1 - tip / whole * side), side, t * t * (1.0 - round), None);
        }
        let _ = self.glass.show(&p, (corner.0 as i32, corner.1 as i32), 1.0);
        self.plain = (tap.is_none() && t == 0.0 && round == 0.0).then_some(at);
        false
    }
}

// ---- all of it together ----

enum Cmd {
    At(i32, i32),
    Lend(i32, i32),
    Back(i32, i32),
    Press,
    Stay,
    Leave,
    Told(Front),
    Engine(Engine),
    /// Size of the pointer, and after how long it goes home.
    Pointer(u32, Duration),
    Hint(String),
    Pressed(Press),
    /// What the user types needs so much room, the first letter is there, and what they have typed.
    Room(Room),
    Begun,
    Typed(Option<String>),
    Hide(bool),
    /// It comes from here on the desktop, so large: middle and side of its picture.
    From((f32, f32), f32),
    /// Compact quota readout shown on the pill.
    Quota(Option<BallQuota>),
    Quit,
}

/// The ball. It is there until `quit`.
#[derive(Clone)]
pub struct Ball(Sender<Cmd>);

impl Pointer for Ball {
    fn at(&self, x: i32, y: i32) {
        let _ = self.0.send(Cmd::At(x, y));
    }
    fn press(&self) {
        let _ = self.0.send(Cmd::Press);
    }
    fn lend(&self, x: i32, y: i32) {
        let _ = self.0.send(Cmd::Lend(x, y));
    }
    fn back(&self, x: i32, y: i32) {
        let _ = self.0.send(Cmd::Back(x, y));
    }
    fn stay(&self) {
        let _ = self.0.send(Cmd::Stay);
    }
    fn leave(&self) {
        let _ = self.0.send(Cmd::Leave);
    }
    // it is told more than this by the face
    fn bar(&self, _: Option<Bar>) {}
}

impl Ball {
    /// `buttons`: where the hook finds out what can be pressed. `slot`: where the ball is at first. `wish` hears what the user wants.
    pub fn start(buttons: StopButton, slot: Slot, wish: impl Fn(Wish) + Send + 'static) -> Result<Self> {
        let ((tx, rx), (up_tx, up)) = (channel(), channel());
        let own = tx.clone();
        std::thread::spawn(move || match Stage::new(buttons, slot, own, Box::new(wish)) {
            Ok(s) => {
                let _ = up_tx.send(Ok(()));
                s.serve(rx)
            }
            Err(e) => drop(up_tx.send(Err(e))),
        });
        up.recv().context("小球的线程退出")??;
        Ok(Self(tx))
    }

    pub fn told(&self, f: Front) {
        let _ = self.0.send(Cmd::Told(f));
    }

    pub fn engine(&self, e: Engine) {
        let _ = self.0.send(Cmd::Engine(e));
    }

    pub fn pointer(&self, size: u32, rest: Duration) {
        let _ = self.0.send(Cmd::Pointer(size, rest));
    }

    /// How to begin, for a moment.
    pub fn hint(&self, text: &str) {
        let _ = self.0.send(Cmd::Hint(text.into()));
    }

    /// The hook has found out that the user means this.
    pub fn pressed(&self, p: Press) {
        let _ = self.0.send(Cmd::Pressed(p));
    }

    /// Only while nothing goes on; it comes out whenever somebody is listened to.
    pub fn hide(&self, yes: bool) {
        let _ = self.0.send(Cmd::Hide(yes));
    }

    /// Fly to the place at the top from a window that shows it large: middle and side of the picture there, in pixels.
    pub fn from(&self, mid: (f32, f32), side: f32) {
        let _ = self.0.send(Cmd::From(mid, side));
    }

    /// Update the compact quota/budget readout displayed on the floating ball.
    pub fn quota(&self, q: Option<BallQuota>) {
        let _ = self.0.send(Cmd::Quota(q));
    }

    pub fn quit(&self) {
        let _ = self.0.send(Cmd::Quit);
    }
}

/// The user has the ball in their hand.
struct Drag {
    /// Where the mouse was when it began, and how far (pixels) the ball was from its place.
    from: (i32, i32),
    off: (f32, f32),
    moved: bool,
    /// Where the mouse has been lately, the last one before that first.
    way: VecDeque<(Instant, (i32, i32))>,
    /// There is no hook that says when it is let go.
    alone: bool,
}

impl Drag {
    fn at(&mut self, hand: (i32, i32), now: Instant) {
        self.way.push_back((now, hand));
        while self.way.get(1).is_some_and(|w| now - w.0 >= LATELY) {
            self.way.pop_front();
        }
    }

    /// Pixels per second.
    fn speed(&self, now: Instant) -> (f32, f32) {
        let (Some((then, a)), Some((_, b))) = (self.way.front(), self.way.back()) else { return (0.0, 0.0) };
        let s = (now - *then).max(LATELY).as_secs_f32();
        ((b.0 - a.0) as f32 / s, (b.1 - a.1) as f32 / s)
    }
}

/// The question for a yes, beside our pointer: what Tab does now, and in a ring how long that is so.
struct Asking {
    until: Instant,
    /// When it came to be seen.
    since: Instant,
    k: f32,
    /// In units: all of it, and the key.
    size: (f32, f32),
    key: [f32; 4],
    words: Vec<(Picture, [f32; 2])>,
    /// So many seconds are left, as a picture.
    left: (u64, Option<Picture>),
}

struct Stage {
    own: Sender<Cmd>,
    wish: Box<dyn Fn(Wish)>,
    buttons: StopButton,
    d2: D2,
    glass: Glass,
    flight: Flight,
    beside: Glass,
    asking: Option<Asking>,
    state: State,
    /// What the taskbar leaves of the screen: x, y, width, height. And its scaling.
    screen: [i32; 4],
    k: f32,
    slot: Slot,
    drag: Option<Drag>,
    /// How far (pixels) it is from its place, while it is dragged and on its way back.
    away: (Glide, Glide),
    /// Since when the mouse has been on another screen.
    elsewhere: Option<Instant>,
    pictures: Pictures,
    look: Option<Look>,
    layout: Layout,
    // what moves
    wide: Glide,
    high: Glide,
    top: Glide,
    /// How white the strip is, how grey the ball, how much of the words is to be seen.
    white: Glide,
    grey: Glide,
    ink: Glide,
    /// How much the ball breathes, and in how many seconds in or out.
    stir: Glide,
    breath: f32,
    out: bool,
    born: Instant,
    /// What was drawn last is what is to be seen as long as nothing changes.
    rests: bool,
    /// The strip as it was drawn last, and for what.
    strip: Option<([f32; 6], Picture, Vec<u8>)>,
    /// The words as pictures: text, note, and those on the buttons.
    drawn: Vec<(Picture, [f32; 2])>,
    typing: Option<TypeBox>,
    /// It has opened by itself, and nothing has been typed yet; and since when it could.
    offered: bool,
    turn: Option<Instant>,
    /// The mouse is on it, so the little cross is there; and how much of that is to be seen.
    over: bool,
    cross: Glide,
    /// When the strip got longer (or higher) under what is typed.
    wobbled: Option<(Instant, bool)>,
    /// The buttons were there before the words changed, so they do not come anew with them.
    steady: bool,
    /// On its way from a window: since when, from where, how large, and what is drawn meanwhile.
    comes: Option<(Instant, (f32, f32), f32, Picture)>,
}

impl Stage {
    fn new(buttons: StopButton, slot: Slot, own: Sender<Cmd>, wish: Box<dyn Fn(Wish)>) -> Result<Self> {
        let (screen, k) = at_home(cursor());
        let glide = || Glide { by: By::Thrown(0.0), ..Glide::new(0.0, GLIDES, PLAIN) };
        let state = State { face: Face::default(), engine: Engine::Off, note: None, hint: None, trouble: None, typing: None, typed: None, stopped: None, hidden: false, quota: None };
        let d2 = D2::new()?;
        let layout = layout(&Look::ball(Pose::Rest), &d2, k);
        Ok(Self {
            own,
            wish,
            buttons,
            d2,
            glass: Glass::new("sayhand ball")?,
            flight: Flight::new(18.0, Duration::from_secs(4))?,
            beside: Glass::new("sayhand question")?,
            asking: None,
            state,
            screen,
            k,
            slot,
            drag: None,
            away: (glide(), glide()),
            elsewhere: None,
            pictures: Pictures::new(k)?,
            look: None,
            layout,
            wide: Glide::swinging(HIGH),
            high: Glide::swinging(HIGH),
            top: Glide::new(-HIGH - 8.0, 0.42, SPRING),
            white: Glide::new(0.0, 0.24, PLAIN),
            grey: Glide::new(0.0, 0.3, PLAIN),
            ink: Glide::new(0.0, 0.3, PLAIN),
            stir: Glide::new(0.0, 0.3, PLAIN),
            breath: 0.8,
            out: false,
            born: Instant::now(),
            rests: true,
            strip: None,
            drawn: vec![],
            typing: None,
            offered: false,
            turn: None,
            over: false,
            cross: Glide::swinging(0.0),
            wobbled: None,
            steady: false,
            comes: None,
        })
    }

    fn serve(mut self, rx: Receiver<Cmd>) {
        loop {
            let now = Instant::now();
            let (quick, lively) = (self.hurries(now), self.moves(now) || self.asking.is_some());
            // the last picture of a movement is drawn at once; breathing needs fewer pictures; without anything that moves it only looks now and then whether the mouse is on it
            let wait = if quick || !self.rests { Duration::ZERO } else if lively { Duration::from_millis(33) } else { self.state.next(now).unwrap_or(Duration::MAX).min(Duration::from_millis(if self.flight.out() || self.glass.takes { 60 } else if self.glass.shown { 80 } else { 250 })) };
            let mut next = match rx.recv_timeout(wait) {
                Ok(c) => Some(c),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            while let Some(c) = next {
                if matches!(c, Cmd::Quit) {
                    return;
                }
                self.on(c);
                next = rx.try_recv().ok();
            }
            #[cfg(windows)]
            {
                let mut m = MSG::default();
                while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&m) };
                }
            }
            if let Some((x, y, right)) = self.glass.take_pressed() {
                match self.buttons.at(x, y) {
                    Some(Press::Ball) if !right => self.grab(true),
                    Some(p) => self.on(Cmd::Pressed(if right { Press::Menu } else { p })),
                    // only its shadow is there
                    None if !right => self.stop_typing(),
                    None => {}
                }
            }
            self.follow();
            self.offer();
            self.settle();
            self.hover();
            self.draw();
            self.asks();
            if quick {
                // one picture for each the screen shows
                #[cfg(windows)]
                if unsafe { DwmFlush() }.is_err() {
                    std::thread::sleep(Duration::from_millis(16));
                }
                #[cfg(not(windows))]
                std::thread::sleep(Duration::from_millis(16));
            }
        }
    }

    /// Something is on its way from one place to another.
    fn hurries(&self, now: Instant) -> bool {
        [&self.wide, &self.high, &self.top, &self.white, &self.grey, &self.ink, &self.stir, &self.cross, &self.away.0, &self.away.1].iter().any(|g| g.moves(now)) || self.flight.moves(now)
            || self.drag.is_some()
            || self.comes.is_some()
            || self.wobble(now) != (0.0, 0.0)
            || self.state.pushed(now).is_some()
            || self.state.start(now) > 0.0
    }

    fn moves(&self, now: Instant) -> bool {
        self.hurries(now) || self.look.as_ref().is_some_and(|l| matches!(l.pose, Pose::Hear | Pose::Think))
    }

    fn on(&mut self, c: Cmd) {
        let now = Instant::now();
        match c {
            Cmd::At(x, y) => {
                self.flight.sized(self.flight.high, scaling((x, y)));
                self.flight.go(x, y, self.home(now));
            }
            Cmd::Lend(x, y) => {
                self.flight.sized(self.flight.high, scaling((x, y)));
                self.flight.lend(x, y, self.home(now));
            }
            Cmd::Back(x, y) => self.flight.back(x, y),
            Cmd::Press => (self.flight.busy, self.flight.tapped) = (now, Some(now)),
            Cmd::Stay => {
                self.flight.stays = true;
                // it turns round
                if self.flight.leaving.is_some() && let Some((x, y)) = self.flight.at {
                    self.flight.go(x, y, self.home(now));
                }
            }
            Cmd::Leave => {
                self.flight.stays = false;
                self.flight.leave(self.home(now), now);
            }
            Cmd::Told(f) => {
                // whoever says something about itself is there
                if matches!(f, Front::Face(_)) && self.state.engine == Engine::Starting {
                    self.state.engine = Engine::On;
                }
                self.state.told(f);
            }
            Cmd::Engine(e) => {
                if e != Engine::On {
                    // nobody will say any more that it was let go
                    self.let_go();
                    self.state.face = Face::default();
                    self.flight.stays = false;
                    self.flight.leave(self.home(now), now);
                }
                self.state.engine = e;
            }
            Cmd::Pointer(size, rest) => {
                self.flight.rest = rest;
                self.flight.sized(size as f32, self.flight.k);
            }
            Cmd::Hint(text) => self.state.hint = Some((text, now)),
            Cmd::Pressed(Press::Grab) => self.grab(false),
            Cmd::Pressed(Press::Drop) => self.let_go(),
            Cmd::Pressed(Press::Ball) => {
                // it may have been moved a little
                self.let_go();
                self.type_now();
            }
            Cmd::Pressed(Press::Field) => {
                if let Some(b) = &self.typing {
                    b.focus();
                }
            }
            Cmd::Pressed(Press::Stop) => {
                self.state.typed = None;
                self.stop_typing();
                self.state.stop(now);
                self.flight.stays = false;
                self.flight.leave(self.home(now), now);
            }
            Cmd::Hide(yes) => {
                self.state.hidden = yes;
                if yes {
                    self.state.stopped = None;
                }
            }
            Cmd::From(mid, side) => {
                let (screen, k) = at_home((mid.0 as i32, mid.1 as i32));
                self.move_to(screen, k);
                // as large as it is there, so that nobody sees a difference
                let read = |png: &[u8]| Picture::read(png, side.round() as usize);
                if let (Ok(mut p), Ok(pen)) = (read(include_bytes!("../assets/ball.png")), read(include_bytes!("../assets/pen.png"))) {
                    let side = p.w as f32;
                    p.stamp(&pen, (0.0, 0.0), side, 1.0, None);
                    // the ball is not in the middle of its picture
                    let off = ((ROOM + MID * FRAME) / (FRAME + 2.0 * ROOM) - 0.5) * side;
                    self.comes = Some((now, (mid.0 + off, mid.1 + off), side, p));
                }
            }
            // the one who works opens it
            Cmd::Pressed(Press::Mic) => self.stop_typing(),
            Cmd::Pressed(Press::Hide) if self.state.typing.is_some() => self.stop_typing(),
            Cmd::Pressed(p) => {
                let what = self.state.trouble.filter(|_| p == Press::Mend && self.state.engine == Engine::On);
                if what.is_some() {
                    self.state.trouble = None;
                }
                (self.wish)(what.map_or(Wish::Press(p), |x| Wish::Mend(x.0)));
            }
            Cmd::Room(r) => {
                if let Some(was) = self.state.typing.replace(r) {
                    self.wobbled = Some((now, r.wide != was.wide));
                } else {
                    self.state.typing = None;
                }
            }
            Cmd::Begun => {
                if std::mem::take(&mut self.offered) {
                    (self.wish)(Wish::Writes);
                }
            }
            Cmd::Typed(line) => {
                self.stop_typing();
                self.state.typed = line.is_some().then_some(!self.state.face.yours);
                if let Some(line) = line {
                    (self.wish)(Wish::Line(line));
                }
            }
            Cmd::Quota(q) => {
                self.state.quota = q;
            }
            Cmd::Quit => {}
        }
    }

    fn type_now(&mut self) {
        if self.state.typing.is_some() || self.state.engine != Engine::On {
            return;
        }
        let own = self.own.clone();
        let hint = if self.state.face.live && self.state.face.mic { t("说话或输入", "Talk or type") } else { t("输入", "Type") };
        let k = self.k;
        let sizes = sizes([self.screen[2], self.screen[3]], k);
        let short = WORDS + TYPED[0].0 + SIDE;
        let at = ((self.slot.left(self.screen, k, short) + WORDS * k) as i32, self.screen[1] + ((TOP + 12.0) * k) as i32);
        let said = move |s| {
            let _ = own.send(match s {
                Said::Room(r) => Cmd::Room(r),
                Said::Begun => Cmd::Begun,
                Said::Line(l) => Cmd::Typed(l),
            });
        };
        match type_box::open(at, sizes, hint, said) {
            Ok((b, room)) => (self.typing, self.state.typing) = (Some(b), Some(room)),
            Err(e) => self.state.told(Front::Note(format!("{e:#}"))),
        }
    }

    fn stop_typing(&mut self) {
        (self.typing, self.state.typing, self.offered) = (None, None, false);
    }

    /// Whoever types goes on typing: once what they wanted is over the box opens again by itself, with the focus. It goes as soon as there is work
    /// to do that did not come from there, for that needs the keyboard.
    fn offer(&mut self) {
        let (now, f) = (Instant::now(), &self.state.face);
        if self.offered && (f.hears || f.question.is_some() || !f.yours && f.bar.as_ref().is_some_and(|b| b.stop)) {
            return self.stop_typing();
        }
        if !(self.state.typed == Some(true) && f.yours && self.state.engine == Engine::On && self.state.typing.is_none() && self.drag.is_none() && self.comes.is_none()) {
            self.turn = None;
        } else if now - *self.turn.get_or_insert(now) >= YOUR_TURN {
            // once for each time they have typed
            (self.turn, self.state.typed) = (None, None);
            if type_box::may_come() {
                self.type_now();
                self.offered = self.typing.is_some();
            }
        }
    }

    /// Where the user's own mouse is, whatever the work does with the pointer.
    fn hand(&self) -> (i32, i32) {
        self.buttons.hand().filter(|_| self.state.engine == Engine::On).unwrap_or_else(cursor)
    }

    /// The button went down on the ball.
    fn grab(&mut self, alone: bool) {
        let now = Instant::now();
        if self.state.typing.is_none() && self.comes.is_none() {
            let from = self.hand();
            self.drag = Some(Drag { from, off: (self.away.0.at(now), self.away.1.at(now)), moved: false, way: [(now, from)].into(), alone });
        }
    }

    /// And up again: from where it is now the ball goes on to the place it was pulled or thrown to, on the screen the mouse is on.
    fn let_go(&mut self) {
        let (now, hand) = (Instant::now(), self.hand());
        let Some(mut d) = self.drag.take().filter(|d| d.moved) else { return };
        d.at(hand, now);
        let ((x, y), (w, _)) = self.place(now);
        let (speed, pull) = (d.speed(now), ((hand.0 - d.from.0) as f32, (hand.1 - d.from.1) as f32));
        let ((screen, k), was, flies) = (at_home(hand), self.screen, speed.0 * FLIES);
        self.move_to(screen, k);
        self.slot = if was == self.screen { self.slot.thrown(x - pull.0, pull, flies, was, self.k, w) } else { Slot::nearest(x + flies, self.screen, self.k, w) };
        let to = (self.slot.left(self.screen, self.k, w), self.screen[1] as f32 + self.top.at(now) * self.k);
        self.away.0.throw(x - to.0, 0.0, speed.0, now);
        self.away.1.throw(y - to.1, 0.0, speed.1, now);
        self.rests = false;
        self.touchable();
        (self.wish)(Wish::Place(self.slot));
    }

    /// The ball goes with the hand that holds it, and otherwise to the screen the user's mouse is on.
    fn follow(&mut self) {
        let (now, hand) = (Instant::now(), self.hand());
        if let Some(d) = &mut self.drag {
            let (dx, dy) = (hand.0 - d.from.0, hand.1 - d.from.1);
            d.at(hand, now);
            d.moved |= dx.abs().max(dy.abs()) > 4;
            if d.moved {
                self.away.0.jump(d.off.0 + dx as f32);
                self.away.1.jump(d.off.1 + dy as f32);
            }
            // whichever of the two it is for this user
            #[cfg(windows)]
            if d.alone && unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) >= 0 && GetAsyncKeyState(VK_RBUTTON.0 as i32) >= 0 } {
                self.let_go();
            }
            #[cfg(target_os = "macos")]
            if d.alone && !crate::macos::input::real_buttons_held(&[]) {
                self.let_go();
            }
            return;
        }
        let there = at_home(hand);
        if there == (self.screen, self.k) || self.state.typing.is_some() || self.comes.is_some() || self.flight.leaving.is_some() {
            self.elsewhere = None;
        } else if now - *self.elsewhere.get_or_insert(now) >= MOVES_OVER {
            self.elsewhere = None;
            let ([x, y, ..], [was_x, was_y, ..]) = (there.0, self.screen);
            self.move_to(there.0, there.1);
            if (x, y) != (was_x, was_y) {
                // it comes in from above there
                self.top.jump(-HIGH - 8.0);
            }
        }
    }

    /// Onto another display, or one that has changed.
    fn move_to(&mut self, screen: [i32; 4], k: f32) {
        if screen == self.screen && k == self.k {
            return;
        }
        self.stop_typing();
        if k != self.k {
            let Ok(p) = Pictures::new(k) else { return };
            (self.pictures, self.k) = (p, k);
        }
        self.screen = screen;
        (self.strip, self.look) = (None, None);
    }

    /// Where the corner of the strip is on the desktop now, and how large it is in units.
    fn place(&self, now: Instant) -> ((f32, f32), (f32, f32)) {
        let (w, h) = (self.wide.at(now).max(HIGH), self.high.at(now).max(HIGH));
        let (x, y) = (self.away.0.at(now).round(), self.away.1.at(now).round());
        ((self.slot.left(self.screen, self.k, w) + x, self.screen[1] as f32 + self.top.at(now) * self.k + y), (w, h))
    }

    /// How much the strip is squeezed from above and below, and from the sides.
    fn wobble(&self, now: Instant) -> (f32, f32) {
        let Some((since, longer)) = self.wobbled else { return (0.0, 0.0) };
        let t = now.saturating_duration_since(since).as_secs_f32() / WOBBLE;
        let d = if t < 1.0 { 1.5 * (std::f32::consts::TAU * t).sin() * (1.0 - t) } else { 0.0 };
        if longer { (d, 0.0) } else { (0.0, d) }
    }

    /// The little cross is there while the mouse is on the ball or on what stands beside it.
    fn hover(&mut self) {
        let may = self.look.is_some() && self.comes.is_none() && (self.state.typing.is_some() || self.state.idle());
        let p = cursor();
        let over = may && self.layout.areas(self.slot, self.screen, self.k, false, true).iter().any(|(_, [x0, y0, x1, y1])| (*x0..*x1).contains(&p.0) && (*y0..*y1).contains(&p.1));
        if over != std::mem::replace(&mut self.over, over) {
            self.cross.go(if over { 1.0 } else { 0.0 }, Instant::now());
            self.rests = false;
            self.touchable();
        }
    }

    /// Tell the hook where the buttons are.
    fn touchable(&self) {
        let Some(look) = &self.look else { return self.buttons.set_all(vec![]) };
        self.buttons.set_all(self.layout.areas(self.slot, self.screen, self.k, look.typing.is_some(), self.over));
    }

    /// Where the tip of the pointer is while it is in the ball.
    fn home(&self, now: Instant) -> (f32, f32) {
        let k = self.k;
        let x = self.slot.left(self.screen, k, self.wide.at(now)) + self.away.0.at(now);
        let y = self.screen[1] as f32 + self.top.at(now).max(-HIGH) * k + self.away.1.at(now);
        (x + (LEFT + TIP * FRAME) * k, y + ((HIGH / 2.0 - MID * FRAME) + TIP * FRAME) * k)
    }

    /// Find out what is to be seen now, and set in motion what is different.
    fn settle(&mut self) {
        let now = Instant::now();
        // it is not in two places
        let Some(look) = self.state.look(now).filter(|_| self.comes.is_none()) else {
            if self.look.take().is_some() {
                self.stop_typing();
                self.glass.hide();
                self.top.jump(-HIGH - 8.0);
                self.over = false;
                self.cross.jump(0.0);
                self.touchable();
            }
            return;
        };
        // the hook finds out what is pressed, but it is only there while the work is; and while the user types it leaves the strip alone, so
        // what is pressed beside the text would go through to the window behind
        self.glass.take_clicks(self.state.engine != Engine::On || look.typing.is_some());
        if self.look.as_ref() == Some(&look) {
            return;
        }
        let l = layout(&look, &self.d2, self.k);
        let same_words = self.look.is_some() && (&l.text, &l.note, &l.buttons) == (&self.layout.text, &self.layout.note, &self.layout.buttons);
        self.wide.go(l.w, now);
        self.high.go(l.h, now);
        self.top.go(l.top, now);
        self.white.go(if look.bare() { 0.0 } else { 1.0 }, now);
        self.grey.go(if look.pose == Pose::Off { 1.0 } else { 0.0 }, now);
        self.stir.go(if matches!(look.pose, Pose::Hear | Pose::Think) { 1.0 } else { 0.0 }, now);
        match look.pose {
            Pose::Hear => self.breath = 0.34,
            Pose::Think => self.breath = 0.8,
            _ => {}
        }
        if !same_words {
            self.drawn = self.write(&l).unwrap_or_default();
            self.ink.jump(0.0);
            self.ink.go(1.0, now);
        }
        let kinds = |l: &Layout| (l.mic.is_some(), l.buttons.iter().map(|b| b.0).collect::<Vec<_>>());
        self.steady = self.look.as_ref().is_some_and(|was| was.typing.is_some() == look.typing.is_some()) && kinds(&l) == kinds(&self.layout);
        (self.layout, self.look) = (l, Some(look));
        (self.strip, self.rests) = (None, false);
        self.touchable();
    }

    /// The words of this layout as pictures, and where they go in units.
    fn write(&mut self, l: &Layout) -> Result<Vec<(Picture, [f32; 2])>> {
        let (k, mut all) = (self.k, vec![]);
        let line = self.d2.text("字", FONT * k, 1e4).1 / k;
        if !l.text.is_empty() {
            all.push((words(&mut self.d2, &l.text, l.text_w + 1.0, line, INK, k, false, WHITE)?, [WORDS, (HIGH - line) / 2.0]));
        }
        if !l.note.is_empty() {
            let [x, y, w, h] = l.note_at;
            all.push((words(&mut self.d2, &l.note, w, h, if y < HIGH / 2.0 { INK } else { SUB }, k, false, WHITE)?, [x, y]));
        }
        for (p, [x, y, w, h], text) in l.buttons.iter().filter(|b| !b.2.is_empty()) {
            let (color, on) = if *p == Press::No { (INK, SOFT) } else { (WHITE, DARK) };
            all.push((words(&mut self.d2, text, w - 16.0, line, color, k, true, on)?, [x + 8.0, y + (h - line) / 2.0]));
        }
        Ok(all)
    }

    fn draw(&mut self) {
        let now = Instant::now();
        if self.arrive(now) {
            return;
        }
        let home = self.home(now);
        let back = self.flight.draw(self.k, home, now);
        let was = std::mem::replace(&mut self.out, self.flight.out());
        let (rested, moving) = (self.rests, self.moves(now));
        self.rests = !moving;
        let Some(look) = self.look.clone() else { return };
        if let (Some(b), Some(r)) = (&self.typing, &look.typing) {
            let (corner, size) = self.place(now);
            b.show(field(corner, size, *r, self.k));
        }
        if rested && !moving && !back && was == self.out {
            return;
        }
        let (p, at) = self.picture(&look, now);
        let _ = self.glass.show(&p, at, 1.0);
    }

    /// What the user is asked stands beside our pointer as well, for that is where they are looking.
    fn asks(&mut self) {
        let now = Instant::now();
        let Some(q) = self.state.face.question.clone().filter(|_| self.state.engine == Engine::On && self.comes.is_none()) else {
            if self.asking.take().is_some() {
                self.buttons.asks(None);
                self.beside.hide();
            }
            return;
        };
        let home = self.home(now);
        let out = self.flight.seen(home, now).filter(|_| self.flight.leaving.is_none()).map(|s| s.0);
        let k = if out.is_some() { self.flight.k } else { self.k };
        if self.asking.as_ref().is_none_or(|a| (a.until, a.k) != (q.until, k)) {
            let since = self.asking.take().filter(|a| a.until == q.until).map_or(now, |a| a.since);
            let Ok(a) = asking(&mut self.d2, &q.what, q.until, since, k) else { return };
            self.asking = Some(a);
            self.buttons.asks(Some(since));
        }
        let ((ball, high), (w, h)) = self.place(now);
        let Some(a) = &mut self.asking else { return };
        let left = q.until.saturating_duration_since(now);
        a.count(left, &mut self.d2);
        let size = (a.size.0 * k, a.size.1 * k);
        let (x, y) = match out {
            Some(tip) => beside(tip, 1.5 * self.flight.high * k, size, free_part((tip.0 as i32, tip.1 as i32)), k),
            None => {
                let edge = (self.screen[0] as f32 + GAP * k, (self.screen[0] + self.screen[2]) as f32 - GAP * k - size.0);
                ((ball + (w * k - size.0) / 2.0).min(edge.1).max(edge.0), high + (h + 10.0) * k)
            }
        };
        let come = ((now - a.since).as_secs_f32() / 0.16).min(1.0);
        let p = a.picture(left.as_secs_f32() / TO_CONFIRM.as_secs_f32());
        let _ = self.beside.show(&p, ((x - SHADOW * k).round() as i32, (y - SHADOW * k).round() as i32), come);
    }

    /// The ball on its way from a window to its place. False: it is there.
    fn arrive(&mut self, now: Instant) -> bool {
        let Some((since, from, side, p)) = &self.comes else { return false };
        let k = self.k;
        let t = now.saturating_duration_since(*since).as_secs_f32() / ARRIVES;
        let to = (self.slot.left(self.screen, k, HIGH) + (LEFT + MID * FRAME) * k, self.screen[1] as f32 + (TOP + HIGH / 2.0) * k);
        if t >= 1.0 {
            self.comes = None;
            // right where it has come to
            self.top.jump(TOP);
            self.wide.jump(HIGH);
            return false;
        }
        let e = curve([0.5, 0.0, 0.16, 1.0], t);
        let size = side + ((FRAME + 2.0 * ROOM) * k - side) * e;
        // the middle of the ball is not that of its picture
        let mid = (ROOM + MID * FRAME) / (FRAME + 2.0 * ROOM) * size;
        let at = (from.0 + (to.0 - from.0) * e - mid, from.1 + (to.1 - from.1) * e - mid);
        let corner = (at.0.floor(), at.1.floor());
        let mut out = Picture::new(size.ceil() as usize + 2, size.ceil() as usize + 2);
        out.stamp(p, (at.0 - corner.0, at.1 - corner.1), size, 1.0, None);
        let _ = self.glass.show(&out, (corner.0 as i32, corner.1 as i32), 1.0);
        true
    }

    /// The strip with everything on it, and where its corner goes on the desktop.
    fn picture(&mut self, look: &Look, now: Instant) -> (Picture, (i32, i32)) {
        let k = self.k;
        let ((left, high), (w, h)) = self.place(now);
        let (white, grey, ink) = (self.white.at(now).clamp(0.0, 1.0), self.grey.at(now).clamp(0.0, 1.0), self.ink.at(now).clamp(0.0, 1.0));
        // the window is a little larger than the strip, for the shadow; its corner is on a whole pixel
        let corner = ((left - SHADOW * k).floor(), (high - TOP * k).floor());
        let size = (((w + 2.0 * SHADOW) * k).ceil() as usize + 1, ((h + TOP + SHADOW) * k).ceil() as usize + 1);
        let (x, y) = (left - corner.0, high - corner.1);
        let key = [size.0 as f32, size.1 as f32, x, y, w * k, white];
        let (flat, thin) = self.wobble(now);
        if self.strip.as_ref().is_none_or(|s| s.0 != key || self.high.moves(now) || self.wobbled.is_some()) {
            let (p, mask) = strip(size.0, size.1, [x + thin * k, y + flat * k, (w - 2.0 * thin) * k, (h - 2.0 * flat) * k], k, white);
            self.strip = Some((key, p, mask));
        }
        let (_, base, mask) = self.strip.as_ref().expect("made above");
        let mut p = base.clone();
        // what is at the right end moves along with it
        let shift = w - self.layout.w;
        let there = if self.steady { white } else { white * ink };
        for (press, [bx, by, bw, bh], text) in &self.layout.buttons {
            let (bx, by, bw, bh) = (x + (bx + shift) * k, y + by * k, bw * k, bh * k);
            if text.is_empty() {
                let (cx, cy) = (bx + bw / 2.0, by + bh / 2.0);
                // it goes in when it is pressed, and turns dark
                let pushed = self.state.pushed(now);
                let (r, s) = if pushed.is_some() { (10.5 * k, 3.6 * k) } else { (12.0 * k, 4.0 * k) };
                if let Some(t) = pushed {
                    let wave = (12.0 + 8.0 * curve(PLAIN, t)) * k;
                    p.fill([cx - wave - k, cy - wave - k, cx + wave + k, cy + wave + k], INK, 0.4 * (1.0 - t), |x, y| ((x - cx).hypot(y - cy) - wave).abs() - 0.8 * k);
                }
                p.round([cx - r, cy - r, 2.0 * r, 2.0 * r], r, if pushed.is_some() { DARK } else { SOFT }, there);
                p.round([cx - s, cy - s, 2.0 * s, 2.0 * s], 1.6 * k, if pushed.is_some() { WHITE } else { INK }, there);
            } else {
                p.round([bx, by, bw, bh], bh / 2.0, if *press == Press::No { SOFT } else { DARK }, white * ink);
            }
        }
        if let Some([mx, my, side, _]) = self.layout.mic {
            let mid = (x + (mx + shift + side / 2.0) * k, y + (my + h - self.layout.h + side / 2.0) * k);
            let r = side / 2.0 * k;
            p.round([mid.0 - r, mid.1 - r, 2.0 * r, 2.0 * r], r, SOFT, there);
            sign(&mut p, mid, side / 33.0 * k, INK, there);
        }
        let fixed = self.layout.buttons.iter().filter(|b| !b.2.is_empty()).count();
        let from = self.drawn.len().saturating_sub(fixed);
        for (i, (t, [tx, ty])) in self.drawn.iter().enumerate() {
            let tx = if i >= from { tx + shift } else { *tx };
            p.stamp(t, ((x + tx * k).round(), (y + ty * k).round()), t.w as f32, ink, Some(mask));
        }
        // the ball breathes while it listens, and while it thinks with the pointer in it
        let stir = if self.out && look.pose == Pose::Think { 0.0 } else { self.stir.at(now) };
        let size = 1.0 + 0.035 * stir * (std::f32::consts::PI * (now - self.born).as_secs_f32() / self.breath).sin() - 0.09 * self.state.start(now);
        let side = self.pictures.ball.w as f32;
        let mid = (x + (LEFT + MID * FRAME) * k, y + HIGH / 2.0 * k);
        let mut at = (mid.0 - (ROOM + MID * FRAME) * k * size, mid.1 - (ROOM + MID * FRAME) * k * size);
        if size == 1.0 {
            at = (at.0.round(), at.1.round());
        }
        let pics = &self.pictures;
        p.stamp(&pics.ball, at, side * size, 1.0, None);
        if self.out && look.pose == Pose::Think {
            // light goes through it while the pointer is away at work
            p.stamp(&pics.light, at, side * size, 0.5 - 0.5 * (std::f32::consts::TAU * (now - self.born).as_secs_f32() / 1.7).cos(), None);
        }
        p.stamp(&pics.ball_off, at, side * size, grey, None);
        if !self.out {
            p.stamp(&pics.pen, at, side * size, 1.0, None);
            p.stamp(&pics.pen_off, at, side * size, grey, None);
        }
        let cross = self.cross.at(now);
        if cross > 0.01 {
            let (cx, cy) = (x + (self.layout.cross.0 + shift) * k, y + self.layout.cross.1 * k);
            let (alpha, s) = (cross.clamp(0.0, 1.0), (0.5 + 0.5 * cross) * k);
            let disc = |p: &mut Picture, r: f32, color, alpha, down: f32| p.round([cx - r, cy - r + down, 2.0 * r, 2.0 * r], r, color, alpha);
            disc(&mut p, CROSS / 2.0 * s + 2.5 * k, SHADE, 0.1 * alpha, 1.2 * k);
            disc(&mut p, CROSS / 2.0 * s + 1.5 * k, WHITE, alpha, 0.0);
            disc(&mut p, CROSS / 2.0 * s, SLATE, alpha, 0.0);
            let d = 3.0 * s;
            p.line((cx - d, cy - d), (cx + d, cy + d), 1.6 * s, WHITE, alpha);
            p.line((cx + d, cy - d), (cx - d, cy + d), 1.6 * s, WHITE, alpha);
        }
        (p, (corner.0 as i32, corner.1 as i32))
    }
}

/// The parts of the ring, in units: its middle, its radius and how thick it is.
const RING: (f32, f32, f32) = (24.0, 12.5, 2.4);
const ASK_HIGH: f32 = 40.0;

/// The words around the key: on one line, unless it takes many to say what is to be done. None of them is ever left out.
fn asking(d2: &mut D2, what: &str, until: Instant, since: Instant, k: f32) -> Result<Asking> {
    let (before, after) = (t("按", "Press"), t("确认", "to confirm: "));
    let wide = |d2: &D2, s: &str| d2.text(s, FONT * k, 1e4).0 / k;
    let line = d2.text("字", FONT * k, 1e4).1 / k;
    let one = format!("{after}{what}");
    let (short, y) = (wide(d2, &one) <= NOTE_WIDE, (ASK_HIGH - line) / 2.0);
    let first = if short { one.as_str() } else { after.trim_end_matches([':', ' ']) };
    let x = 2.0 * RING.0;
    let (bw, kw, fw) = (wide(d2, before), wide(d2, "Tab") + 14.0, wide(d2, first));
    let key = [x + bw + 6.0, (ASK_HIGH - 24.0) / 2.0, kw, 24.0];
    let mut all = vec![
        (words(d2, before, bw + 1.0, line, INK, k, false, WHITE)?, [x, y]),
        (words(d2, "Tab", kw - 8.0, line, INK, k, true, SOFT)?, [key[0] + 4.0, y]),
        (words(d2, first, fw + 1.0, line, INK, k, false, WHITE)?, [key[0] + kw + 6.0, y]),
    ];
    let mut size = (key[0] + kw + 6.0 + fw + 18.0, ASK_HIGH);
    if !short {
        let (w, h) = d2.text(what, FONT * k, NOTE_WIDE * k);
        let (w, h) = (w / k, h / k);
        all.push((words(d2, what, w + 1.0, h, INK, k, false, WHITE)?, [x, ASK_HIGH - 4.0]));
        size = (size.0.max(x + w + 18.0), ASK_HIGH - 4.0 + h + 11.0);
    }
    Ok(Asking { until, since, k, size, key, words: all, left: (u64::MAX, None) })
}

impl Asking {
    /// The seconds that are left, written anew only when they are others. Nothing once the time is over and somebody is still heard out.
    fn count(&mut self, left: Duration, d2: &mut D2) {
        let s = left.as_secs_f32().ceil() as u64;
        if s != self.left.0 {
            self.left = (s, (s > 0).then(|| words(d2, &s.to_string(), 24.0, d2.text("1", FONT * 0.86 * self.k, 1e4).1 / self.k, INK, 0.86 * self.k, true, WHITE).ok()).flatten());
        }
    }

    /// `left`: how much of the ring is still there, 1 to 0. It goes the way the hands of a clock do.
    fn picture(&self, left: f32) -> Picture {
        let (k, s) = (self.k, SHADOW * self.k);
        let (w, h) = (self.size.0 * k, self.size.1 * k);
        let (mut p, mask) = strip((w + 2.0 * s).ceil() as usize, (h + 2.0 * s).ceil() as usize, [s, s, w, h], k, 1.0);
        let ((mx, my), r, half) = ((s + RING.0 * k, s + ASK_HIGH / 2.0 * k), RING.1 * k, RING.2 / 2.0 * k);
        let area = [mx - r - half - 1.0, my - r - half - 1.0, mx + r + half + 1.0, my + r + half + 1.0];
        let ring = |x: f32, y: f32| ((x - mx).hypot(y - my) - r).abs() - half;
        p.fill(area, SOFT, 1.0, ring);
        let gone = (1.0 - left.clamp(0.0, 1.0)) * std::f32::consts::TAU;
        p.fill(area, SHINE, 1.0, |x, y| {
            let turn = (x - mx).atan2(my - y).rem_euclid(std::f32::consts::TAU);
            // how far along the ring it is to where that begins
            ring(x, y).max((gone - turn) * r)
        });
        if let Some(n) = &self.left.1 {
            p.stamp(n, ((mx - n.w as f32 / 2.0).round(), (my - n.h as f32 / 2.0).round()), n.w as f32, 1.0, None);
        }
        let [x, y, kw, kh] = self.key.map(|v| v * k);
        p.round([s + x, s + y, kw, kh], 6.0 * k, SOFT, 1.0);
        for (t, [x, y]) in &self.words {
            p.stamp(t, ((s + x * k).round(), (s + y * k).round()), t.w as f32, 1.0, Some(&mask));
        }
        p
    }
}

/// Where something of this size goes beside our pointer, all in pixels: at its right, or at its left where there is no room; never over it, nor
/// beyond the screen. `side`: how large the pointer is.
fn beside(tip: (f32, f32), side: f32, (w, h): (f32, f32), screen: [i32; 4], k: f32) -> (f32, f32) {
    let ([x0, y0, sw, sh], gap) = (screen.map(|v| v as f32), 8.0 * k);
    let (x1, y1) = (x0 + sw - gap, y0 + sh - gap);
    let level = (tip.1 + side / 2.0 - h / 2.0).min(y1 - h).max(y0 + gap);
    if tip.0 + side + w <= x1 {
        (tip.0 + side, level)
    } else if tip.0 - gap - w >= x0 + gap {
        (tip.0 - gap - w, level)
    } else {
        // as wide as the screen is: below it, or above
        let low = tip.1 + side + gap;
        ((tip.0 - w / 2.0).min(x1 - w).max(x0 + gap), if low + h <= y1 { low } else { (tip.1 - gap - h).max(y0 + gap) })
    }
}

#[cfg(windows)]
fn cursor() -> (i32, i32) {
    let mut p = POINT::default();
    let _ = unsafe { GetCursorPos(&mut p) };
    (p.x, p.y)
}

#[cfg(target_os = "macos")]
fn cursor() -> (i32, i32) {
    crate::macos::input::real_pointer().0
}

/// The part of the screen with this point on it where the ball may be, and its scaling.
fn at_home(at: (i32, i32)) -> ([i32; 4], f32) {
    (free_part(at), grows(scaling(at)))
}

/// How large the ball is on a screen with this scaling. What is easy to see at 100 % need not become twice as large at 200 %; only its words are
/// never smaller than those of Windows itself, 12 pixels at 100 %.
fn grows(scale: f32) -> f32 {
    (1.0 + 0.6 * (scale - 1.0)).max(12.0 / FONT * scale).min(scale)
}

/// A microphone, 11 units wide and 17 high.
fn sign(p: &mut Picture, (cx, cy): (f32, f32), k: f32, color: Rgb, alpha: f32) {
    let (half, line) = (3.0 * k, 0.7 * k);
    let head = [cx - half, cy - 8.0 * k, 2.0 * half, 10.0 * k];
    p.fill([head[0] - k, head[1] - k, head[0] + head[2] + k, head[1] + head[3] + k], color, alpha, |x, y| rounded(head, half, x, y).abs() - line);
    let (r, y) = (5.5 * k, cy - 0.5 * k);
    p.fill([cx - r - k, y - k, cx + r + k, y + r + k], color, alpha, |px, py| ((px - cx).hypot(py - y) - r).abs().max(y - py) - line);
    p.line((cx, y + r), (cx, y + r + 3.0 * k), 2.0 * line, color, alpha);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every character as wide as the letters are high.
    struct Even;

    impl Measure for Even {
        fn text(&self, text: &str, font: f32, max_w: f32) -> (f32, f32) {
            let w = text.chars().count() as f32 * font;
            (w.min(max_w), (w / max_w).ceil().max(1.0) * font * 1.6)
        }
    }

    fn state(face: Face) -> State {
        State { face, engine: Engine::On, note: None, hint: None, trouble: None, typing: None, typed: None, stopped: None, hidden: false, quota: None }
    }

    fn bar(text: &str, stop: bool, moves: bool) -> Option<Bar> {
        Some(Bar { text: text.into(), stop, moves, screen: [0, 0, 1920, 1080], scale: 1.0 })
    }

    fn asked(what: &str) -> Option<crate::ui::Question> {
        Some(crate::ui::Question { what: what.into(), until: Instant::now() + TO_CONFIRM })
    }

    fn look(face: Face) -> Look {
        state(face).look(Instant::now()).unwrap()
    }

    #[test]
    fn each_state_has_its_look() {
        let live = Face { live: true, open: true, up: true, mic: true, ..Default::default() };
        assert_eq!(look(live.clone()), Look::words("聆听中", Right::Stop, Pose::Rest), "and no button for the microphone");
        assert_eq!(look(Face { hears: true, ..live.clone() }).pose, Pose::Hear);
        assert!(look(Face { up: false, mic: false, ..live.clone() }).bare(), "still connecting");
        assert_eq!(look(Face { open: false, up: false, mic: false, ..live.clone() }), Look::ball(Pose::Off), "switched off");
        let l = look(Face { open: true, up: true, ..Default::default() });
        assert!(l.bare() && l.pose == Pose::Rest, "with a key to talk there is only the ball");
        let l = look(Face { open: true, up: true, hears: true, mic: true, ..Default::default() });
        assert_eq!((l.text.as_str(), &l.right, l.pose), ("聆听中", &Right::Stop, Pose::Hear), "until the key is held");
        let types = |face: Face| State { typing: Some(Room { wide: 112, rows: 1, row: 19 }), ..state(face) }.look(Instant::now()).unwrap().mic;
        assert!(types(Face { mic: false, ..live.clone() }) && !types(live.clone()), "while they type the microphone can be opened, if it is not open");
        assert!(!types(Face { typed_only: true, open: true, up: true, ..Default::default() }), "and if there is somebody who writes down what is said");
        assert_eq!(look(Face::default()), Look::ball(Pose::Off), "and it is grey while that is paused");
        let l = look(Face { bar: bar("执行中", true, true), ..live.clone() });
        assert_eq!((l.text.as_str(), &l.right, l.pose), ("执行中", &Right::Stop, Pose::Think));
        let l = look(Face { bar: bar("比较显卡价格", true, false), ..live.clone() });
        assert!(l.text == "比较显卡价格" && l.pose == Pose::Rest && l.note.is_empty(), "while the user does something themselves the task stays, and nobody complains");
        assert_eq!(look(Face { bar: bar("正在转写", false, true), up: true, open: true, ..Default::default() }).text, "识别中");
        let l = look(Face { question: asked("发送给王明？"), bar: bar("执行中", true, false), ..live.clone() });
        assert_eq!((l.text.as_str(), l.right), ("发送给王明？", Right::Answer));
        assert_eq!(look(Face { lost: true, open: false, up: false, mic: false, ..live }).right, Right::Mend("连接".into()));
    }

    #[test]
    fn notes_go_away_by_themselves_and_the_end_of_a_task_says_nothing() {
        let now = Instant::now();
        let work = |face: Face| Face { bar: bar("整理照片", true, true), ..face };
        for (face, after) in [(Face { open: true, up: true, ..Default::default() }, Look::ball(Pose::Rest)), (Face { live: true, open: true, up: true, mic: true, ..Default::default() }, Look::words("聆听中", Right::Stop, Pose::Rest))] {
            let mut s = state(work(face.clone()));
            s.told(Front::Face(face));
            assert_eq!(s.look(now), Some(after));
        }
        let mut s = state(Face { open: true, up: true, ..Default::default() });
        s.told(Front::Note("麦克风已静音".into()));
        assert_eq!(s.look(now).unwrap().note, "麦克风已静音");
        assert!(s.next(now).is_some_and(|d| d <= NOTE_STAYS + Duration::from_millis(50)));
        assert!(s.look(now + NOTE_STAYS * 2).unwrap().bare());
        s.engine = Engine::Off;
        assert_eq!(s.look(now), None);
    }

    #[test]
    fn whoever_is_listened_to_sees_the_ball() {
        let now = Instant::now();
        let live = Face { live: true, open: true, up: true, mic: true, ..Default::default() };
        let mut s = State { hidden: true, ..state(live.clone()) };
        assert!(s.look(now).is_some_and(|l| l.text == "聆听中") && s.idle());
        s.told(Front::Face(Face { open: false, up: false, mic: false, ..live.clone() }));
        assert_eq!(s.look(Instant::now()), None, "it is gone as soon as nobody listens, and says nothing about it");
        s.told(Front::Face(Face { bar: bar("查资料", true, true), ..live }));
        assert!(s.look(now).is_some() && !s.idle(), "and there while something is done");
    }

    #[test]
    fn a_trouble_can_be_mended_and_goes_with_the_next_words() {
        use crate::config::Api;
        let now = Instant::now();
        let mut s = state(Face { open: true, up: true, ..Default::default() });
        s.told(Front::Trouble(Some(Trouble::Money(Api::DeepSeek))));
        let l = s.look(now).unwrap();
        assert_eq!((l.text.as_str(), l.right, l.pose), ("DeepSeek 余额不足", Right::Mend("充值".into()), Pose::Off));
        assert!(s.next(now).is_some());
        s.told(Front::Face(Face { open: true, up: true, hears: true, mic: true, ..Default::default() }));
        assert_eq!(s.look(now).unwrap().text, "聆听中");
        s.told(Front::Trouble(Some(Trouble::Budget)));
        assert_eq!(s.look(now).unwrap().right, Right::Nothing, "nothing to press");
        assert!(s.look(now + TROUBLE_STAYS * 2).unwrap().text != Trouble::Budget.text());
    }

    #[test]
    fn a_question_is_never_cut_off() {
        let long = "把这封有三个附件的邮件发送给王明、李雷和韩梅梅，并抄送给整个部门";
        let l = layout(&Look::words(long, Right::Answer, Pose::Rest), &Even, 1.0);
        assert_eq!((l.text.as_str(), l.note.as_str()), ("需要确认", long));
        assert!(l.h > HIGH && l.note_at[2] <= NOTE_WIDE + 1.0);
        let l = layout(&Look::words(long, Right::Stop, Pose::Rest), &Even, 1.0);
        assert!(l.text.ends_with('…') && l.text_w <= WIDE && l.note.is_empty());
    }

    #[test]
    fn buttons_are_where_they_are_drawn() {
        for k in [1.0, 1.5] {
            let screen = [1920, 0, 2560, 1440];
            let l = layout(&Look::words("发送？", Right::Answer, Pose::Rest), &Even, k);
            let b = StopButton::default();
            b.set_all(l.areas(Slot::Middle, screen, k, false, false));
            let (left, mid) = (1920.0 + (2560.0 - l.w * k) / 2.0, ((TOP + HIGH / 2.0) * k) as i32);
            let at = |u: f32| b.at((left + u * k) as i32, mid);
            assert_eq!(at(20.0), Some(Press::Ball));
            assert_eq!(at(l.w - 30.0), Some(Press::Yes));
            assert_eq!(at(l.w - 90.0), Some(Press::No));
            assert_eq!((at(-4.0), at(l.w + 4.0)), (None, None));
            assert_eq!(b.at((left + 20.0 * k) as i32, ((TOP + HIGH) * k) as i32 + 3), None, "what is below belongs to other programs");
        }
        // the little cross is at the upper right corner, above the button that stops everything
        let l = layout(&Look::words("聆听中", Right::Stop, Pose::Rest), &Even, 1.0);
        let areas = l.areas(Slot::Middle, [0, 0, 1920, 1080], 1.0, false, true);
        assert_eq!(areas.iter().map(|a| a.0).collect::<Vec<_>>(), [Press::Hide, Press::Stop, Press::Ball]);
        let corner = |a: &[(Press, [i32; 4])]| (a[0].1[2] - a.last().unwrap().1[2], a[0].1[1] - a.last().unwrap().1[1]);
        assert!(areas[1].1[2] == areas[2].1[2] && areas[0].1[0] < areas[1].1[2] && corner(&areas).0 > 0);
        let listens = corner(&areas);
        // where the user types lies inside the strip, and beside the microphone, however much they have typed
        for (wide, rows) in [(112, 1), (290, 1), (290, 5), (820, 40)] {
            let r = Room { wide, rows, row: 19 };
            let l = layout(&Look { typing: Some(r), mic: true, ..Look::ball(Pose::Rest) }, &Even, 1.0);
            // what they are told meanwhile is below that, and nothing else moves
            let told = layout(&Look { typing: Some(r), mic: true, note: "找到 3 个，都打开了。".into(), ..Look::ball(Pose::Rest) }, &Even, 1.0);
            let (at, end) = (told.mic.unwrap(), field((0.0, 0.0), (told.w, told.h), r, 1.0));
            assert!(at[1] == l.mic.unwrap()[1] && end == field((0.0, 0.0), (l.w, l.h), r, 1.0) && told.note_at[1] > end[3] as f32 && told.h > told.note_at[1] + told.note_at[3]);
            for slot in [Slot::Left, Slot::Middle, Slot::Right] {
                let screen = [-1920, 40, 1920, 1040];
                assert_eq!(corner(&l.areas(slot, screen, 1.0, true, true)), listens, "in the same place while they type");
                let areas = l.areas(slot, screen, 1.0, true, false);
                let f = field((slot.left(screen, 1.0, l.w), 40.0 + TOP), (l.w, l.h), r, 1.0);
                assert!(areas[0].0 == Press::Mic && f[2] <= areas[0].1[0]);
                assert!(areas[1].0 == Press::Field && f[0] > areas[1].1[0] && f[1] > areas[1].1[1] && f[3] < areas[1].1[3]);
                assert!(areas[1].1[0] >= -1920 + 16 && areas[1].1[2] <= -16 && areas[1].1[1] == 52, "all of it is on the screen, below a taskbar at the top");
                assert!((f[3] - f[1] - 19 * rows as i32).abs() <= 1, "every line is to be seen: {f:?}");
            }
        }
    }

    #[test]
    fn it_stays_at_the_left_in_the_middle_or_at_the_right() {
        let screen = [1920, 0, 2560, 1440];
        for (w, k) in [(HIGH, 1.0), (HIGH, 2.0), (260.0, 1.0)] {
            let left = |s: Slot| s.left(screen, k, w);
            assert_eq!((left(Slot::Left), left(Slot::Right) + w * k), (1920.0 + 16.0 * k, 4480.0 - 16.0 * k));
            assert_eq!(left(Slot::Middle) + w * k / 2.0, 3200.0);
            for s in [Slot::Left, Slot::Middle, Slot::Right] {
                assert!([-300.0, 0.0, 300.0].iter().all(|d| Slot::nearest(left(s) + d, screen, k, w) == s), "wherever it is let go it goes to the nearest");
            }
        }
        let (screen, w) = ([0, 0, 2560, 1440], HIGH);
        let ends = |s: Slot, pull: (f32, f32), speed: f32| s.thrown(s.left(screen, 1.0, w), pull, speed * FLIES, screen, 1.0, w);
        for (s, pull, speed, to) in [
            // a short pull is enough, in both directions and from every place
            (Slot::Middle, (-70.0, 10.0), 0.0, Slot::Left),
            (Slot::Middle, (70.0, 10.0), 0.0, Slot::Right),
            (Slot::Left, (70.0, 40.0), 0.0, Slot::Middle),
            (Slot::Right, (-70.0, 40.0), 0.0, Slot::Middle),
            // a shorter one if it is thrown
            (Slot::Middle, (-30.0, 0.0), -300.0, Slot::Left),
            (Slot::Middle, (-30.0, 0.0), 0.0, Slot::Middle),
            // far or hard enough it goes to the other end at once
            (Slot::Left, (2000.0, 100.0), 0.0, Slot::Right),
            (Slot::Left, (500.0, 0.0), 7000.0, Slot::Right),
            (Slot::Left, (900.0, 0.0), 0.0, Slot::Middle),
            // thrown back it stays, and there is nothing beyond the ends
            (Slot::Middle, (150.0, 0.0), -600.0, Slot::Middle),
            (Slot::Left, (-70.0, 0.0), -900.0, Slot::Left),
            // a click with a quick hand, and a pull downwards
            (Slot::Middle, (15.0, 3.0), 900.0, Slot::Middle),
            (Slot::Middle, (-90.0, 400.0), 0.0, Slot::Middle),
        ] {
            assert_eq!(ends(s, pull, speed), to, "{s:?} {pull:?} {speed}");
        }
        // caught on its way to the left end and pulled back there, or away from it
        assert_eq!([-70.0, 70.0].map(|x| Slot::Left.thrown(900.0, (x, 0.0), 0.0, screen, 1.0, w)), [Slot::Left, Slot::Middle]);
        for s in [Slot::Right, Slot::Left, Slot::Middle] {
            s.keep();
            assert_eq!(Slot::kept(), s, "also the next time");
        }
    }

    #[test]
    fn let_go_it_flies_on_as_quickly_as_the_hand_and_never_past_its_place() {
        let (now, ms) = (Instant::now(), Duration::from_millis);
        for (from, speed) in [(1000.0, -2000.0), (1000.0, 0.0), (1000.0, 1500.0), (100.0, -9000.0), (-1000.0, 3000.0), (0.5, -9000.0)] {
            let mut g = Glide { by: By::Thrown(0.0), ..Glide::new(0.0, GLIDES, PLAIN) };
            g.throw(from, 0.0, speed, now);
            let (at, begins) = (|t| g.at(now + ms(t)), (g.at(now + ms(1)) - from) / 0.001);
            let most: f32 = DRAWS * f32::abs(from);
            assert!(at(0) == from && (begins - speed.clamp(-most, most)).abs() < most * 0.03 + 30.0, "{from} {speed}: {begins}");
            assert!((0..900).all(|t| at(t) * from >= 0.0), "never past it");
            assert!(at(300).abs() < 0.12 * from.abs().max(speed.abs() / DRAWS) && at(799).abs() < 0.5 && at(800) == 0.0 && g.moves(now + ms(700)), "{} {}", at(300), at(799));
        }
        let mut d = Drag { from: (0, 0), off: (0.0, 0.0), moved: true, way: [(now, (0, 0))].into(), alone: false };
        (1..=50).for_each(|i| d.at((i * 4, -i * 2), now + ms(4 * i as u64)));
        assert!((d.speed(now + ms(200)).0 - 1000.0).abs() < 1.0 && (d.speed(now + ms(200)).1 + 500.0).abs() < 1.0 && d.way.len() < 20);
        (1..=20).for_each(|i| d.at((200, -100), now + ms(200 + 4 * i)));
        assert_eq!(d.speed(now + ms(280)), (0.0, 0.0), "it was held still before it was let go");
    }

    #[test]
    fn the_question_stands_beside_the_pointer_and_never_over_it() {
        let screen = [1920, 40, 2560, 1400];
        for k in [1.0, 2.0] {
            let (side, size) = (36.0 * k, (320.0 * k, 40.0 * k));
            for tip in [(3000.0, 700.0), (1921.0, 41.0), (4470.0, 60.0), (4470.0, 1438.0), (1925.0, 1439.0), (2300.0, 1439.0)] {
                let (x, y) = beside(tip, side, size, screen, k);
                assert!(x >= 1920.0 && x + size.0 <= 4480.0 && y >= 40.0 && y + size.1 <= 1440.0, "{tip:?} {x} {y}");
                assert!(x >= tip.0 + side || x + size.0 <= tip.0 || y >= tip.1 + side || y + size.1 <= tip.1, "{tip:?} {x} {y}");
            }
        }
        let (x, y) = beside((600.0, 500.0), 36.0, (900.0, 40.0), [0, 0, 1000, 800], 1.0);
        assert!(x >= 0.0 && x + 900.0 <= 1000.0 && y > 536.0);
    }

    #[test]
    fn the_ring_gets_shorter_and_every_word_is_there() {
        let (mut d2, now) = (D2::new().unwrap(), Instant::now());
        let a = asking(&mut d2, "清空回收站", now + TO_CONFIRM, now, 1.0).unwrap();
        assert!(a.size.1 == ASK_HIGH && a.words.len() == 3);
        let blue = |left: f32| a.picture(left).px.as_chunks::<4>().0.iter().filter(|c| **c == [SHINE.2, SHINE.1, SHINE.0, 255]).count() as f32;
        let all = blue(1.0);
        assert!(all > 80.0 && (blue(0.5) / all - 0.5).abs() < 0.1 && (blue(0.25) / all - 0.25).abs() < 0.1 && blue(0.0) == 0.0, "{all} {}", blue(0.5));
        let long = asking(&mut d2, &"把这封有三个附件的邮件发送给王明、李雷和韩梅梅，并抄送给整个部门".repeat(3), now + TO_CONFIRM, now, 1.5).unwrap();
        assert!(long.words.len() == 4 && long.size.1 > 3.0 * 19.0 && long.size.0 < 420.0, "{:?}", long.size);
    }

    #[test]
    fn it_grows_less_than_everything_else_but_can_always_be_read() {
        assert_eq!(grows(1.0), 1.0);
        for s in [1.25, 1.5, 1.75, 2.0, 2.5, 3.0] {
            assert!(grows(s) < s && grows(s) > grows(s - 0.25) && FONT * grows(s) >= 11.99 * s, "{s}: {}", grows(s));
        }
        assert!(HIGH * grows(2.0) < 76.0);
    }

    /// The whole way of it: the hand takes it along, and lets it go somewhere at the right.
    #[cfg(windows)]
    #[test]
    fn the_ball_goes_with_the_hand_and_then_to_its_place() {
        std::thread::spawn(|| {
            unsafe {
                use windows::Win32::System::StationsAndDesktops::*;
                let d = CreateDesktopW(w!("sayhand-ball-drag"), None, None, DESKTOP_CONTROL_FLAGS(0), GENERIC_ALL.0, None).unwrap();
                SetThreadDesktop(d).unwrap();
            }
            let ((tx, rx), buttons) = (channel(), StopButton::default());
            let mut s = Stage::new(buttons.clone(), Slot::Middle, channel().0, Box::new(move |w| drop(tx.send(w)))).unwrap();
            s.state.engine = Engine::On;
            s.settle();
            s.top.jump(TOP);
            let [x, y, w, _] = s.screen;
            let hand = |x, y| buttons.hand_at(Some((x, y)));
            let far = Duration::from_secs(9);
            let at = |s: &Stage, d| s.place(Instant::now() + d).0;
            let mid = at(&s, far);
            hand(x + w / 2, y + 30);
            s.on(Cmd::Pressed(Press::Grab));
            hand(x + w / 2 + 3, y + 30);
            s.follow();
            assert_eq!(at(&s, far), mid, "a hand is never quite still");
            hand(x + w - 200, y + 400);
            s.follow();
            let there = at(&s, far);
            assert_eq!((there.0 - mid.0, there.1 - mid.1), ((w - 200 - w / 2) as f32, 370.0));
            assert!(s.hurries(Instant::now()) && rx.try_recv().is_err());
            s.on(Cmd::Pressed(Press::Drop));
            assert_eq!(rx.try_recv(), Ok(Wish::Place(Slot::Right)));
            let now = at(&s, Duration::ZERO);
            assert!((now.0 - there.0).hypot(now.1 - there.1) < 60.0, "from where it was: {now:?} {there:?}");
            assert_eq!(at(&s, far), (Slot::Right.left(s.screen, s.k, HIGH), mid.1));
            let (right, high) = ((x + w) as f32 - (GAP + 20.0) * s.k, y as f32 + (TOP + 20.0) * s.k);
            assert_eq!(buttons.at(right as i32, high as i32), Some(Press::Ball));
            // a press without a movement leaves it where it is
            s.on(Cmd::Pressed(Press::Grab));
            s.follow();
            s.on(Cmd::Pressed(Press::Drop));
            assert!(s.slot == Slot::Right && s.drag.is_none() && rx.try_recv().is_err());
            // a short pull is enough, also when the hand stops before it lets go
            let from = (right as i32, high as i32);
            for (dx, to) in [(-20, Slot::Right), (-70, Slot::Middle), (-70, Slot::Left), (-70, Slot::Left)] {
                hand(from.0, from.1);
                s.on(Cmd::Pressed(Press::Grab));
                hand(from.0 + (dx as f32 * s.k) as i32, from.1);
                s.follow();
                std::thread::sleep(LATELY);
                s.follow();
                s.on(Cmd::Pressed(Press::Drop));
                assert_eq!((rx.try_recv(), at(&s, far).0), (Ok(Wish::Place(to)), to.left(s.screen, s.k, HIGH)));
                s.away.0.jump(0.0);
            }
        })
        .join()
        .unwrap();
    }

    #[test]
    fn curves_begin_and_end_where_they_should() {
        for c in [SPRING, EVEN, PLAIN] {
            assert!(curve(c, 0.0).abs() < 0.01 && (curve(c, 1.0) - 1.0).abs() < 0.01);
        }
        assert!((1..100).any(|i| curve(SPRING, i as f32 / 100.0) > 1.005), "it swings a little too far");
        assert!(swing(0.0).abs() < 0.001 && (swing(1.0) - 1.0).abs() < 0.001);
        let most = (1..100).map(|i| swing(i as f32 / 100.0)).fold(0.0, f32::max);
        assert!((1.08..1.25).contains(&most), "a spring: {most}");
        let mut g = Glide::new(44.0, 0.4, PLAIN);
        let now = Instant::now();
        assert!(!g.moves(now));
        g.go(200.0, now);
        assert!(g.moves(now) && g.at(now) < 45.0 && g.at(now + Duration::from_secs(1)) == 200.0);
    }

    #[test]
    fn the_strip_is_white_with_a_soft_shadow() {
        let (p, mask) = strip(200, 130, [40.0, 12.0, 120.0, 44.0], 1.0, 1.0);
        let px = |x: usize, y: usize| &p.px[(y * 200 + x) * 4..][..4];
        assert_eq!((px(100, 34), mask[34 * 200 + 100]), (&[255; 4][..], 255));
        let (near, far) = (px(100, 60)[3], px(100, 95)[3]);
        assert!((20..110).contains(&near) && far < near && px(3, 3)[3] < 8, "{near} {far}");
        assert!(strip(20, 20, [0.0, 0.0, 20.0, 20.0], 1.0, 0.0).0.px.iter().all(|v| *v == 0));
        // the same at both ends, also where a line is filled at once
        for y in 0..130 {
            assert!((0..100).all(|x| px(x, y) == px(199 - x, y)), "{y}");
        }
    }

    #[test]
    fn the_pictures_are_there_and_clean() {
        let p = Pictures::new(1.0).unwrap();
        for (name, p) in [("ball", &p.ball), ("light", &p.light), ("pen", &p.pen), ("ball off", &p.ball_off), ("pen off", &p.pen_off)] {
            assert!(p.px.as_chunks::<4>().0.iter().all(|c| c[..3].iter().all(|v| *v <= c[3])), "{name} is premultiplied");
            assert!(p.px.as_chunks::<4>().0.iter().any(|c| c[3] == 255), "{name}");
        }
        // the tip of the pointer in the ball is where it flies to
        let (side, tip) = (p.pen.w, ((ROOM + TIP * FRAME) as usize, (ROOM + TIP * FRAME) as usize));
        assert!(p.pen.px[((tip.1 + 3) * side + tip.0 + 3) * 4 + 3] > 200);
        assert!(p.pen.px[((tip.1 - 4) * side + tip.0 - 4) * 4 + 3] < 40);
    }

    /// Every state on a light and a dark desktop, to look at: target/ball-<scaling>.png
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn every_state_as_a_picture() {
        std::thread::spawn(|| {
            unsafe {
                use windows::Win32::System::StationsAndDesktops::*;
                let d = CreateDesktopW(w!("sayhand-ball-look"), None, None, DESKTOP_CONTROL_FLAGS(0), GENERIC_ALL.0, None).unwrap();
                SetThreadDesktop(d).unwrap();
            }
            let live = Face { live: true, open: true, up: true, mic: true, ..Default::default() };
            let held = Face { open: true, up: true, ..Default::default() };
            let faces = [
                ("listens", live.clone()),
                ("hears", Face { hears: true, ..live.clone() }),
                ("writes", Face { bar: bar("正在转写", false, true), ..held.clone() }),
                ("works", Face { bar: bar("执行中", true, true), ..live.clone() }),
                ("task", Face { bar: bar("查找决策模型排行榜", true, true), ..live.clone() }),
                ("taken over", Face { bar: bar("查找决策模型排行榜", true, false), ..live.clone() }),
                ("waits", Face { bar: bar("等待用户操作", true, false), ..live.clone() }),
                ("asks", Face { question: asked("清空回收站"), ..live.clone() }),
                ("asks at length", Face { question: asked("把这封有三个附件的邮件发送给王明、李雷和韩梅梅，并抄送给整个部门"), ..live.clone() }),
                ("lost", Face { open: false, up: false, lost: true, ..live.clone() }),
                ("off", Face { open: false, up: false, ..live.clone() }),
                ("with a key", held.clone()),
                ("paused with a key", Face::default()),
            ];
            for k in [1.0f32, 1.5, 2.0] {
                let mut s = Stage::new(StopButton::default(), Slot::Middle, channel().0, Box::new(|_| {})).unwrap();
                s.move_to([0, 0, (460.0 * k) as i32, (110.0 * k) as i32], k);
                let (cw, ch) = ((460.0 * k) as u32, (110.0 * k) as u32);
                let mut all = image::RgbImage::new(cw * 2, ch * (faces.len() as u32 + 7));
                let mut row = 0;
                let mut take = |s: &mut Stage| {
                    s.settle();
                    std::thread::sleep(Duration::from_millis(520));
                    s.settle();
                    let look = s.look.clone().unwrap();
                    let (p, at) = s.picture(&look, Instant::now());
                    for (column, back) in [[238.0, 241.0, 245.0], [34.0, 40.0, 52.0]].into_iter().enumerate() {
                        for y in 0..ch {
                            for x in 0..cw {
                                let (px, py) = (x as i32 - at.0, y as i32 - at.1);
                                let c = if px >= 0 && py >= 0 && px < p.w as i32 && py < p.h as i32 { p.px[(py as usize * p.w + px as usize) * 4..][..4].try_into().unwrap() } else { [0u8; 4] };
                                let rest = 1.0 - c[3] as f32 / 255.0;
                                let to = |i: usize, b: f32| (c[i] as f32 + b * rest).round().min(255.0) as u8;
                                all.put_pixel(column as u32 * cw + x, row * ch + y, image::Rgb([to(2, back[0]), to(1, back[1]), to(0, back[2])]));
                            }
                        }
                    }
                    row += 1;
                };
                for (_, face) in &faces {
                    s.on(Cmd::Engine(Engine::Starting));
                    s.on(Cmd::Told(Front::Face(face.clone())));
                    if face.bar.as_ref().is_some_and(|b| b.moves) {
                        s.on(Cmd::At(10, 100));
                    }
                    s.out = s.flight.out();
                    take(&mut s);
                    s.flight.at = None;
                    s.out = false;
                }
                s.on(Cmd::Told(Front::Face(live.clone())));
                s.on(Cmd::Told(Front::Note("找到 3 个排行榜，都打开了。".into())));
                take(&mut s);
                s.state.note = None;
                s.on(Cmd::Engine(Engine::Trouble { text: "未能启动".into(), button: "重试".into(), why: "未找到麦克风".into() }));
                take(&mut s);
                s.state.engine = Engine::On;
                s.over = true;
                s.cross.jump(1.0);
                s.state.face = live.clone();
                take(&mut s);
                s.state.face = Face { open: false, up: false, mic: false, ..live.clone() };
                s.state.typing = Some(Room { wide: (112.0 * k) as i32, rows: 1, row: (19.0 * k) as i32 });
                take(&mut s);
                s.state.typing = Some(Room { wide: (290.0 * k) as i32, rows: 2, row: (19.0 * k) as i32 });
                take(&mut s);
                s.state.typing = None;
                take(&mut s);
                s.state.trouble = Some((Trouble::Money(crate::config::Api::DeepSeek), Instant::now()));
                take(&mut s);
                all.save(format!("target/ball-{k}.png")).unwrap();
            }
        })
        .join()
        .unwrap();
    }

    pub enum Seen<'a> {
        Picture(&'a Picture, (i32, i32), f32),
        Gone,
    }

    /// What our windows show, for a film: no camera gets to see them. When, which window, where, how large, how much of it, and the pixels.
    type Shot = (Instant, isize, (i32, i32), (usize, usize), f32, Vec<u8>);
    static FILM: std::sync::Mutex<Option<Vec<Shot>>> = std::sync::Mutex::new(None);

    #[cfg(windows)]
    pub fn film(h: HWND, s: Seen) {
        if let Some(f) = FILM.lock().unwrap().as_mut() {
            f.push(match s {
                Seen::Picture(p, at, alpha) => (Instant::now(), h.0 as isize, at, (p.w, p.h), alpha, p.px.clone()),
                Seen::Gone => (Instant::now(), h.0 as isize, (0, 0), (0, 0), 0.0, vec![]),
            });
        }
    }

    /// The marks, in the same film.
    #[cfg(windows)]
    struct Camera(D2);

    #[cfg(windows)]
    impl Measure for Camera {
        fn text(&self, text: &str, font: f32, max_w: f32) -> (f32, f32) {
            self.0.text(text, font, max_w)
        }
        fn letters(&self, text: &str, font: f32, max_w: f32) -> std::rc::Rc<[(usize, f32)]> {
            self.0.letters(text, font, max_w)
        }
    }

    #[cfg(windows)]
    impl crate::annotate::Painter for Camera {
        fn show(&mut self, draws: &[crate::annotate::Draw], area: Option<crate::annotate::Rf>) -> Result<()> {
            let Some(area) = area.filter(|_| !draws.is_empty()) else {
                film(HWND::default(), Seen::Gone);
                return Ok(());
            };
            let l = self.0.layer(draws, area)?;
            film(HWND::default(), Seen::Picture(&Picture { w: l.w as usize, h: l.h as usize, px: l.px }, (l.x, l.y), 1.0));
            Ok(())
        }
    }

    /// The ball, the pointer, a question and an answer the way they are seen, written to target/film for whoever puts it together. It has to be
    /// started on a desktop of its own.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn a_film_of_it() {
        use crate::annotate::{Cmd as Mark, Look as Style, Place, Shape, Stay};
        let (buttons, ms) = (StopButton::default(), |n: u64| std::thread::sleep(Duration::from_millis(n)));
        let ball = Ball::start(buttons.clone(), Slot::Middle, |_| {}).unwrap();
        let mouse = crate::config::Mouse::default();
        ball.pointer(mouse.size, Duration::from_secs_f64(mouse.rest_s));
        ball.engine(Engine::Starting);
        let idle = Face { open: true, up: true, ..Default::default() };
        let works = Face { bar: bar("清理下载文件夹", true, true), ..idle.clone() };
        *FILM.lock().unwrap() = Some(vec![]);
        let t0 = Instant::now();
        ball.told(Front::Face(idle.clone()));
        ms(1000);
        let [x, y, w, h] = free_part((0, 0));
        let k = scaling((0, 0));
        // by hand to the left, to the right and back to the middle
        let mid = (x + w / 2, y + (30.0 * k) as i32);
        let ends = [(x + w / 5, y + h / 5), (x + w * 4 / 5, y + h / 4), (x + w * 11 / 20, y + h / 6)];
        let mut from = mid;
        for (n, to) in ends.into_iter().enumerate() {
            buttons.hand_at(Some(from));
            ball.pressed(Press::Grab);
            for i in 0..=40 {
                let t = curve(EVEN, i as f32 / 40.0);
                buttons.hand_at(Some((from.0 + ((to.0 - from.0) as f32 * t) as i32, from.1 + ((to.1 - from.1) as f32 * t) as i32)));
                ms(16);
            }
            ball.pressed(Press::Drop);
            buttons.hand_at(None);
            ms(1100);
            from = [(x + (50.0 * k) as i32, mid.1), (x + w - (50.0 * k) as i32, mid.1), mid][n];
        }
        // at work
        ball.told(Front::Face(works.clone()));
        ball.stay();
        ms(700);
        let mut at = (x + w / 2, y + h / 12);
        for to in [(x + w / 4, y + h * 2 / 5), (x + w * 7 / 10, y + h * 3 / 5), (x + w * 2 / 5, y + h * 3 / 4), (x + w * 11 / 20, y + h * 9 / 20)] {
            let (points, time) = crate::executor::path(at, to, mouse.fast_ms);
            let (begin, n) = (Instant::now(), points.len());
            for (i, p) in points.into_iter().enumerate() {
                ball.at(p.0, p.1);
                std::thread::sleep((begin + time * (i as u32 + 1) / n as u32).saturating_duration_since(Instant::now()));
            }
            ball.press();
            ms(650);
            at = to;
        }
        let q = Face { question: asked("清空回收站"), ..works.clone() };
        ball.told(Front::Face(q));
        ms(4200);
        ball.told(Front::Face(works));
        ms(500);
        // and an answer, with the pointer beside it
        let tip = crate::overlay::Tip::new(ball.clone(), Duration::from_secs_f64(mouse.rest_s));
        let ink = crate::annotate::Ink::start(|| Ok(Box::new(Camera(D2::new()?)) as Box<dyn crate::annotate::Painter>), |_| (), tip).unwrap();
        let text = "回收站已经清空，一共删掉 214 个文件，腾出 3.6 GB。\n下载文件夹里还剩 12 个安装包，最大的两个是：\n1. 显卡驱动，780 MB\n2. 剪辑软件，2.1 GB";
        let place = Place { bounds: [x as f32, y as f32, (x + w) as f32, (y + h) as f32], scale: k };
        let letters: Vec<char> = text.chars().collect();
        for n in (6..letters.len() + 6).step_by(6) {
            let now: String = letters.iter().take(n).collect();
            ink.post(Mark::Put { id: "a".into(), shape: Shape::Text(((x + w / 5) as f32, (y + h / 4) as f32)), text: now, more: n < letters.len(), look: Style::default(), stay: Stay::Keep, answer: true, with: None, place });
            ms(90);
        }
        // the next one, as soon as that is finished
        ms(150);
        ink.post(Mark::Put { id: "b".into(), shape: Shape::Text(((x + w * 3 / 10) as f32, (y + h * 3 / 5) as f32)), text: "还有两份文件打不开，名字记在清单的最后。".into(), more: false, look: Style::default(), stay: Stay::Keep, answer: true, with: None, place });
        ms(2000);
        ball.told(Front::Face(Face { yours: true, ..idle }));
        ball.leave();
        ms(2500);
        let shots = FILM.lock().unwrap().take().unwrap();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/film");
        std::fs::create_dir_all(&dir).unwrap();
        let (mut all, mut list) = (vec![], format!("{x} {y} {w} {h} {k}\n"));
        for (t, hwnd, at, size, alpha, px) in shots {
            list += &format!("{} {hwnd} {} {} {} {} {alpha} {}\n", (t - t0).as_micros(), at.0, at.1, size.0, size.1, all.len());
            all.extend(px);
        }
        std::fs::write(dir.join("list.txt"), list).unwrap();
        std::fs::write(dir.join("pixels.bin"), all).unwrap();
        ball.quit();
    }

    /// With real windows, so it has to be started on a desktop of its own; it does nothing on the one the user sees. There Windows refuses the
    /// focus, and takes two seconds each time.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn what_is_typed_beside_the_ball_arrives() {
        use windows::Win32::System::StationsAndDesktops::*;
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::*;
        let mut name = [0u16; 64];
        unsafe {
            let d = GetThreadDesktop(GetCurrentThreadId()).unwrap();
            GetUserObjectInformationW(HANDLE(d.0), UOI_NAME, Some(name.as_mut_ptr().cast()), 128, None).unwrap();
        }
        assert!(!String::from_utf16_lossy(&name).starts_with("Default"), "not where the user is");
        let (tx, rx) = channel();
        let ball = Ball::start(StopButton::default(), Slot::Middle, move |w| drop(tx.send(w))).unwrap();
        ball.engine(Engine::Starting);
        ball.told(Front::Face(Face { live: true, open: true, up: true, ..Default::default() }));
        let until = |f: &dyn Fn() -> Option<HWND>| {
            (0..100).find_map(|_| {
                std::thread::sleep(Duration::from_millis(50));
                f()
            })
        };
        let line = || unsafe { FindWindowExW(FindWindowW(w!("sayhand line"), None).ok(), None, w!("EDIT"), None) }.ok();
        let send = |e, m, c: usize| unsafe { PostMessageW(Some(e), m, WPARAM(c), LPARAM(1)) }.unwrap();
        for said in ["打开计算器", "OK, 123", "一", "二", "三"] {
            ball.pressed(Press::Ball);
            let e = until(&line).expect("the line opens");
            assert!(until(&|| crate::type_box::is_open().then(HWND::default)).is_some());
            for c in said.encode_utf16() {
                send(e, WM_CHAR, c as usize);
            }
            send(e, WM_KEYDOWN, 0x0D);
            assert!(matches!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), Wish::Line(l) if l == said));
            assert!(until(&|| line().map_or(Some(HWND::default()), |_| None)).is_some(), "and closes");
        }
        // a long text gets more room, and then one line more at a time
        ball.pressed(Press::Ball);
        let e = until(&line).unwrap();
        let size = |e| unsafe {
            let mut r = RECT::default();
            GetClientRect(e, &mut r).unwrap();
            (r.right, r.bottom)
        };
        let short = size(e);
        let typed = |n: usize| {
            let there = || unsafe { SendMessageW(e, WM_GETTEXTLENGTH, None, None) }.0 as usize;
            let all = there() + n;
            (0..n).for_each(|_| send(e, WM_CHAR, '字' as usize));
            // the two seconds for the focus come first
            assert!((0..6).any(|_| until(&|| (there() == all).then(HWND::default)).is_some()));
            std::thread::sleep(Duration::from_millis(400));
            size(e)
        };
        assert_eq!(typed(3), short);
        let long = typed(8);
        assert!(long.0 > 2 * short.0 && long.1 == short.1, "{short:?} {long:?}");
        assert_eq!(typed(20), (long.0, 2 * long.1));
        // however long it gets, all of it can be read without the wheel
        let first = || unsafe { SendMessageW(e, windows::Win32::UI::Controls::EM_GETFIRSTVISIBLELINE, None, None) }.0;
        let lines = |high: i32| {
            let n = unsafe { SendMessageW(e, windows::Win32::UI::Controls::EM_GETLINECOUNT, None, None) }.0 as i32;
            assert!(first() == 0 && high % n == 0, "{n} lines in {high}");
            high / n
        };
        let mut last = long;
        for (n, wider) in [(200, true), (600, true), (2000, false)] {
            let t = Instant::now();
            let now = typed(n);
            println!("{n} more: {now:?}, {} high each, {:.1} ms a letter", lines(now.1), t.elapsed().as_secs_f32() * 1000.0 / n as f32);
            assert!((now.0 > last.0) == wider && now.1 > last.1, "{last:?} {now:?}");
            last = now;
        }
        send(e, WM_KEYDOWN, 0x0D);
        assert!(matches!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), Wish::Line(l) if l.chars().count() == 2831));
        assert!(until(&|| line().map_or(Some(HWND::default()), |_| None)).is_some());
        // Esc says nothing
        ball.pressed(Press::Ball);
        let e = until(&line).unwrap();
        send(e, WM_CHAR, 'x' as usize);
        send(e, WM_KEYDOWN, 0x1B);
        assert!(until(&|| (line().is_none() && !crate::type_box::is_open()).then(HWND::default)).is_some());
        assert!(rx.try_recv().is_err());
        ball.quit();
    }

    /// Also with real windows on a desktop of its own: once what was typed is over, the next line can be typed at once.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn whoever_types_goes_on_typing() {
        use windows::Win32::System::StationsAndDesktops::*;
        use windows::Win32::System::Threading::GetCurrentThreadId;
        let mut name = [0u16; 64];
        unsafe {
            let d = GetThreadDesktop(GetCurrentThreadId()).unwrap();
            GetUserObjectInformationW(HANDLE(d.0), UOI_NAME, Some(name.as_mut_ptr().cast()), 128, None).unwrap();
        }
        assert!(!String::from_utf16_lossy(&name).starts_with("Default"), "not where the user is");
        let (tx, rx) = channel();
        let ball = Ball::start(StopButton::default(), Slot::Middle, move |w| drop(tx.send(w))).unwrap();
        ball.engine(Engine::Starting);
        let idle = Face { open: true, up: true, ..Default::default() };
        let works = Face { bar: bar("执行中", true, true), ..idle.clone() };
        let done = Face { yours: true, ..idle.clone() };
        ball.told(Front::Face(done.clone()));
        let edit = || unsafe { FindWindowExW(FindWindowW(w!("sayhand line"), None).ok(), None, w!("EDIT"), None) }.ok();
        // it takes Windows two seconds to refuse the focus here
        let wait = || std::thread::sleep(Duration::from_millis(2600));
        let write = |text: &str, enter: bool| {
            let e = edit().expect("it is open");
            for c in text.encode_utf16() {
                unsafe { PostMessageW(Some(e), WM_CHAR, WPARAM(c as usize), LPARAM(1)) }.unwrap();
            }
            if enter {
                unsafe { PostMessageW(Some(e), WM_KEYDOWN, WPARAM(0x0D), LPARAM(1)) }.unwrap();
            }
            std::thread::sleep(Duration::from_millis(600));
        };
        wait();
        assert!(edit().is_none(), "nobody has typed anything yet");
        ball.pressed(Press::Ball);
        wait();
        write("打开计算器", true);
        assert_eq!(rx.try_recv(), Ok(Wish::Line("打开计算器".into())));
        ball.told(Front::Face(works.clone()));
        wait();
        assert!(edit().is_none(), "the work has the keyboard");
        ball.told(Front::Face(done.clone()));
        wait();
        // something is said instead, and that needs the keyboard
        assert!(edit().is_some() && crate::type_box::is_open());
        ball.told(Front::Face(works.clone()));
        wait();
        assert!(edit().is_none() && rx.try_recv().is_err());
        ball.told(Front::Face(done.clone()));
        wait();
        assert!(edit().is_none(), "that was not typed");
        ball.pressed(Press::Ball);
        wait();
        write("一加一", true);
        ball.told(Front::Face(works.clone()));
        std::thread::sleep(Duration::from_millis(300));
        ball.told(Front::Face(done.clone()));
        wait();
        write("再加", false);
        assert_eq!((rx.try_recv(), rx.try_recv()), (Ok(Wish::Line("一加一".into())), Ok(Wish::Writes)), "from the first letter on the work waits, as if they had pressed the ball");
        ball.told(Front::Face(works.clone()));
        wait();
        write("二", true);
        assert_eq!(rx.try_recv(), Ok(Wish::Line("再加二".into())), "and nothing takes away what they have begun to write");
        ball.quit();
    }

    /// While the user types, a press on the ball or the edge of the strip went through to the window behind: the menu of the desktop opened, and
    /// the line was gone. Also with real windows on a desktop of its own.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn what_is_pressed_beside_the_line_stays_with_us() {
        use windows::Win32::System::StationsAndDesktops::*;
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::*;
        let mut name = [0u16; 64];
        unsafe {
            let d = GetThreadDesktop(GetCurrentThreadId()).unwrap();
            GetUserObjectInformationW(HANDLE(d.0), UOI_NAME, Some(name.as_mut_ptr().cast()), 128, None).unwrap();
        }
        assert!(!String::from_utf16_lossy(&name).starts_with("Default"), "not where the user is");
        let ((tx, rx), buttons) = (channel(), StopButton::default());
        let ball = Ball::start(buttons.clone(), Slot::Middle, move |w| drop(tx.send(w))).unwrap();
        ball.engine(Engine::Starting);
        ball.told(Front::Face(Face { live: true, open: true, up: true, ..Default::default() }));
        let wait = || std::thread::sleep(Duration::from_millis(1200));
        wait();
        let glass = unsafe { FindWindowW(w!("sayhand ball"), None) }.unwrap();
        let through = || unsafe { GetWindowLongW(glass, GWL_EXSTYLE) } as u32 & WS_EX_TRANSPARENT.0 != 0;
        let edit = || unsafe { FindWindowExW(FindWindowW(w!("sayhand line"), None).ok(), None, w!("EDIT"), None) }.ok();
        let rect = |h| unsafe {
            let mut r = RECT::default();
            GetWindowRect(h, &mut r).unwrap();
            r
        };
        let post = |h, m, c: usize, x: i32, y: i32| unsafe { PostMessageW(Some(h), m, WPARAM(c), LPARAM((y << 16 | x & 0xFFFF) as isize)) }.unwrap();
        // a press at this place of the desktop, on the window that gets it there
        let press = |x: i32, y: i32, right: bool| {
            let (h, mut p) = (unsafe { WindowFromPoint(POINT { x, y }) }, POINT { x, y });
            let _ = unsafe { ScreenToClient(h, &mut p) };
            for m in if right { [WM_RBUTTONDOWN, WM_RBUTTONUP] } else { [WM_LBUTTONDOWN, WM_LBUTTONUP] } {
                post(h, m, 0, p.x, p.y);
            }
            h
        };
        assert!(through() && buttons.at(rect(glass).left, 0).is_none(), "else the hook is all there is");
        ball.pressed(Press::Ball);
        wait();
        let (e, k) = (edit().expect("the line opens"), rect(glass));
        let r = rect(e);
        let mid = (r.top + r.bottom) / 2;
        assert!(!through() && crate::type_box::is_open());
        for c in "写到一半".encode_utf16() {
            post(e, WM_CHAR, c as usize, 1, 0);
        }
        // the ball at the left, and the edge above and below the text
        let edge = (r.left - 25, mid);
        assert!(k.left < edge.0 && buttons.at(edge.0, edge.1) == Some(Press::Field));
        for (x, y) in [edge, (r.left + 20, r.top - 5), (r.left + 20, r.bottom + 5)] {
            assert_eq!(press(x, y, true), glass, "nothing behind it gets the press");
            assert!(matches!(rx.recv_timeout(Duration::from_secs(3)).unwrap(), Wish::Press(Press::Menu)));
        }
        // the menu takes the focus, and the line waits for it
        let line = unsafe { FindWindowW(w!("sayhand line"), None) }.unwrap();
        let typed = || {
            let mut b = [0u16; 32];
            let n = unsafe { SendMessageW(e, WM_GETTEXT, Some(WPARAM(32)), Some(LPARAM(b.as_mut_ptr() as isize))) }.0;
            String::from_utf16_lossy(&b[..n as usize])
        };
        crate::type_box::menu_opens();
        post(line, WM_ACTIVATE, WA_INACTIVE as usize, 0, 0);
        wait();
        assert!(edit() == Some(e) && typed() == "写到一半");
        // in the text itself Windows opens its own, with everything one expects there
        assert_eq!(press(r.left + 10, mid, true), e);
        wait();
        let menu = unsafe { FindWindowW(w!("#32768"), None) }.expect("the menu of the field");
        let names: Vec<String> = unsafe {
            let m = HMENU(SendMessageW(menu, 0x01E1, None, None).0 as *mut _);
            let name = |i| {
                let mut b = [0u16; 64];
                let n = GetMenuStringW(m, i, Some(&mut b), MF_BYPOSITION);
                String::from_utf16_lossy(&b[..n as usize])
            };
            (0..GetMenuItemCount(Some(m)) as u32).map(name).collect()
        };
        println!("{names:?}");
        assert!(names.iter().any(|n| n.contains("&P")), "paste: {names:?}");
        let at = rect(menu);
        assert!(crate::type_box::menu_at(at.left + 20, at.bottom - 10) && !crate::type_box::menu_at(edge.0, edge.1));
        post(e, WM_CANCELMODE, 0, 0, 0);
        wait();
        // something was picked in ours: the user goes there
        crate::type_box::menu_closed(HWND::default(), true);
        wait();
        assert!(edit().is_none() && !crate::type_box::is_open() && through());
        assert!(rx.try_recv().is_err(), "and what was half written is not sent");
        ball.quit();
    }

    #[cfg(windows)]
    #[test]
    fn the_pointer_leaves_the_ball_and_comes_back() {
        std::thread::spawn(|| unsafe {
            use windows::Win32::System::StationsAndDesktops::*;
            let d = CreateDesktopW(w!("sayhand-ball-test"), None, None, DESKTOP_CONTROL_FLAGS(0), GENERIC_ALL.0, None).unwrap();
            SetThreadDesktop(d).unwrap();
            let mut f = Flight::new(18.0, Duration::from_secs(4)).unwrap();
            let (home, now) = ((960.0, 30.0), Instant::now());
            assert!(!f.out());
            // it may stay for long, so nobody's clicks end on it, and the model does not see it
            let ex = GetWindowLongW(f.glass.hwnd, GWL_EXSTYLE) as u32;
            assert!(ex & WS_EX_TRANSPARENT.0 != 0 && ex & WS_EX_NOACTIVATE.0 != 0);
            let mut a = 0;
            GetWindowDisplayAffinity(f.glass.hwnd, &mut a).unwrap();
            assert_eq!(a, WDA_EXCLUDEFROMCAPTURE.0);
            f.go(500, 600, home);
            let (at, _) = f.seen(home, f.off.0).unwrap();
            assert!((at.0 - home.0).hypot(at.1 - home.1) < 1.0, "it comes out of the ball: {at:?}");
            assert_eq!(f.seen(home, now + Duration::from_secs(1)).unwrap().0, (500.0, 600.0), "and is where the work is soon after");
            f.stays = true;
            assert!(!f.draw(1.0, home, now + Duration::from_secs(60)) && f.leaving.is_none(), "as long as the task goes on it stays");
            f.stays = false;
            assert!(!f.draw(1.0, home, now + Duration::from_secs(61)) && f.leaving.is_some());
            assert!(f.draw(1.0, home, now + Duration::from_secs(63)) && !f.out());
            // while it moves quickly it is a dot with a stripe behind it, and a pointer again soon after
            f.go(500, 600, home);
            let now = Instant::now() + Duration::from_secs(1);
            f.off.0 = now - Duration::from_secs(1);
            f.way = (0..=20u64).map(|i| (now - Duration::from_millis(7 * (20 - i)), (500.0 + 20.0 * i as f32, 600.0))).collect();
            let size = |f: &Flight| {
                let mut r = RECT::default();
                GetWindowRect(f.glass.hwnd, &mut r).unwrap();
                (r.right - r.left, r.bottom - r.top)
            };
            let (tail, long) = f.tail(home, now);
            assert!((95.0..110.0).contains(&long) && tail.windows(2).all(|w| w[1].0 < w[0].0), "{long} {tail:?}");
            for ms in (0..30).step_by(4) {
                f.draw(1.0, home, now - Duration::from_millis(30 - ms));
            }
            let quick = size(&f);
            assert!(f.dot.at(now) > 0.9 && f.moves(now) && quick.0 > 100 && quick.1 < 20, "{quick:?}");
            for ms in (0..400).step_by(4) {
                f.draw(1.0, home, now + Duration::from_millis(ms));
            }
            let later = now + Duration::from_millis(400);
            let rests = size(&f);
            assert!(f.plain == Some((900.0, 600.0)) && !f.moves(later) && (18..=26).contains(&rests.0) && (18..=26).contains(&rests.1), "{rests:?}");
            // however far it goes, the stripe ends somewhere
            f.way = [(now, (0.0, 0.0)), (now + Duration::from_millis(5), (3000.0, 0.0))].into();
            assert_eq!(f.tail(home, now + Duration::from_millis(20)).1.round(), LONGEST * 18.0);
            // it goes to write as a dot, is nowhere to be seen while the text has it, and opens where that lets it go
            f.off.0 = Instant::now() - Duration::from_secs(1);
            f.lend(700, 500, home);
            let since = f.lent.unwrap();
            for ms in (0..150).step_by(4) {
                f.draw(1.0, home, since + Duration::from_millis(ms));
            }
            let at = f.seen(home, since + Duration::from_millis(140)).unwrap().0;
            assert!(f.glass.shown && f.dot.at(since + Duration::from_millis(140)) == 1.0 && at == (700.0, 500.0), "{at:?}");
            let later = since + Duration::from_millis(400);
            f.draw(1.0, home, later);
            f.leave(home, later);
            assert!(!f.glass.shown && !f.moves(later) && f.out() && f.leaving.is_none());
            f.back(900, 500);
            let back = Instant::now();
            f.draw(1.0, home, back);
            assert!(f.glass.shown && f.dot.at(back) > 0.9 && f.moves(back));
            f.draw(1.0, home, back + Duration::from_millis(200));
            assert_eq!(f.plain, Some((900.0, 500.0)));
            // the work takes it away from the words: it leaves there and not where it was before
            f.lend(100, 100, home);
            f.go(140, 100, home);
            assert_eq!(f.seen(home, Instant::now()).unwrap().0, (140.0, 100.0));
        })
        .join()
        .unwrap();
    }
}
