//! What the model may ask for, and how to read it while its arguments are still streaming in.
use crate::annotate::{self, Look, Stay};
use crate::frame::Settle;
use crate::prompts::{Case, Prompts};
use serde_json::{Map, Value, json};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WaitFor {
    User,
    /// The user does the next step by hand.
    Step,
    Screen,
    /// The screen as well, but something there is about to happen or keeps moving: looked at again after so many milliseconds at the latest.
    Again(u64),
}

/// What `draw` can draw.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pen {
    Circle,
    Box,
    Arrow,
    Line,
}

impl Pen {
    fn from_name(s: &str) -> Option<Self> {
        Some(match s {
            "circle" => Self::Circle,
            "box" => Self::Box,
            "arrow" => Self::Arrow,
            "line" => Self::Line,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        ["circle", "box", "arrow", "line"][self as usize]
    }
}

/// In which way something is pressed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Way {
    Click,
    Double,
    Right,
}

impl Way {
    pub fn read(word: &str) -> Option<Self> {
        Some(match word.to_lowercase().as_str() {
            "click" => Self::Click,
            "double" => Self::Double,
            "right" => Self::Right,
            _ => return None,
        })
    }

    pub fn at(self, x: i32, y: i32) -> Action {
        match self {
            Self::Click => Action::Click { x, y },
            Self::Double => Action::DoubleClick { x, y },
            Self::Right => Action::RightClick { x, y },
        }
    }
}

/// Points are pixels of the screenshot the model saw.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Click { x: i32, y: i32 },
    DoubleClick { x: i32, y: i32 },
    RightClick { x: i32, y: i32 },
    /// Something that is not on the screenshot yet, by the words on it, as soon as they appear.
    ClickText { way: Way, text: String },
    Move { x: i32, y: i32 },
    /// Press at the first point, carry it to the second one and let go there.
    Drag { x: i32, y: i32, to: (i32, i32) },
    /// Keys, or a mouse button at the place where the pointer is; down until `Release`, also while the model looks and thinks.
    Hold { keys: String },
    Release,
    Scroll { x: i32, y: i32, down: bool, notches: i32 },
    Type { text: String },
    Hotkey { keys: String },
    /// win, name, enter as one step; the executor checks the screen in between.
    OpenApp { name: String },
    /// Between two steps of one answer: the next one comes this long after the one before.
    Pause { ms: u64 },
    Wait { on: WaitFor },
    /// `then`: what is done as soon as the user has said yes, without asking again.
    AskConfirm { what: String, then: Vec<Action> },
    /// Look at another display; 1 is the primary one.
    SwitchDisplay { screen: i32 },
    /// See earlier screens again.
    LookBack { pages: Vec<i32> },
    /// Look up what the user did with us on these days, written like 2026-12-26.
    PastDays { from: String, to: String },
    /// The user has said how they want things from now on. What of it is kept is found out from their own words alone, so nothing is said here.
    Remember,
    /// See the screen sharply once; or only the parts between two corners each, as large as they can be shown.
    LookCloser { parts: Vec<[i32; 4]> },
    /// With the next screenshot, see how the part between two corners has looked meanwhile.
    Watch { part: [i32; 4] },
    /// What the user reads at the top of the screen while this task goes on; None: nothing in particular.
    /// `lasting`: it goes on until the user says that it is over, however long nothing is to be done for it.
    Task { name: Option<String>, lasting: bool },
    /// Written down for later, when old screenshots are gone.
    TakeNote { text: String },
    /// Words for the user, who cannot hear us: an answer, a result, or why something cannot be done.
    /// `near`: where on the screen to write it, otherwise in a free place. `finished`: nothing else is left to do after it.
    Reply { near: Option<(i32, i32)>, look: Look, stay: Stay, text: String, finished: bool },
    /// A mark on the screen, with words inside or on it if `text` is not empty. One with the same id is replaced.
    Draw { id: String, pen: Pen, look: Look, stay: Stay, text: String, points: Vec<(i32, i32)> },
    /// Text with its top left corner at a point. `with`: the mark it explains.
    Label { id: String, x: i32, y: i32, with: Option<String>, look: Look, stay: Stay, text: String },
    /// Rewrite one line of a label or an answer, counted from 1.
    EditText { id: String, line: i32, text: String },
    /// Carry a mark until its top left corner is at a point.
    MoveMark { id: String, x: i32, y: i32 },
    /// One mark, or "all".
    Erase { id: String },
    Restyle { id: String, look: Look },
    Done,
}

/// Functions that only draw or write over the screen; the programs below notice nothing.
const MARKS: [&str; 7] = ["reply", "draw", "label", "edit_text", "move_mark", "erase", "restyle"];

pub fn draws(name: &str) -> bool {
    MARKS.contains(&name)
}

/// Nothing after one of these can count: what to do then depends on the user, on another picture, or there is nothing left to do.
pub fn ends_the_answer(name: &str) -> bool {
    ["wait", LOOK_AGAIN, "ask_confirm", "switch_display", "look_back", "past_days", "look_closer", "done"].contains(&name)
}

/// Neither done to the computer nor drawn on the screen: they may stand anywhere in an answer.
pub fn aside(name: &str) -> bool {
    ["task", "take_note", "remember", WATCH].contains(&name)
}

/// The function that takes a list of steps. Asked for one function call for each step, the model gives one step an answer, however much it is told
/// that it could give more; asked for a list, it writes them all down.
pub const ACT: &str = "act";
const STEPS: [&str; 17] =
    ["click", "double_click", "right_click", "move", "drag", "hold", "release", "scroll", "type_text", "hotkey", "open_app", "pause", "wait", LOOK_AGAIN, "task", "take_note", WATCH];
const LOOK_AGAIN: &str = "look_again";
/// Only offered if the settings say so.
pub const WATCH: &str = "watch";
/// The answer to a second look: there it is.
pub const POINT: &str = "point";

/// What is to be pressed may be called one of several things: `"关闭续费" | "管理续费"`, the likeliest first.
pub fn names(s: &str) -> Vec<String> {
    let bare = |n: &str| n.trim_matches(|c: char| c.is_whitespace() || "\"“”「」'。".contains(c)).to_string();
    s.split(['|', '｜']).map(bare).filter(|n| n.contains(char::is_alphanumeric)).collect()
}

/// One of the steps `act` takes.
pub fn is_step(name: &str) -> bool {
    STEPS.contains(&name)
}

/// So many parts of the screen are enlarged at once.
pub const MOST_PARTS: usize = 4;

/// What may be placed on an enlarged part of the screen instead of the whole: `on` says on which one.
pub fn placed_on_parts(name: &str) -> bool {
    ["click", "double_click", "right_click", "move", "drag", "draw", "label"].contains(&name)
}

/// How each step is written, for a model that has written one that cannot be read.
const WRITTEN: [&str; 17] = [
    r#"{"do":"click","target":"右上角的关闭小叉","small":true,"on":0,"x":700,"y":80}"#,
    r#"{"do":"double_click","target":"桌面上的回收站图标","small":false,"on":0,"x":60,"y":120}"#,
    r#"{"do":"right_click","target":"文件列表里的报告.docx","small":false,"on":0,"x":700,"y":80}"#,
    r#"{"do":"move","on":0,"x":700,"y":80}"#,
    r#"{"do":"drag","on":0,"x":200,"y":300,"to_x":600,"to_y":300}"#,
    r#"{"do":"hold","keys":"ctrl"}"#,
    r#"{"do":"release"}"#,
    r#"{"do":"scroll","x":700,"y":500,"direction":"down","notches":5}"#,
    r#"{"do":"type_text","text":"你好"}"#,
    r#"{"do":"hotkey","keys":"ctrl+l"}"#,
    r#"{"do":"open_app","name":"记事本"}"#,
    r#"{"do":"pause","ms":300}"#,
    r#"{"do":"wait"}"#,
    r#"{"do":"look_again","ms":800}"#,
    r#"{"do":"task","name":"比较价格"}"#,
    r#"{"do":"take_note","text":"第一家 30 元"}"#,
    r#"{"do":"watch","x":600,"y":80,"to_x":900,"to_y":200}"#,
];

/// What to tell the model about a step the program could not read: `name` is what it called it. `tools`: the functions it was offered.
pub fn how_to_write(name: &str, tools: &Value) -> String {
    let offered = |name: &str| name != WATCH || tools[0]["parameters"]["properties"]["steps"]["items"]["anyOf"].as_array().is_some_and(|s| s.iter().any(|s| s["properties"]["do"]["enum"][0] == name));
    if let Some(i) = STEPS.iter().position(|s| *s == name && offered(name)) {
        let on = if placed_on_parts(name) { ". \"on\" is 0 for the whole screen, or the number of an enlarged picture that came with this very screenshot, and then x and y have to be on that picture" } else { "" };
        return format!("something in it is missing or of the wrong kind; this one is written like {}{on}", WRITTEN[i]);
    }
    if name == "look_closer" {
        return r#"something in it is missing or of the wrong kind; it is written like {"parts":[{"x":100,"y":200,"to_x":500,"to_y":400}]}"#.into();
    }
    let function = tools.as_array().into_iter().flatten().find(|f| f["name"] == name && name != ACT);
    if let Some(p) = function.map(|f| &f["parameters"]["properties"]) {
        let fields: Vec<_> = p.as_object().into_iter().flatten().map(|(k, v)| if v["type"].is_string() { format!("{k} ({})", v["type"].as_str().unwrap_or("")) } else { k.clone() }).collect();
        return format!("something in it is missing or of the wrong kind; {name} needs {}", fields.join(", "));
    }
    let what = if name.is_empty() || name == ACT { "every step has to begin with \"do\" and its kind" } else { "there is no such step" };
    format!("{what}. These are all there are, by example: {}. Pressing keys is always hotkey. A click with a key held down is three steps: hold, click, release", STEPS.iter().zip(WRITTEN).filter(|(s, _)| offered(s)).map(|(_, w)| w).collect::<Vec<_>>().join(" "))
}

/// Longer waits are for `wait`, which looks at the screen meanwhile.
const LONGEST_PAUSE: u64 = 60_000;
/// Whoever wants to look again so late may as well be told when something has happened.
const LATEST_LOOK: i64 = 600_000;

pub fn beside(p: (i32, i32), (w, h): (u32, u32)) -> bool {
    p.0 < 0 || p.1 < 0 || p.0 > w as i32 || p.1 > h as i32
}

impl Action {
    /// Build the action once every field it needs is complete; `note` may still be on its way.
    pub fn from_fields(name: &str, f: &Map<String, Value>) -> Option<Self> {
        let n = |k: &str| f.get(k)?.as_f64().map(|v| v.round() as i32);
        let s = |k: &str| f.get(k)?.as_str().map(str::to_string);
        let look = |plate: &str| Some(Look::named(&s("color")?, &s(plate)?, &s("size").unwrap_or_default()));
        let stay = || s("stay").map(|n| Stay::from_name(&n));
        // null means none
        let maybe = |k: &str| f.get(k).map(|v| v.as_str().filter(|v| !v.is_empty()).map(str::to_string));
        let points = || {
            let pair = |p: &Value| Some((p.get(0)?.as_f64()?.round() as i32, p.get(1)?.as_f64()?.round() as i32));
            f.get("points")?.as_array()?.iter().map(pair).collect::<Option<Vec<_>>>()
        };
        Some(match name {
            "click" => Self::Click { x: n("x")?, y: n("y")? },
            "double_click" => Self::DoubleClick { x: n("x")?, y: n("y")? },
            "right_click" => Self::RightClick { x: n("x")?, y: n("y")? },
            "move" => Self::Move { x: n("x")?, y: n("y")? },
            "drag" => Self::Drag { x: n("x")?, y: n("y")?, to: (n("to_x")?, n("to_y")?) },
            "hold" => Self::Hold { keys: s("keys")? },
            "release" => Self::Release,
            "scroll" => {
                Self::Scroll { x: n("x")?, y: n("y")?, down: s("direction")? == "down", notches: n("notches")?.clamp(1, 30) }
            }
            "type_text" => Self::Type { text: s("text")? },
            "hotkey" => Self::Hotkey { keys: s("keys")? },
            "open_app" => Self::OpenApp { name: s("name")? },
            "pause" => Self::Pause { ms: (n("ms")?.max(0) as u64).min(LONGEST_PAUSE) },
            // as the last step of a list it is always the next picture that is awaited
            "wait" if f.contains_key("do") => Self::Wait { on: WaitFor::Screen },
            "wait" => Self::Wait { on: match s("for")?.as_str() {
                "screen" => WaitFor::Screen,
                "step" => WaitFor::Step,
                _ => WaitFor::User,
            } },
            LOOK_AGAIN => Self::Wait { on: WaitFor::Again(f.get("ms")?.as_i64()?.clamp(0, LATEST_LOOK) as u64) },
            "ask_confirm" => {
                let lines = f.get("then").and_then(Value::as_str).unwrap_or("").lines().filter(|l| !l.trim().is_empty());
                // whatever comes after a line that cannot be read relies on it
                let then = lines.map_while(Self::from_line).filter(|a| !matches!(a, Self::Wait { .. })).collect();
                Self::AskConfirm { what: s("what")?, then }
            }
            "switch_display" => Self::SwitchDisplay { screen: n("screen")? },
            "look_back" => Self::LookBack { pages: f.get("pages")?.as_array()?.iter().map(|v| v.as_i64().map(|v| v as i32)).collect::<Option<_>>()? },
            "past_days" => Self::PastDays { from: s("from")?, to: s("to")? },
            "remember" => Self::Remember,
            "look_closer" => {
                let corners = |f: &Map<String, Value>| ["x", "y", "to_x", "to_y"].map(|k| f.get(k).and_then(Value::as_f64).map(|v| v.round() as i32));
                let part = |c: [Option<i32>; 4]| c.iter().all(Option::is_some).then(|| c.map(Option::unwrap_or_default));
                let parts = match f.get("parts") {
                    Some(all) => all.as_array()?.iter().map(|p| part(corners(p.as_object()?))).collect::<Option<Vec<_>>>()?,
                    // whoever writes only one may leave the list out
                    None if corners(f).iter().any(Option::is_some) => vec![part(corners(f))?],
                    None => vec![],
                };
                Self::LookCloser { parts: parts.into_iter().take(MOST_PARTS).collect() }
            }
            WATCH => Self::Watch { part: [n("x")?, n("y")?, n("to_x")?, n("to_y")?] },
            "task" => Self::Task { name: maybe("name")?, lasting: f.get("lasting").and_then(Value::as_bool).unwrap_or(false) },
            "take_note" => Self::TakeNote { text: s("text")? },
            "reply" => {
                Self::Reply { near: n("x").zip(n("y")), look: look("plate")?, stay: stay()?, text: s("text")?, finished: f.get("finished")?.as_bool()? }
            }
            "draw" => Self::Draw {
                id: s("id")?,
                pen: Pen::from_name(&s("shape")?)?,
                look: look("fill")?,
                stay: stay()?,
                text: maybe("text")?.unwrap_or_default(),
                points: points()?,
            },
            "label" => Self::Label { id: s("id")?, x: n("x")?, y: n("y")?, with: maybe("with")?, look: look("plate")?, stay: stay()?, text: s("text")? },
            "edit_text" => Self::EditText { id: s("id")?, line: n("line")?, text: s("text")? },
            "move_mark" => Self::MoveMark { id: s("id")?, x: n("x")?, y: n("y")? },
            "erase" => Self::Erase { id: s("id")? },
            "restyle" => Self::Restyle { id: s("id")?, look: look("plate")? },
            "done" => Self::Done,
            _ => return None,
        })
    }

    /// A step written as a line of plain text: `click 12 34`. A third of the letters of a function call, and there so much sooner.
    pub fn from_line(line: &str) -> Option<Self> {
        let line = line.trim().trim_matches('`').trim_start_matches("- ").trim();
        let (verb, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        let n: Vec<i32> = rest.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect();
        let at = |i: usize| Some((*n.get(i)?, *n.get(i + 1)?));
        let text = || Some(rest.to_string()).filter(|t| !t.is_empty());
        let verb = verb.to_lowercase();
        if let Some(way) = Way::read(&verb) {
            return Some(match rest.strip_prefix(['"', '“', '「', '\'']) {
                Some(_) => Self::ClickText { way, text: Some(names(rest).join("|")).filter(|n| !n.is_empty())? },
                None => at(0).map(|(x, y)| way.at(x, y))?,
            });
        }
        Some(match verb.as_str() {
            "move" => at(0).map(|(x, y)| Self::Move { x, y })?,
            "drag" => at(0).zip(at(2)).map(|((x, y), to)| Self::Drag { x, y, to })?,
            WATCH => Self::from_fields(WATCH, &Map::from_iter(["x", "y", "to_x", "to_y"].iter().zip(&n).map(|(k, v)| (k.to_string(), json!(v)))))?,
            "scroll" => at(0).map(|(x, y)| Self::Scroll { x, y, down: !rest.contains("up"), notches: n.get(2).copied().unwrap_or(5).clamp(1, 30) })?,
            "type" => Self::Type { text: text()?.replace("\\n", "\n") },
            "key" => Self::Hotkey { keys: crate::keys::Combo::parse(rest).ok().map(|_| rest.to_lowercase())? },
            "open" => Self::OpenApp { name: text()? },
            "pause" => Self::Pause { ms: (*n.first()? as u64).min(LONGEST_PAUSE) },
            "hold" => Self::Hold { keys: text()? },
            "release" => Self::Release,
            // `wait then "字"`: what is to be pressed as soon as it is there; if it does not come, the picture is looked at as after any wait
            "wait" => match rest.strip_prefix("then").map(|r| r.trim().trim_start_matches("click").trim()).filter(|r| r.starts_with(['"', '“', '「', '\''])) {
                Some(on) => Self::ClickText { way: Way::Click, text: Some(names(on).join("|")).filter(|n| !n.is_empty())? },
                None => Self::Wait { on: WaitFor::Screen },
            },
            LOOK_AGAIN => Self::Wait { on: WaitFor::Again((*n.first()? as i64).min(LATEST_LOOK) as u64) },
            "task" => {
                let (name, lasting) = rest.strip_suffix(" lasting").map_or((rest, false), |n| (n.trim(), true));
                Self::Task { name: Some(name.to_string()).filter(|n| !n.is_empty() && n != "-"), lasting }
            }
            "note" => Self::TakeNote { text: text()? },
            "erase" => Self::from_fields("erase", &Map::from_iter([("id".to_string(), json!(text()?))]))?,
            "done" => Self::Done,
            _ => return None,
        })
    }

    /// Another name for the same thing that a model without strict functions writes now and then. Everything else is told to it instead of
    /// being guessed.
    pub fn mended(name: &str, f: &Map<String, Value>) -> Option<Self> {
        let keys = ["keys", "key"].iter().find_map(|k| f.get(*k)?.as_str());
        (matches!(name, "press" | "press_key") && !f.contains_key("x")).then(|| keys.map(|k| Self::Hotkey { keys: k.into() }))?
    }

    /// A mark or an answer whose points or text are still on their way: enough is there to start drawing or writing it.
    pub fn growing(name: &str, f: &Fields) -> Option<Self> {
        if !matches!(name, "draw" | "label" | "reply") {
            return None;
        }
        let mut all = f.closed.clone();
        let (k, v) = f.open.clone()?;
        if v.as_str() == Some("") {
            return None;
        }
        all.insert(k, v);
        all.entry("finished").or_insert(json!(false));
        Self::from_fields(name, &all).filter(|a| !matches!(a, Self::Draw { points, .. } if points.len() < 2))
    }

    /// The name of its function.
    pub fn name(&self) -> String {
        self.describe().split('(').next().unwrap_or("").into()
    }

    /// Only draws or writes over the screen.
    pub fn is_mark(&self) -> bool {
        draws(&self.name())
    }

    /// Presses a mouse button at a point.
    pub fn presses(&self) -> bool {
        matches!(self, Self::Click { .. } | Self::DoubleClick { .. } | Self::RightClick { .. } | Self::Drag { .. })
    }

    /// Presses a mouse button where the pointer is, and keeps it down.
    pub fn grabs(&self) -> bool {
        matches!(self, Self::Hold { keys } if keys.trim().starts_with("mouse_"))
    }

    /// The same, but at another place. Where something is dragged to stays.
    pub fn moved_to(self, p: (i32, i32)) -> Self {
        let was = self.point();
        if let Self::Drag { to, .. } = self { Self::Drag { x: p.0, y: p.1, to } } else { self.with_points(|q| if Some(q) == was { p } else { q }) }
    }

    /// Done with mouse or keyboard, or time that has to go by before the next step or the next picture.
    pub fn by_hand(&self) -> bool {
        self.point().is_some()
            || matches!(self, Self::ClickText { .. } | Self::Type { .. } | Self::Hotkey { .. } | Self::OpenApp { .. } | Self::Pause { .. } | Self::Wait { on: WaitFor::Screen | WaitFor::Again(_) } | Self::Hold { .. } | Self::Release)
    }

    /// Where the pointer has to go first.
    pub fn point(&self) -> Option<(i32, i32)> {
        match *self {
            Self::Click { x, y } | Self::DoubleClick { x, y } | Self::RightClick { x, y } | Self::Move { x, y } | Self::Scroll { x, y, .. } | Self::Drag { x, y, .. } => {
                Some((x, y))
            }
            _ => None,
        }
    }

    /// Every place on the screen it goes to.
    pub fn places(&self) -> impl Iterator<Item = (i32, i32)> {
        let to = if let Self::Drag { to, .. } = self { Some(*to) } else { None };
        self.point().into_iter().chain(to)
    }

    /// The first place it goes to that is not on a picture of this size. The edge itself is still on it.
    pub fn beside(&self, size: (u32, u32)) -> Option<(i32, i32)> {
        self.places().find(|p| beside(*p, size))
    }

    /// The same step with its points put somewhere else.
    pub fn with_points(mut self, put: impl Fn((i32, i32)) -> (i32, i32)) -> Self {
        if let Self::Click { x, y } | Self::DoubleClick { x, y } | Self::RightClick { x, y } | Self::Move { x, y } | Self::Scroll { x, y, .. } | Self::Drag { x, y, .. } =
            &mut self
        {
            (*x, *y) = put((*x, *y));
        }
        if let Self::Drag { to, .. } = &mut self {
            *to = put(*to);
        }
        self
    }

    /// How long a mark is meant to stay, for the log.
    pub fn stays(&self) -> Option<&'static str> {
        match self {
            Self::Reply { stay, .. } | Self::Label { stay, .. } | Self::Draw { stay, .. } => Some(stay.name()),
            _ => None,
        }
    }

    /// Text the user said or typed, which must not reach the log file unless asked for.
    pub fn private(&self) -> bool {
        matches!(
            self,
            Self::Type { .. }
                | Self::ClickText { .. }
                | Self::AskConfirm { .. }
                | Self::Reply { .. }
                | Self::Draw { .. }
                | Self::Label { .. }
                | Self::EditText { .. }
                | Self::Task { .. }
                | Self::TakeNote { .. }
        )
    }

    /// What the user reads.
    pub fn label(&self) -> String {
        match self {
            Self::Click { x, y } => format!("点击 ({x}, {y})"),
            Self::DoubleClick { x, y } => format!("双击 ({x}, {y})"),
            Self::RightClick { x, y } => format!("右键点击 ({x}, {y})"),
            Self::ClickText { way, text } => format!("{}“{}”", ["点击", "双击", "右键点击"][*way as usize], text.replace('|', "”或“")),
            Self::Move { x, y } => format!("移到 ({x}, {y})"),
            Self::Drag { x, y, to } => format!("从 ({x}, {y}) 拖到 ({}, {})", to.0, to.1),
            Self::Hold { keys } => match keys.as_str() {
                "mouse_left" => "按住鼠标左键".into(),
                "mouse_right" => "按住鼠标右键".into(),
                "mouse_middle" => "按住鼠标中键".into(),
                _ => format!("按住 {keys}"),
            },
            Self::Release => "松开".into(),
            Self::Scroll { down, notches, .. } => format!("向{}滚动 {notches} 格", if *down { "下" } else { "上" }),
            Self::Type { text } => format!("输入“{text}”"),
            Self::Hotkey { keys } => format!("按 {keys}"),
            Self::OpenApp { name } => format!("打开程序“{name}”"),
            Self::Pause { ms } => format!("暂停 {} 秒", *ms as f64 / 1000.0),
            Self::Wait { on: WaitFor::Screen } => "等画面停稳".into(),
            Self::Wait { on: WaitFor::Again(_) } => "继续看画面".into(),
            Self::Wait { .. } => "等待".into(),
            Self::AskConfirm { what, .. } => format!("请求确认：{what}"),
            Self::SwitchDisplay { screen } => format!("切换到屏幕 {screen}"),
            Self::LookBack { .. } => "查看之前的画面".into(),
            Self::PastDays { .. } => "查看使用记录".into(),
            Self::Remember => "修改自定义指令".into(),
            Self::LookCloser { parts } if parts.is_empty() => "请求清晰截图".into(),
            Self::LookCloser { .. } => "放大局部".into(),
            Self::Watch { .. } => "留意一处的变化".into(),
            Self::Task { name, .. } => name.as_ref().map_or("隐藏任务名".into(), |n| format!("任务“{n}”")),
            Self::TakeNote { text } => format!("记下：{text}"),
            Self::Reply { text, .. } => format!("回复：{text}"),
            Self::Draw { pen, text, .. } => {
                let what = ["画圈", "画框", "画箭头", "画线"][*pen as usize];
                if text.is_empty() { what.into() } else { format!("{what}“{}”", text.replace('\n', " / ")) }
            }
            Self::Label { text, .. } => format!("标注“{}”", text.replace('\n', " / ")),
            Self::EditText { line, text, .. } if text.is_empty() => format!("去掉第 {line} 行字"),
            Self::EditText { line, text, .. } => format!("把第 {line} 行改成“{text}”"),
            Self::MoveMark { .. } => "移动标注".into(),
            Self::Erase { id, .. } if id == "all" => "清除全部标注".into(),
            Self::Erase { .. } => "清除标注".into(),
            Self::Restyle { .. } => "修改标注样式".into(),
            Self::Done => "完成".into(),
        }
    }

    /// One-line form for the task log the model reads.
    pub fn describe(&self) -> String {
        match self {
            Self::Click { x, y } => format!("click({x}, {y})"),
            Self::DoubleClick { x, y } => format!("double_click({x}, {y})"),
            Self::RightClick { x, y } => format!("right_click({x}, {y})"),
            Self::ClickText { way, text } => format!("{}({text:?})", ["click_text", "double_click_text", "right_click_text"][*way as usize]),
            Self::Move { x, y } => format!("move({x}, {y})"),
            Self::Drag { x, y, to } => format!("drag({x}, {y} -> {}, {})", to.0, to.1),
            Self::Hold { keys } => format!("hold({keys})"),
            Self::Release => "release".into(),
            Self::Scroll { x, y, down, notches } => format!("scroll({x}, {y}, {}, {notches})", if *down { "down" } else { "up" }),
            Self::Type { text } => format!("type_text({text:?})"),
            Self::Hotkey { keys } => format!("hotkey({keys})"),
            Self::OpenApp { name } => format!("open_app({name:?})"),
            Self::Pause { ms } => format!("pause({ms})"),
            Self::Wait { on: WaitFor::Again(ms) } => format!("{LOOK_AGAIN}({ms})"),
            Self::Wait { on } => format!("wait({on:?})"),
            Self::AskConfirm { what, .. } => format!("ask_confirm({what:?})"),
            Self::SwitchDisplay { screen } => format!("switch_display({screen})"),
            Self::LookBack { pages } => format!("look_back({})", pages.iter().map(i32::to_string).collect::<Vec<_>>().join(", ")),
            Self::PastDays { from, to } => format!("past_days({from} to {to})"),
            Self::Remember => "remember".into(),
            Self::LookCloser { parts } if parts.is_empty() => "look_closer".into(),
            Self::LookCloser { parts } => format!("look_closer({})", parts.iter().map(|[x, y, a, b]| format!("{x}, {y} to {a}, {b}")).collect::<Vec<_>>().join("; ")),
            Self::Watch { part: [x, y, a, b] } => format!("watch({x}, {y} to {a}, {b})"),
            Self::Task { name, lasting } => name.as_ref().map_or("task(null)".into(), |n| format!("task({n:?}{})", if *lasting { ", lasting" } else { "" })),
            Self::TakeNote { text } => format!("take_note({text:?})"),
            Self::Reply { text, finished, .. } => format!("reply({text:?}, finished={finished})"),
            Self::Draw { id, pen, text, points, .. } => {
                let points: Vec<String> = points.iter().map(|(x, y)| format!("({x}, {y})")).collect();
                let text = if text.is_empty() { String::new() } else { format!("{text:?}, ") };
                format!("draw({id:?}, {}, {text}{})", pen.name(), points.join(" "))
            }
            Self::Label { id, x, y, text, .. } => format!("label({id:?}, {x}, {y}, {text:?})"),
            Self::EditText { id, line, text } => format!("edit_text({id:?}, line {line}, {text:?})"),
            Self::MoveMark { id, x, y } => format!("move_mark({id:?}, {x}, {y})"),
            Self::Erase { id, .. } => format!("erase({id:?})"),
            Self::Restyle { id, .. } => format!("restyle({id:?})"),
            Self::Done => "done".into(),
        }
    }
}

/// What is known of a JSON object that is still being written.
#[derive(Debug, Default)]
pub struct Fields {
    /// Fields whose values are complete.
    pub closed: Map<String, Value>,
    /// The field being written now: the text so far, or the complete items of a list.
    pub open: Option<(String, Value)>,
}

/// End (exclusive) of the string starting at the quote `i`, if it is closed.
fn string_end(b: &[u8], i: usize) -> Option<usize> {
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b'\\' => j += 2,
            b'"' => return Some(j + 1),
            _ => j += 1,
        }
    }
    None
}

/// End (exclusive) of the value starting at `i`, if it is complete. A number is complete only once something follows it.
fn value_end(b: &[u8], i: usize) -> Option<usize> {
    match *b.get(i)? {
        b'"' => string_end(b, i),
        b'[' | b'{' => {
            let (mut depth, mut j) = (0, i);
            while j < b.len() {
                match b[j] {
                    b'"' => {
                        j = string_end(b, j)?;
                        continue;
                    }
                    b'[' | b'{' => depth += 1,
                    b']' | b'}' if depth == 1 => return Some(j + 1),
                    b']' | b'}' => depth -= 1,
                    _ => {}
                }
                j += 1;
            }
            None
        }
        _ => b[i..].iter().position(|c| matches!(c, b',' | b']' | b'}')).map(|p| i + p),
    }
}

/// The readable part of a value that is not complete yet: text up to here, or the list items that are complete.
fn so_far(s: &str) -> Option<Value> {
    match s.as_bytes().first()? {
        b'"' => {
            // an escape may be cut in the middle, and one emoji can take two of them
            let mut end = s.len();
            for _ in 0..3 {
                if let Ok(v) = serde_json::from_str::<String>(&format!("{}\"", &s[..end])) {
                    return Some(Value::String(v));
                }
                end = s[..end].rfind('\\')?;
            }
            None
        }
        b'[' => {
            let (b, mut i, mut items) = (s.as_bytes(), 1, vec![]);
            loop {
                while i < b.len() && (b[i] == b',' || b[i].is_ascii_whitespace()) {
                    i += 1;
                }
                let Some(end) = value_end(b, i) else { return Some(Value::Array(items)) };
                items.push(serde_json::from_str(s[i..end].trim()).ok()?);
                i = end;
            }
        }
        _ => None,
    }
}

/// Read a JSON object that may end anywhere.
pub fn fields(s: &str) -> Fields {
    let (b, mut i, mut out) = (s.as_bytes(), 0, Fields::default());
    loop {
        while i < b.len() && b[i] != b'"' {
            i += 1;
        }
        let Some(k_end) = (i < b.len()).then(|| string_end(b, i)).flatten() else { return out };
        let Ok(key) = serde_json::from_str::<String>(&s[i..k_end]) else { return out };
        i = k_end;
        while i < b.len() && (b[i] == b':' || b[i].is_ascii_whitespace()) {
            i += 1;
        }
        if i >= b.len() {
            return out;
        }
        let Some(end) = value_end(b, i) else {
            out.open = so_far(&s[i..]).map(|v| (key, v));
            return out;
        };
        let Ok(v) = serde_json::from_str(s[i..end].trim()) else { return out };
        out.closed.insert(key, v);
        i = end;
    }
}

/// How long is waited for what a step opens or loads, in seconds, wherever a text says so.
fn how_long(about: &str, short: bool) -> String {
    let s = Settle::after_a_step(Duration::ZERO, short);
    let seconds = |d: Duration| ((d.as_millis() as f64 / 100.0).round() / 10.0).to_string();
    about.replace("{first}", &seconds(s.first)).replace("{most}", &seconds(s.max))
}

/// What each function is for is written in tools.toml. For marks and answers the points or the text come last, so drawing and writing can
/// start while they arrive.
pub fn tools(p: &Prompts, case: Case) -> Value {
    let int = json!({"type": "integer"});
    let string = json!({"type": "string"});
    let maybe = json!({"type": ["integer", "null"]});
    let color = json!({"type": "string", "enum": annotate::COLORS});
    let plate = json!({"type": "string", "enum": annotate::PLATES});
    let size = json!({"type": "string", "enum": annotate::SIZES});
    let stay = json!({"type": "string", "enum": annotate::STAYS, "description": p.tool("stay")});
    let mark = json!({"type": "string", "description": p.tool("mark_id")});
    // on which picture a place is comes before the place, so that nobody has to wait for it
    let on = json!({"type": "integer", "description": p.tool("on")});
    let placed = |props: Value| {
        let mut all = Map::new();
        for (k, v) in props.as_object().expect("object") {
            if case.parts && ["x", "points"].contains(&k.as_str()) {
                all.insert("on".into(), on.clone());
            }
            all.insert(k.clone(), v.clone());
        }
        Value::Object(all)
    };
    let xy = placed(json!({"x": int, "y": int}));
    // a model that finds small things only at the second look says what it is after, and whether it is small. In words first: that alone
    // makes it hit more often
    let pressed = if case.parts {
        let mut all = Map::from_iter([("target".to_string(), json!({"type": "string", "description": p.tool("target")}))]);
        let mut more = |k: &str, on: bool, v: Value| drop(on.then(|| all.insert(k.into(), v)));
        more("text", case.words, json!({"type": "string", "description": p.tool("target_text")}));
        more("small", case.twice, json!({"type": "boolean", "description": p.tool("small")}));
        more("on", true, on.clone());
        more("x", true, int.clone());
        more("y", true, int.clone());
        Value::Object(all)
    } else {
        xy.clone()
    };
    let f = |name: &str, props: Value| {
        let required: Vec<_> = props.as_object().unwrap().keys().cloned().collect();
        json!({"type": "function", "name": name, "description": p.tool(name), "strict": true,
            "parameters": {"type": "object", "properties": props, "required": required, "additionalProperties": false}})
    };
    let mut steps: Vec<Value> = STEPS.iter().filter(|&&name| name != WATCH || case.film).map(|&name| {
        let fields = match name {
            "scroll" => json!({"x": int, "y": int, "direction": {"type": "string", "enum": ["up", "down"]}, "notches": int}),
            // what is looked at before every press has to have a name
            "drag" if case.precise => placed(json!({"target": {"type": ["string", "null"], "description": p.tool("grabbed")}, "x": int, "y": int, "to_x": int, "to_y": int})),
            "hold" if case.precise => json!({"keys": string, "target": {"type": ["string", "null"], "description": p.tool("grabbed")}}),
            "drag" => placed(json!({"x": int, "y": int, "to_x": int, "to_y": int})),
            WATCH => json!({"x": int, "y": int, "to_x": int, "to_y": int}),
            "type_text" | "take_note" => json!({"text": string}),
            "hotkey" | "hold" => json!({"keys": string}),
            "open_app" => json!({"name": string}),
            // only where everything that is said reaches the model as long as the task goes on
            "task" if case.open_task && !case.whole => json!({"name": {"type": ["string", "null"]}, "lasting": {"type": "boolean", "description": p.tool("task_lasting")}}),
            "task" => json!({"name": {"type": ["string", "null"]}}),
            "pause" | LOOK_AGAIN => json!({"ms": int}),
            "release" | "wait" => json!({}),
            "move" => xy.clone(),
            _ => pressed.clone(),
        };
        // what kind of step it is comes first, so that it can be begun while the next ones are still on their way
        let mut props = Map::from_iter([("do".to_string(), json!({"type": "string", "enum": [name]}))]);
        props.extend(fields.as_object().expect("object").clone());
        let required: Vec<_> = props.keys().cloned().collect();
        // the function `wait` can wait for more than the step can
        let about = if name == "wait" { how_long(p.tool("act_wait"), case.short_wait) } else { p.tool(name).into() };
        json!({"type": "object", "description": about, "properties": props, "required": required, "additionalProperties": false})
    }).collect();
    if case.wipe_step {
        // the marks go first, so it is offered first
        steps.insert(0, json!({"type": "object", "description": p.tool("act_erase"), "properties": {"do": {"type": "string", "enum": ["erase"]}, "id": mark}, "required": ["do", "id"], "additionalProperties": false}));
    }
    let mut act = f(ACT, json!({"steps": {"type": "array", "items": {"anyOf": steps}}}));
    if case.film {
        act["description"] = json!(format!("{}{}", p.tool(ACT), p.tool("act_film")));
    }
    // the steps are written as plain text then, and that everything is done as well
    let mut all = if case.lines { vec![] } else { vec![act] };
    if case.parts {
        let part = json!({"type": "object", "properties": {"x": int, "y": int, "to_x": int, "to_y": int}, "required": ["x", "y", "to_x", "to_y"], "additionalProperties": false});
        let mut look = f("look_closer", json!({"parts": {"type": "array", "items": part}}));
        if case.twice {
            look["description"] = json!(format!("{}{}", p.tool("look_closer"), p.tool("look_closer_second_look")));
        }
        all.push(look);
    } else if case.small {
        all.push(f("look_closer", json!({})));
    }
    all.extend([
        f("draw", placed(json!({"id": mark, "shape": {"type": "string", "enum": ["line", "arrow", "circle", "box"]},
            "text": {"type": ["string", "null"], "description": p.tool("draw_text")},
            "color": color, "fill": plate, "stay": stay,
            "points": {"type": "array", "items": {"type": "array", "items": int}, "description": p.tool("draw_points")}}))),
        f("label", placed(json!({"id": mark, "x": int, "y": int,
            "with": {"type": ["string", "null"], "description": p.tool("label_with")},
            "size": size, "color": color, "plate": plate, "stay": stay,
            "text": {"type": "string", "description": p.tool("label_text")}}))),
        f("edit_text", json!({"id": mark, "line": int, "text": string})),
        f("move_mark", json!({"id": mark, "x": int, "y": int})),
        f("restyle", json!({"id": mark, "size": size, "color": color, "plate": plate})),
        f("erase", json!({"id": mark})),
        f("wait", json!({"for": {"type": "string", "enum": ["user", "step", "screen"]}})),
    ]);
    if case.lines && let Some(w) = all.iter_mut().find(|f| f["name"] == "wait") {
        // for the screen there is a line of text; with the function as well it says everything twice
        w["description"] = json!(p.tool("wait_lines"));
        w["parameters"]["properties"]["for"]["enum"] = json!(["user", "step"]);
    }
    if case.wipe_step {
        all.retain(|f| f["name"] != "erase");
    }
    if case.screens {
        all.push(f("switch_display", json!({"screen": int})));
    }
    all.push(f("look_back", json!({"pages": {"type": "array", "items": int}})));
    if case.records {
        all.push(f("past_days", json!({"from": string, "to": string})));
    }
    if case.memory {
        all.push(f("remember", json!({})));
    }
    if case.ask_first {
        all.push(f("ask_confirm", if case.lines { json!({"what": string, "then": {"type": "string", "description": p.tool("ask_confirm_then")}}) } else { json!({"what": string}) }));
    }
    all.push(f("reply", json!({"x": maybe, "y": maybe, "size": size, "color": color, "plate": plate, "stay": stay,
        "text": {"type": "string", "description": p.tool("reply_text")}, "finished": {"type": "boolean"}})));
    if !case.lines {
        all.push(f("done", json!({})));
    }
    json!(all)
}

/// What a second look at a place is answered with.
pub fn second_look_tools(p: &Prompts) -> Value {
    let int = json!({"type": "integer"});
    let f = |name: &str, props: Value, required: Value| {
        json!({"type": "function", "name": name, "description": p.tool(&format!("second_{name}")), "strict": true,
            "parameters": {"type": "object", "properties": props, "required": required, "additionalProperties": false}})
    };
    json!([f(POINT, json!({"x": int, "y": int}), json!(["x", "y"])), f("not_here", json!({}), json!([]))])
}

/// What the user's lasting wishes are answered with: lines to take away, by their numbers, and lines to add. What is not named stays as it is.
pub fn wish_tools(p: &Prompts) -> Value {
    let list = |of: &str| json!({"type": "array", "items": {"type": of}});
    json!([{"type": "function", "name": "change", "description": p.tool("change"), "strict": true,
        "parameters": {"type": "object", "properties": {"remove": list("integer"), "add": list("string")}, "required": ["remove", "add"], "additionalProperties": false}}])
}

/// The steps of a list that is still arriving: the text of each, and whether it is complete.
pub fn steps(args: &str) -> Vec<(&str, bool)> {
    let (b, mut out) = (args.as_bytes(), vec![]);
    let Some(mut i) = args.find('[') else { return out };
    while let Some(start) = b[i..].iter().position(|&c| c == b'{').map(|p| i + p) {
        match value_end(b, start) {
            Some(end) => {
                out.push((&args[start..end], true));
                i = end;
            }
            None => {
                out.push((&args[start..], false));
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_comes_with_what_to_do_after_a_yes() {
        let read = |then: &str| match Action::from_fields("ask_confirm", json!({"what": "发送", "then": then}).as_object().unwrap()) {
            Some(Action::AskConfirm { then, .. }) => then,
            a => panic!("{a:?}"),
        };
        assert_eq!(read("click 640 410\nwait"), [Action::Click { x: 640, y: 410 }]);
        assert_eq!(read("click 1 2\n然后看看\nclick 3 4"), [Action::Click { x: 1, y: 2 }], "what comes after a line that nobody can read relies on it");
        assert!(read("").is_empty() && matches!(Action::from_fields("ask_confirm", json!({"what": "发送"}).as_object().unwrap()), Some(Action::AskConfirm { .. })));
    }

    #[test]
    fn steps_in_plain_text() {
        let told = |s: &str| Action::from_line(s).map_or("?".into(), |a| a.describe());
        for (line, step) in [("click 12 34", "click(12, 34)"), ("- double 1, 2", "double_click(1, 2)"), ("right “重命名”", "right_click_text(\"重命名\")"), ("click \"demo-app\"", "click_text(\"demo-app\")"), ("click \"关闭续费\" | “管理续费”", "click_text(\"关闭续费|管理续费\")"),
            ("drag 1 2 3 4", "drag(1, 2 -> 3, 4)"), ("scroll 5 6 up 3", "scroll(5, 6, up, 3)"), ("type a 1\\nb", "type_text(\"a 1\\nb\")"), ("key Ctrl+L", "hotkey(ctrl+l)"), ("open 记事本", "open_app(\"记事本\")"),
            ("pause 300", "pause(300)"), ("wait", "wait(Screen)"), ("wait then ?", "wait(Screen)"), ("wait then type 5", "wait(Screen)"), ("wait then \"7\" | \"1月7日\"", "click_text(\"7|1月7日\")"), ("wait then click “名称”", "click_text(\"名称\")"), ("look_again 800", "look_again(800)"), ("task -", "task(null)"), ("task 开会翻译 lasting", "task(\"开会翻译\", lasting)"), ("note 第一家 30 元", "take_note(\"第一家 30 元\")"), ("erase all", "erase(\"all\")"), ("done", "done")] {
            assert_eq!(told(line), step);
        }
        assert!(["look_again", "click", "click 5", "click \"\"", "type", "key nonsense+x", "好的，马上", ""].iter().all(|s| told(s) == "?"));
    }

    #[test]
    fn partial_arguments() {
        let f = |s| Value::Object(fields(s).closed);
        assert_eq!(f(r#"{"x": 12"#), json!({}), "the number may still grow");
        assert_eq!(f(r#"{"x": 12, "y": 3"#), json!({"x": 12}));
        assert_eq!(f(r#"{"x":12,"y":340,"no"#), json!({"x": 12, "y": 340}));
        assert_eq!(f(r#"{"text":"a\"b"#), json!({}));
        assert_eq!(f(r#"{"text":"a\"b\\","note":"开始"#), json!({"text": "a\"b\\"}));
        assert_eq!(f(r#"{"text":"记事本","note":"开始菜单"}"#), json!({"text": "记事本", "note": "开始菜单"}));
        assert_eq!(f(""), json!({}));
        assert_eq!(f(r#"{"text":"a\"#), json!({}), "cut inside an escape");
    }

    #[test]
    fn step_starts_before_its_last_bracket() {
        let f = fields(r#"{"x":12,"y":340}"#).closed;
        assert_eq!(Action::from_fields("click", &f), Some(Action::Click { x: 12, y: 340 }));
        assert_eq!(Action::from_fields("click", &fields(r#"{"x":12,"y":34"#).closed), None, "the number may still grow");
        assert_eq!(Action::from_fields("scroll", &f), None);
        assert_eq!(Action::from_fields("format_disk", &f), None);
    }

    #[test]
    fn dragging_and_holding() {
        let f = |name: &str, s: &str| Action::from_fields(name, &fields(s).closed);
        let d = f("drag", r#"{"x":1,"y":2,"to_x":30,"to_y":40}"#).unwrap();
        assert_eq!((d.point(), d.presses(), d.by_hand(), d.describe()), (Some((1, 2)), true, true, "drag(1, 2 -> 30, 40)".into()));
        assert_eq!(d.with_points(|(x, y)| (x * 2, y * 2)), Action::Drag { x: 2, y: 4, to: (60, 80) });
        assert_eq!(f("drag", r#"{"x":1,"y":2,"to_x":30"#), None, "not before it is known where to");
        let h = f("hold", r#"{"keys":"shift"}"#).unwrap();
        assert!(h.by_hand() && h.point().is_none() && h.label() == "按住 shift" && f("release", "{}") == Some(Action::Release));
        assert_eq!(f("hold", r#"{"keys":"mouse_left"}"#).unwrap().label(), "按住鼠标左键");
        assert_eq!(f("wait", r#"{"for":"step"}"#), Some(Action::Wait { on: WaitFor::Step }));
        let again = |ms: &str| f("look_again", &format!(r#"{{"do":"look_again","ms":{ms}}}"#)).unwrap();
        assert_eq!([again("800"), again("-5"), again("99999999999")], [800, 0, 600_000].map(|ms| Action::Wait { on: WaitFor::Again(ms) }));
        assert!(again("800").by_hand() && is_step(&again("800").name()) && ends_the_answer(&again("800").name()), "there is nothing to do until the next picture");
    }

    #[test]
    fn names_and_notes() {
        let f = |name: &str, s: &str| Action::from_fields(name, &fields(s).closed).unwrap();
        let a = f("task", r#"{"name":"查申请方法"}"#);
        assert!(a.private() && !a.by_hand() && !a.is_mark() && aside(&a.name()) && a.describe() == "task(\"查申请方法\")");
        assert_eq!(f("task", r#"{"name":null}"#), Action::Task { name: None, lasting: false });
        assert!(matches!(f("task", r#"{"name":"听会议","lasting":true}"#), Action::Task { lasting: true, .. }));
        assert!(aside(&f("take_note", r#"{"text":"官网没有写"}"#).name()) && !aside("click"));
        assert!(ends_the_answer(&f("look_closer", "{}").name()), "what comes next depends on that picture");
    }

    #[test]
    fn looking_up_and_remembering() {
        let f = |name: &str, s: &str| Action::from_fields(name, &fields(s).closed);
        let a = f("past_days", r#"{"from":"2026-12-25","to":"2026-12-26"}"#).unwrap();
        assert!(ends_the_answer(&a.name()) && !a.by_hand() && !a.private() && a.describe() == "past_days(2026-12-25 to 2026-12-26)", "what it says is needed first");
        assert_eq!(f("past_days", r#"{"from":"2026-12-25""#), None);
        let r = f("remember", "{}").unwrap();
        assert!(aside(&r.name()) && !ends_the_answer(&r.name()) && !r.is_mark() && !r.by_hand());
        // nothing the model writes can end up in what is kept
        let p = &Prompts::default();
        let all = tools(p, Case { memory: true, records: true, ..Case::default() });
        let of = |name: &str| all.as_array().unwrap().iter().find(|t| t["name"] == name).unwrap()["parameters"]["properties"].as_object().unwrap().len();
        assert_eq!((of("remember"), of("past_days")), (0, 2));
        assert_eq!(wish_tools(p)[0]["parameters"]["required"], json!(["remove", "add"]));
        assert!(["remember", "past_days", "change"].iter().all(|n| !p.tool(n).is_empty()));
    }

    #[test]
    fn the_model_is_told_how_long_is_waited() {
        use crate::prompts::Prompts;
        let text = "{first} 秒，最多 {most} 秒";
        assert_eq!((how_long(text, false), how_long(text, true)), ("1.5 秒，最多 2.5 秒".into(), "0.8 秒，最多 1 秒".into()));
        assert_eq!(how_long("大约 1.5 秒", true), "大约 1.5 秒", "whoever has written it anew keeps the own words");
        for short in [false, true] {
            let all = tools(&Prompts::default(), Case { short_wait: short, ..Case::default() }).to_string();
            assert!(!all.contains("{first}") && !all.contains("{most}") && all.contains(if short { "大约 0.8 秒" } else { "大约 1.5 秒" }));
        }
    }

    #[test]
    fn a_list_of_steps_is_read_as_it_arrives() {
        let all = r#"{"steps":[{"do":"click","x":1,"y":2},{"do":"type_text","text":"a}]{\"[b"}, {"do":"pause","ms":30}]}"#;
        let whole = [r#"{"do":"click","x":1,"y":2}"#, r#"{"do":"type_text","text":"a}]{\"[b"}"#, r#"{"do":"pause","ms":30}"#];
        assert_eq!(steps(all), whole.map(|s| (s, true)));
        for n in 0..all.len() {
            let part = steps(&all[..n]);
            assert!(part.iter().enumerate().all(|(i, (s, done))| if *done { *s == whole[i] } else { whole[i].starts_with(s) && i + 1 == part.len() }), "{part:?}");
        }
        assert!(steps("").is_empty() && steps(r#"{"steps":[]}"#).is_empty());
    }

    #[test]
    fn a_reply_needs_its_whole_text() {
        let head = r#"{"x":null,"y":null,"size":"auto","color":"auto","plate":"auto","stay":"long","text":"最便宜的是 SD"#;
        assert_eq!(Action::from_fields("reply", &fields(head).closed), None);
        let r = Action::from_fields("reply", &fields(&format!("{head}XL\",\"finished\":true}}")).closed).unwrap();
        assert_eq!(r, Action::Reply { near: None, look: Look::default(), stay: Stay::Long, text: "最便宜的是 SDXL".into(), finished: true });
        assert!(r.private(), "the answer may contain what is on the user's screen");
        assert_eq!(r.label(), "回复：最便宜的是 SDXL");
    }

    #[test]
    fn lists_are_read_item_by_item() {
        let open = |s| fields(s).open.map(|(k, v)| (k, v.to_string()));
        assert_eq!(open(r#"{"id":"c1","points":[[10,2"#), Some(("points".into(), "[]".into())));
        assert_eq!(open(r#"{"id":"c1","points":[[10, 20], [30"#), Some(("points".into(), "[[10,20]]".into())));
        assert_eq!(open(r#"{"points":[[10,20],[30,40]"#), Some(("points".into(), "[[10,20],[30,40]]".into())));
        let whole = fields(r#"{"points":[[10,20],[30,40]],"note":"x"}"#);
        assert_eq!(whole.closed["points"], json!([[10, 20], [30, 40]]));
        assert_eq!(whole.closed["note"], "x", "what follows a list is read too");
        assert!(whole.open.is_none());
        assert_eq!(fields(r#"{"a":[],"b":{"c":"]}"},"d":1}"#).closed.len(), 3, "brackets inside strings do not count");
    }

    #[test]
    fn text_is_read_while_it_arrives() {
        let open = |s| fields(s).open.map(|(_, v)| v.as_str().unwrap().to_string());
        assert_eq!(open(r#"{"text":"最便"#).as_deref(), Some("最便"));
        assert_eq!(open(r#"{"text":"a\nb\"#).as_deref(), Some("a\nb"), "cut inside an escape");
        assert_eq!(open(r#"{"text":"a\\\"#).as_deref(), Some("a\\"));
        assert_eq!(open(r#"{"text":"好\ud83d\ude0"#).as_deref(), Some("好"), "half an emoji");
        assert_eq!(open(r#"{"text":"好\ud83d\ude00"#).as_deref(), Some("好😀"));
        assert_eq!(open(r#"{"x":12"#), None, "a number may still grow");
    }

    #[test]
    fn marks_start_before_their_arguments_are_complete() {
        let grow = |n: &str, s: &str| Action::growing(n, &fields(s));
        let head = r#"{"id":"u1","shape":"line","text":null,"color":"red","fill":"auto","stay":"keep","points":[[1,2],[3,4]"#;
        assert_eq!(grow("draw", &head[..head.len() - 1]), None, "one point is nothing to draw");
        let look = Look { color: annotate::color("red"), ..Look::default() };
        let draw = |points: Vec<(i32, i32)>| Action::Draw { id: "u1".into(), pen: Pen::Line, look, stay: Stay::Keep, text: String::new(), points };
        assert_eq!(grow("draw", head), Some(draw(vec![(1, 2), (3, 4)])));
        assert_eq!(Action::from_fields("draw", &fields(&format!("{head},[5,6]]}}")).closed), Some(draw(vec![(1, 2), (3, 4), (5, 6)])));
        let style = r#""size":"large","color":"auto","plate":"none","stay":"short","text":"#;
        let l = grow("label", &format!(r#"{{"id":"t1","x":5,"y":6,"with":"c1",{style}"点这"#));
        assert!(matches!(l, Some(Action::Label { x: 5, text, with, look, .. }) if text == "点这" && with.as_deref() == Some("c1") && look.plate == Some(None)));
        assert_eq!(grow("label", &format!(r#"{{"id":"t1","x":5,"y":6,"with":null,{style}""#)), None, "no letter yet");
        let r = grow("reply", &format!(r#"{{"x":null,"y":null,{style}"最"#));
        assert!(matches!(r, Some(Action::Reply { near: None, text, finished: false, .. }) if text == "最"));
        assert!(matches!(grow("reply", &format!(r#"{{"x":7,"y":8,{style}"最"#)), Some(Action::Reply { near: Some((7, 8)), .. })));
        assert_eq!(grow("type_text", r#"{"text":"abc"#), None, "typing needs the whole text");
        assert_eq!(grow("click", r#"{"x":1,"y":2,"note":"a"#), None);
        assert_eq!(Action::from_fields("draw", &fields(r#"{"id":"a","shape":"spiral","text":null,"color":"auto","fill":"auto","stay":"keep","points":[]}"#).closed), None);
    }

    #[test]
    fn marks_describe_themselves() {
        let f = |name: &str, s: &str| Action::from_fields(name, &fields(s).closed).unwrap();
        let draw = |text: &str| format!(r#"{{"id":"c1","shape":"box","text":{text},"color":"red","fill":"auto","stay":"keep","points":[[1,2],[3,4]]}}"#);
        let a = f("draw", &draw("null"));
        assert_eq!((a.describe().as_str(), a.label().as_str()), ("draw(\"c1\", box, (1, 2) (3, 4))", "画框"));
        assert!(a.is_mark() && a.point().is_none(), "the pointer does not go there");
        let a = f("draw", &draw("\"模型\""));
        assert_eq!((a.describe().as_str(), a.label().as_str()), ("draw(\"c1\", box, \"模型\", (1, 2) (3, 4))", "画框“模型”"));
        let e = f("edit_text", r#"{"id":"r1","line":2,"text":"改好了"}"#);
        assert_eq!(e.describe(), "edit_text(\"r1\", line 2, \"改好了\")");
        assert!(e.is_mark() && e.private() && a.private(), "text on the screen stays out of the log file");
        assert_eq!(f("erase", r#"{"id":"all"}"#), Action::Erase { id: "all".into() });
        assert_eq!(f("erase", r#"{"id":"all"}"#).label(), "清除全部标注");
        assert!(f("restyle", r#"{"id":"all","size":"large","color":"red","plate":"auto"}"#).is_mark());
        let m = f("move_mark", r#"{"id":"r1","x":5,"y":6}"#);
        assert!(m.is_mark() && m.point().is_none() && m.describe() == "move_mark(\"r1\", 5, 6)", "not a step of the mouse");
        assert!(!Action::Done.is_mark() && !Action::Move { x: 1, y: 1 }.presses());
    }

    #[test]
    fn tool_schemas_are_strict() {
        let p = &Prompts::default();
        let case = |on: bool| Case { screens: on, small: on, ask_first: on, film: on, memory: on, records: on, ..Case::default() };
        let names = |on| tools(p, case(on)).as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert!(!names(false).contains(&"switch_display".into()), "nothing to switch with one display");
        assert!(!names(false).contains(&"ask_confirm".into()), "switched off by the user");
        assert_eq!(names(true).len(), names(false).len() + 5);
        assert_eq!(names(true).last().unwrap(), "done");
        for n in ["reply", "draw", "label", "edit_text", "move_mark", "erase", "restyle"] {
            assert!(names(false).contains(&n.into()), "{n}");
        }
        // where wiping is a step, it is no function of its own, and it comes first
        let wiping = tools(p, Case { wipe_step: true, ..case(false) });
        assert!(wiping.as_array().unwrap().iter().all(|t| t["name"] != "erase") && wiping.as_array().unwrap().len() == names(false).len() - 1);
        let first = &wiping[0]["parameters"]["properties"]["steps"]["items"]["anyOf"][0];
        assert_eq!((&first["properties"]["do"]["enum"][0], &first["required"]), (&json!("erase"), &json!(["do", "id"])));
        fn described(v: &Value) {
            match v {
                Value::Object(o) => {
                    assert!(o.get("description").is_none_or(|d| !d.as_str().is_some_and(str::is_empty)), "{v}");
                    o.values().for_each(described);
                }
                Value::Array(a) => a.iter().for_each(described),
                _ => {}
            }
        }
        for t in tools(p, case(true)).as_array().unwrap() {
            let p = &t["parameters"];
            assert_eq!(p["required"].as_array().unwrap().len(), p["properties"].as_object().unwrap().len(), "{}", t["name"]);
            assert_eq!(t["strict"], true);
            described(t);
        }
        // that something was agreed on for good matters only where everything that is said is heard meanwhile
        let task = |open_task, whole| tools(p, Case { open_task, whole, ..case(false) })[0]["parameters"]["properties"]["steps"]["items"]["anyOf"].as_array().unwrap().iter().find(|s| s["properties"]["do"]["enum"][0] == "task").unwrap()["required"].clone();
        assert_eq!([task(true, false), task(true, true), task(false, false)], [json!(["do", "name", "lasting"]), json!(["do", "name"]), json!(["do", "name"])]);
        let all = tools(p, case(true));
        assert_eq!(all[0]["name"], ACT);
        let kinds = all[0]["parameters"]["properties"]["steps"]["items"]["anyOf"].as_array().unwrap();
        assert_eq!(kinds.iter().map(|k| k["properties"]["do"]["enum"][0].as_str().unwrap()).collect::<Vec<_>>(), STEPS);
        // with steps in plain text there is no function that says the same
        let plain = tools(p, Case { lines: true, ..case(true) });
        let find = |n: &str| plain.as_array().unwrap().iter().find(|t| t["name"] == n).cloned();
        assert!(find(ACT).is_none() && find("done").is_none() && find("reply").is_some());
        assert_eq!(find("wait").unwrap()["parameters"]["properties"]["for"]["enum"], json!(["user", "step"]));
        assert_eq!(kinds[0]["required"], json!(["do", "x", "y"]), "nothing that the executor would not need");
        let both: Vec<_> = names(true).into_iter().filter(|n| STEPS.contains(&n.as_str())).collect();
        assert_eq!(both, ["wait"], "one way to say it, but waiting comes after some steps or by itself, and then also for the user");
        // whoever can have parts enlarged says what it presses, before it says where
        let d = &Prompts::of(crate::config::Api::DeepSeek);
        let needs = |twice, i: usize| tools(d, Case { parts: true, twice, ..case(false) })[0]["parameters"]["properties"]["steps"]["items"]["anyOf"][i]["required"].clone();
        assert!((0..3).all(|i| needs(true, i) == json!(["do", "target", "small", "on", "x", "y"]) && needs(false, i) == json!(["do", "target", "on", "x", "y"])));
        assert_eq!(needs(true, 3), json!(["do", "on", "x", "y"]));
        described(&tools(d, Case { parts: true, twice: true, ..case(true) }));
        // what is looked at before every press needs a name, also where something is dragged from; otherwise nobody is asked for it
        let precise = |on, i: usize| tools(d, Case { parts: true, precise: on, ..case(false) })[0]["parameters"]["properties"]["steps"]["items"]["anyOf"][i]["required"].clone();
        assert_eq!([precise(true, 4), precise(true, 5)], [json!(["do", "target", "on", "x", "y", "to_x", "to_y"]), json!(["do", "keys", "target"])]);
        assert_eq!([precise(false, 4), precise(false, 5)], [json!(["do", "on", "x", "y", "to_x", "to_y"]), json!(["do", "keys"])]);
        described(&tools(d, Case { parts: true, precise: true, ..case(true) }));
        // the words on it come before the place too, and only a click has them
        let words = |i: usize| tools(d, Case { parts: true, twice: true, words: true, ..case(false) })[0]["parameters"]["properties"]["steps"]["items"]["anyOf"][i]["required"].clone();
        assert!((0..3).all(|i| words(i) == json!(["do", "target", "text", "small", "on", "x", "y"])));
        assert_eq!(words(3), json!(["do", "on", "x", "y"]));
        described(&tools(d, Case { parts: true, twice: true, words: true, ..case(true) }));
        let p = d;
        assert!(second_look_tools(p).as_array().unwrap().iter().all(|t| t["strict"] == true && !t["description"].as_str().unwrap().is_empty()));
        // the part that takes longest comes last
        for (name, last) in [("draw", "points"), ("label", "text"), ("edit_text", "text")] {
            let all = tools(p, case(false));
            let t = all.as_array().unwrap().iter().find(|t| t["name"] == name).unwrap();
            assert_eq!(t["parameters"]["required"].as_array().unwrap().last().unwrap(), last);
        }
    }
}
