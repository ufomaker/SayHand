//! Finds out how to work with a service of which the user has only entered an address, a key and the name of a model: in which language it is
//! spoken to, what it does not take, whether the model sees pictures and calls functions, in which numbers it says where to press, how it is
//! kept from thinking long, and whether a line to it can be left open.
//!
//! All of that is seen from a few real questions with a picture made for it, like those it will get later. Nothing of the user's screen is in
//! them. What came of it is kept beside the address, so this is done once and again only when the address or the model changes.
use crate::auth::Auth;
use crate::action::POINT;
use crate::config::Api;
use crate::crops::{CLOSE, TRIED};
use crate::key::Safe;
use crate::prompts::Prompts;
use crate::ui::t;
use crate::vision::second_look;
use crate::wire::{self, Answering, BadAddress, Depth, Extra, Format, Manner, Service as Working, Talk};
pub use crate::offers::for_work as offers;
use crate::offers::{alike, models};
pub use crate::wire::Places;
use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

/// One question. Some think for long before the first word, and they are not told yet not to.
const PATIENCE: Duration = Duration::from_secs(90);
const LINE: Duration = Duration::from_secs(20);
/// Whatever happens, it is not asked more often than this.
const MOST: u32 = 24;

/// The size of the picture, which nobody makes smaller. The second time it is larger, `crops::TRIED`: small things are hit more often on such
/// a one, if it arrives as it is. Tried with DeepSeek on the buttons of a calculator: 32 of 35 instead of 19 on one of 1449x815.
const SIZE: (u32, u32) = (1067, 600);
/// Half the side of a block. All of this on the smaller picture.
const HALF: i32 = 26;
/// The blocks on it: what color they have, how it looks in blue, green and red, and where the middle is. Somebody who cannot see them would
/// guess at red, green and blue. In pixels and in thousandths the places lie far apart.
const BLOCKS: [(&str, [u8; 3], (i32, i32)); 3] = [("yellow", [0, 205, 250], (212, 118)), ("purple", [190, 40, 140], (871, 243)), (BLACK, [20, 20, 20], (498, 507))];
const BLACK: &str = "black";
const COLORS: [&str; 7] = ["red", "green", "blue", "yellow", "purple", "orange", "black"];

/// How to work with it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Found {
    /// Where questions go.
    pub address: String,
    pub manner: Manner,
    pub places: Places,
    /// The same on an enlarged part of the screen. What was found out before this was asked is found out anew.
    pub near: Places,
    /// It has hit all of the blocks.
    pub aims: bool,
    /// On the large picture as well: nobody has made that one smaller.
    pub large: bool,
    /// It thinks before it answers, whatever it is told.
    pub thinks: bool,
    /// A line can be left open, on which it remembers what was said.
    pub line: bool,
    /// How long an answer takes: see `pace`.
    pub ms: u64,
}

impl Found {
    pub fn service(&self) -> Working {
        Working::new(&self.address, self.manner.clone(), (self.places, self.large), self.thinks, self.ms).nearby(self.near)
    }

    /// What came of it, for whoever has asked for it.
    pub fn text(&self) -> String {
        let s = seconds(self.ms);
        match self {
            Self { aims: false, .. } => t("能用，但点得不准", "It works, but often misses what it clicks").into(),
            Self { thinks: true, .. } => t(format!("能用，但每步都会先想，约 {s} 秒"), format!("It works, but thinks before every step, about {s} s")),
            _ => t(format!("可以用，每步约 {s} 秒"), format!("It works, about {s} s a step")),
        }
    }
}

/// With one place behind the point as long as that matters.
pub fn seconds(ms: u64) -> String {
    let s = ms as f64 / 1000.0;
    if s < 9.95 { format!("{s:.1}") } else { format!("{s:.0}") }
}

/// The file with everything that was found out, beside the keys. There is no key in it.
const FILE: &str = "found.json";

/// Keep what was found out about this model at this address. `kind`: what it is used for.
pub fn keep_in(dir: &Path, kind: &str, url: &str, model: &str, found: &impl Serialize) -> Result<()> {
    // two at once: the later one would not know what the other has just written
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let path = dir.join(FILE);
    let mut all = everything(&path);
    all.insert(name(kind, url, model), serde_json::to_value(found)?);
    std::fs::create_dir_all(dir)?;
    // whoever reads it at this moment gets the old one or the new one, never half of it
    let part = path.with_extension("part");
    std::fs::write(&part, serde_json::to_string_pretty(&all)?)?;
    std::fs::rename(&part, &path).with_context(|| format!("无法写入 {}", path.display()))
}

/// None: nobody has tried it yet, or it was found out by a version that kept it in another way.
pub fn kept_in<T: serde::de::DeserializeOwned>(dir: &Path, kind: &str, url: &str, model: &str) -> Option<T> {
    serde_json::from_value(everything(&dir.join(FILE)).remove(&name(kind, url, model))?).ok()
}

fn everything(path: &Path) -> serde_json::Map<String, Value> {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn name(kind: &str, url: &str, model: &str) -> String {
    format!("{kind} {} {}", url.trim().trim_end_matches('/'), model.trim())
}

const WORKS: &str = "model";

/// Keep how to work with the model the user has entered.
pub fn keep(found: &Found, url: &str, model: &str) -> Result<()> {
    keep_in(Safe::usual().context("找不到用户文件夹")?.folder(), WORKS, url, model, found)
}

pub fn kept(url: &str, model: &str) -> Option<Found> {
    kept_in(Safe::usual()?.folder(), WORKS, url, model)
}

/// Why it cannot be used.
#[derive(Clone, Debug, PartialEq)]
pub enum Refusal {
    Address(BadAddress),
    /// With what the service says about it, for it may mean the subscription or the country.
    Key(String),
    Money,
    Busy,
    /// There is no model of that name; these are called something like it.
    NoModel(Vec<String>),
    /// It does not see pictures.
    Blind,
    /// It answers, but never calls a function.
    NoHands,
    Unreachable,
    /// Something is there, but none of the languages is spoken.
    NotAnApi,
    /// It is there, but has written down something else than what was said.
    Deaf,
    /// In the words of the service.
    Other(String),
}

/// So much of what a service says is read, and so much of that is shown: all of it, unless it is no sentence any more.
const READ: usize = 4000;
const SHOWN: usize = 500;

impl Refusal {
    pub fn text(&self) -> String {
        let s = String::from;
        match self {
            Self::Address(BadAddress::Unreadable) => s(t("地址无法识别", "The address can’t be read")),
            Self::Address(BadAddress::Open) => s(t("地址不是 https:// 开头，Key 和截图会被别人看到", "The address doesn’t start with https://, so others could read your key and screen")),
            Self::Address(BadAddress::Secret) => s(t("地址里带了 Key", "The address contains a key")),
            Self::Key(e) => said(t("Key 无效，或没有权限使用这个模型", "The key is invalid, or it may not use this model"), e),
            Self::Money => s(t("账户余额不足", "The account balance is empty")),
            Self::Busy => s(t("服务正忙，或请求太频繁", "The service is busy")),
            Self::NoModel(like) if like.is_empty() => s(t("没有这个模型", "There is no such model")),
            Self::NoModel(like) => format!("{}{}", t("没有这个模型。名字相近的有：", "There is no such model. Similar names: "), like.join(t("、", ", "))),
            Self::Blind => s(t("这个模型看不了图，不能用来操作电脑", "This model can’t see pictures, so it can’t work the computer")),
            Self::NoHands => s(t("能回答，但不会操作：它没有按要求调用工具", "It answers, but doesn’t call tools, so it can’t work the computer")),
            Self::Unreachable => s(t("连不上", "Can’t connect")),
            Self::NotAnApi => s(t("这个地址上没有找到能用的接口", "No usable API was found at this address")),
            Self::Deaf => s(t("能连上，但没听出字来", "It answers, but didn’t understand the test recording")),
            Self::Other(e) => said(t("服务拒绝了请求", "The service refused"), &words(e)),
        }
    }

    /// Which of the things the user has entered it is about: "url", "key" or "model". Empty: none of them.
    pub fn field(&self) -> &'static str {
        match self {
            Self::Address(BadAddress::Secret | BadAddress::Open | BadAddress::Unreadable) | Self::Unreachable | Self::NotAnApi => "url",
            Self::Key(_) => "key",
            Self::NoModel(_) | Self::Blind | Self::NoHands | Self::Deaf => "model",
            Self::Money | Self::Busy | Self::Other(_) => "",
        }
    }

    /// Of several addresses each with a reason of its own, the one with the highest number tells the most.
    pub fn weight(&self) -> u32 {
        match self {
            Self::NotAnApi => 0,
            Self::Unreachable => 1,
            Self::Other(_) => 2,
            Self::Busy => 3,
            Self::Key(_) => 4,
            Self::NoHands | Self::Deaf => 5,
            Self::Blind => 6,
            Self::Money | Self::Address(_) => 7,
            Self::NoModel(_) => 8,
        }
    }

    /// Whatever other address is tried, it would be the same.
    fn settles(&self) -> bool {
        matches!(self, Self::Unreachable | Self::Money | Self::NoModel(_) | Self::Address(_))
    }
}

/// What an error says, without what is written around it. Of a page for people only its title.
fn words(e: &str) -> String {
    let v: Value = serde_json::from_str(e).unwrap_or_default();
    let inner = [&v["error"]["message"], &v["message"], &v["error"], &v["detail"]].into_iter().find_map(Value::as_str).unwrap_or(e).trim();
    let title = || inner.split_once("<title>")?.1.split_once("</title>").map(|t| t.0);
    let inner = if inner.starts_with('<') { title().unwrap_or("") } else { inner };
    inner.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A sentence of ours, and behind it the words of the service, if there are any.
fn said(ours: &str, theirs: &str) -> String {
    let cut: String = theirs.chars().take(SHOWN).collect();
    match theirs {
        "" => ours.into(),
        _ => format!("{ours}{}{cut}{}", t("：", ": "), if cut.len() < theirs.len() { "…" } else { "" }),
    }
}

/// What is being done, for whoever waits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stage {
    /// Is there somebody?
    Reaching,
    /// It answers. Can it see, and call functions?
    Trying,
    /// It thinks for long before it answers. How is it kept from that?
    Calming,
    /// Can a conversation go on?
    GoingOn,
    /// Can a line be left open?
    Line,
}

/// What became of one question.
enum Fail {
    /// Nobody answered.
    Away,
    Status(u16, String),
    /// It answered with something else.
    Strange,
    /// The answer broke off, or was an error.
    Broken(String),
    /// Enough of it.
    TooOften,
}

/// An answer to the question with the blocks.
struct Seen {
    /// The size of the picture that it is about.
    size: (u32, u32),
    /// Color and place, in its own numbers.
    steps: Vec<(String, (f64, f64))>,
    /// Id of the call, if there was one.
    calls: Vec<String>,
    /// The answer as it has to go back.
    kept: Value,
    /// It has thought, and for so many tokens, if it says so.
    thought: Option<u64>,
    ms: u64,
}

impl Seen {
    /// So many of the blocks it has named by their colors.
    fn right(&self) -> usize {
        BLOCKS.iter().filter(|b| self.steps.iter().any(|s| s.0 == b.0)).count()
    }

    /// In which numbers it speaks, and whether every block is hit. None: there is nothing to go by.
    fn aim(&self) -> Option<(Places, bool)> {
        let off = |p: Places| -> Option<f64> {
            let far = BLOCKS.iter().filter_map(|b| {
                let s = self.steps.iter().find(|s| s.0 == b.0)?;
                let ((x, y), (across, down)) = (p.pixel(s.1, self.size), larger(self.size));
                Some((x / across - b.2.0 as f64).abs().max((y / down - b.2.1 as f64).abs()))
            });
            far.fold(None, |most, d| Some(most.map_or(d, |m: f64| m.max(d))))
        };
        let (p, t) = (off(Places::Pixels)?, off(Places::Thousandths)?);
        let (places, far) = if p <= t { (Places::Pixels, p) } else { (Places::Thousandths, t) };
        Some((places, far <= HALF as f64))
    }

    /// The model sees the picture and does what it is told.
    fn good(&self) -> bool {
        self.right() >= 2
    }
}

/// How long an answer takes, from two of them. When a service has a bad moment, one takes far longer than usual, and none ever takes far less.
/// One without thinking says nothing about those with it.
fn pace(first: &Seen, next: &Seen) -> u64 {
    if first.thought.is_some() == next.thought.is_some() { first.ms.min(next.ms) } else { next.ms }
}

/// What goes along with a question.
#[derive(Clone, Copy, PartialEq)]
enum With {
    All,
    NoPicture,
    NoTools,
}

/// So many times as large as the smaller picture, across and down.
fn larger(size: (u32, u32)) -> (f64, f64) {
    (size.0 as f64 / SIZE.0 as f64, size.1 as f64 / SIZE.1 as f64)
}

/// A desktop with a window, and three blocks in it.
fn picture(size: (u32, u32)) -> Result<String> {
    let ((w, h), (across, down)) = (size, larger(size));
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let (x, y) = ((x as f64 / across).round() as i32, (y as f64 / down).round() as i32);
            let block = BLOCKS.iter().find(|b| (x - b.2.0).abs() <= HALF && (y - b.2.1).abs() <= HALF);
            let window = (40..1027).contains(&x) && (30..570).contains(&y);
            let [b, g, r] = match block {
                Some(b) => b.1,
                None if window && y < 58 => [225, 220, 215],
                None if window => [250, 250, 250],
                None => [150, 120, 90],
            };
            px.extend([b, g, r, 255]);
        }
    }
    let jpeg = crate::frame::encode(&px, size, 85)?;
    Ok(format!("data:image/jpeg;base64,{}", base64::Engine::encode(&base64::engine::general_purpose::STANDARD, jpeg)))
}

/// The function, made like the one it will have to call later: a list of steps of several kinds.
fn tools() -> Value {
    let step = |kind: &str, what: &str, more: Value| {
        let mut p = json!({"do": {"type": "string", "enum": [kind]}});
        p.as_object_mut().expect("object").extend(more.as_object().cloned().unwrap_or_default());
        let all: Vec<_> = p.as_object().expect("object").keys().cloned().collect();
        json!({"type": "object", "description": what, "properties": p, "required": all, "additionalProperties": false})
    };
    let n = json!({"type": "integer"});
    let steps = [step("click", "点一下截图上的 (x, y)", json!({"color": {"type": "string", "enum": COLORS}, "x": n, "y": n})), step("wait", "等一等", json!({}))];
    json!([{"type": "function", "name": crate::action::ACT, "description": "用鼠标操作电脑，几步按顺序做。", "strict": true,
        "parameters": {"type": "object", "properties": {"steps": {"type": "array", "items": {"anyOf": steps}}}, "required": ["steps"], "additionalProperties": false}}])
}

const RULES: &str = "你坐在用户旁边，替他操作电脑。你会看到屏幕截图，坐标是截图上的像素，原点在左上角。要做的事只用函数来做，不要写字回答。";
const TASK: &str = "窗口里有三个色块。把每一个都点一下，点在正中间：调用一次 act，steps 里写三步 click，color 写它的颜色。";
const AGAIN: &str = "再来一遍，三个色块都点一下。";

/// The ways to keep a service from thinking, the likeliest first.
fn ways(format: Format, address: &str, model: &str) -> Vec<(Depth, &'static str)> {
    let mut all = match format {
        Format::Messages => vec![(Depth::Thinking, ""), (Depth::Effort, "low")],
        Format::Responses => vec![(Depth::Reasoning, "none"), (Depth::Thinking, ""), (Depth::Enable, ""), (Depth::Reasoning, "low")],
        Format::Chat => vec![(Depth::Effort, "none"), (Depth::Thinking, ""), (Depth::Enable, ""), (Depth::Reasoning, "none"), (Depth::Effort, "low")],
    };
    let (address, model) = (address.to_lowercase(), model.to_lowercase());
    let likely = match () {
        _ if address.contains("openrouter") => Depth::Reasoning,
        _ if address.contains("aliyuncs") || model.contains("qwen") => Depth::Enable,
        _ if ["deepseek", "kimi", "glm", "doubao", "seed", "minimax"].iter().any(|n| model.contains(n)) => Depth::Thinking,
        _ => return all,
    };
    all.sort_by_key(|w| w.0 != likely);
    all
}

/// Somebody who is asked.
struct Service<'a> {
    http: &'a reqwest::Client,
    /// None: it wants no key, such as one on this computer.
    auth: Option<&'a Auth>,
    model: &'a str,
    /// The smaller and the larger one.
    pictures: [String; 2],
    /// All that it is asked while it is tried is one conversation.
    talk: Talk,
    asked: AtomicU32,
}

/// How to work with the service at this address. `on` is told what is being done.
pub async fn probe(http: &reqwest::Client, written: &str, model: &str, auth: Option<&Auth>, on: impl Fn(Stage)) -> Result<Found, Refusal> {
    let addresses = wire::addresses(written).map_err(Refusal::Address)?;
    let picture = |size| picture(size).map_err(|e| Refusal::Other(format!("{e:#}")));
    let s = Service { http, auth, model: model.trim(), pictures: [picture(SIZE)?, picture(TRIED)?], talk: Talk::begin(), asked: AtomicU32::new(0) };
    on(Stage::Reaching);
    let mut worst = Refusal::NotAnApi;
    for (format, address) in addresses {
        let r = match s.settle(format, &address, &on).await {
            Ok(mut f) => {
                if f.manner.format == Format::Responses {
                    on(Stage::Line);
                    f.line = s.line(&f).await;
                }
                return Ok(f);
            }
            Err(Refusal::NoModel(_)) => {
                let all = models(http, written, auth).await;
                // it is there, only not for everybody
                if all.iter().any(|m| m == model.trim()) { Refusal::Key(String::new()) } else { Refusal::NoModel(alike(model, &all)) }
            }
            Err(r) => r,
        };
        if r.settles() {
            return Err(r);
        }
        if r.weight() > worst.weight() {
            worst = r;
        }
    }
    Err(worst)
}

async fn header(auth: Option<&Auth>) -> Option<HeaderValue> {
    auth?.header().await.ok()
}

/// What an error says that is no matter of how the question is put.
pub fn meaning(status: u16, text: &str) -> Option<Refusal> {
    let low = text.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| low.contains(w));
    let no_model = has(&["model_not_found", "model not found", "no such model", "unknown model", "invalid model", "not a valid model", "模型不存在", "未找到模型"])
        || low.contains("model") && has(&["does not exist", "not exist", "not found", "no available channel"]) && !has(&["<html", "<!doctype"]);
    let no_money = has(&["insufficient_quota", "insufficient balance", "insufficient credits", "credit balance", "余额", "欠费", "arrearage"]);
    Some(match status {
        _ if no_money => Refusal::Money,
        402 => Refusal::Money,
        400 | 403 | 404 | 422 | 500 | 503 if no_model => Refusal::NoModel(vec![]),
        401 | 403 => Refusal::Key(words(text)),
        404 | 405 | 410 | 501 => Refusal::NotAnApi,
        429 => Refusal::Busy,
        300..400 => Refusal::NotAnApi,
        _ => return None,
    })
}

fn too_often() -> Refusal {
    Refusal::Other(t("试了很多次都没有成功", "it didn’t work after many tries").into())
}

impl Service<'_> {
    fn body(&self, with: With) -> Value {
        let mut parts = vec![json!({"type": "input_text", "text": TASK})];
        if with != With::NoPicture {
            parts.extend(self.screen(SIZE));
        }
        // "none": it matters only once it is known how to say it
        let mut b = json!({"model": self.model, "stream": true, "reasoning": {"effort": "none"}, "instructions": RULES, "input": [{"role": "user", "content": parts}]});
        if with != With::NoTools {
            (b["tools"], b["tool_choice"]) = (tools(), json!("required"));
        }
        b
    }

    /// As it is at work, too: whoever is not told the size may count in numbers of its own.
    fn screen(&self, size: (u32, u32)) -> [Value; 2] {
        let picture = &self.pictures[(size != SIZE) as usize];
        [json!({"type": "input_text", "text": format!("Screen now, {}x{} pixels:", size.0, size.1)}), json!({"type": "input_image", "image_url": picture, "detail": "original"})]
    }

    fn redact(&self, s: &str) -> String {
        let s: String = s.chars().take(READ).collect();
        self.auth.map_or(s.clone(), |a| a.redact(&s))
    }

    async fn ask(&self, address: &str, m: &Manner, body: &Value) -> Result<Seen, Fail> {
        if self.asked.fetch_add(1, Ordering::Relaxed) >= MOST {
            return Err(Fail::TooOften);
        }
        let (t0, header) = (Instant::now(), header(self.auth).await);
        let went = async {
            let r = m.post(self.http, address, header.as_ref(), &self.talk, body.to_string().into()).await.map_err(|e| if e.is_connect() { Fail::Away } else { Fail::Broken(self.redact(&format!("{e:#}"))) })?;
            let status = r.status();
            if !status.is_success() {
                return Err(Fail::Status(status.as_u16(), self.redact(&r.text().await.unwrap_or_default())));
            }
            let (mut answer, mut thought) = (Answering::new(r, m.format), None);
            loop {
                let e = match answer.next().await {
                    Ok(Some(e)) => e,
                    Ok(None) => return Err(Fail::Strange),
                    // something came, but nothing of ours
                    Err(e) if e.downcast_ref::<reqwest::Error>().is_none() => return Err(Fail::Strange),
                    Err(e) => return Err(Fail::Broken(self.redact(&format!("{e:#}")))),
                };
                match e["type"].as_str().unwrap_or("") {
                    "response.reasoning_text.delta" | "response.reasoning_summary_text.delta" => thought = thought.or(Some(0)),
                    "response.completed" => {
                        let r = &e["response"];
                        let tokens = r["usage"]["output_tokens_details"]["reasoning_tokens"].as_u64().filter(|n| *n > 0);
                        return Ok(self.seen(r, tokens.or(thought), t0));
                    }
                    "error" | "response.failed" | "response.incomplete" => {
                        let what = if e["response"].is_object() { &e["response"]["error"] } else { &e };
                        return Err(Fail::Broken(self.redact(what["message"].as_str().unwrap_or(&what.to_string()))));
                    }
                    _ => {}
                }
            }
        };
        tokio::time::timeout(PATIENCE, went).await.unwrap_or_else(|_| Err(Fail::Broken(t("回答超时", "The answer took too long").into())))
    }

    fn seen(&self, r: &Value, thought: Option<u64>, t0: Instant) -> Seen {
        let calls: Vec<&Value> = r["output"].as_array().into_iter().flatten().filter(|o| o["type"] == "function_call").collect();
        let n = |v: &Value| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok());
        let mut steps = vec![];
        for c in &calls {
            let args: Value = c["arguments"].as_str().and_then(|a| serde_json::from_str(a).ok()).unwrap_or_default();
            if c["name"] == POINT && let (Some(x), Some(y)) = (n(&args["x"]), n(&args["y"])) {
                steps.push((BLACK.into(), (x, y)));
            }
            // some write the list down as a text inside of the arguments
            let list = args["steps"].as_str().and_then(|s| serde_json::from_str(s).ok()).unwrap_or(args["steps"].clone());
            for s in list.as_array().into_iter().flatten() {
                if let (Some(color), Some(x), Some(y)) = (s["color"].as_str(), n(&s["x"]), n(&s["y"])) {
                    steps.push((color.to_lowercase(), (x, y)));
                }
            }
        }
        let calls = calls.iter().filter_map(|c| c["call_id"].as_str()).map(String::from).collect();
        Seen { size: SIZE, steps, calls, kept: r["kept"].clone(), thought, ms: t0.elapsed().as_millis() as u64 }
    }

    /// Ask until it is known how. `body`: as the Responses API has it; what was said before is in `said`, in the words of the service.
    async fn insist(&self, address: &str, m: &mut Manner, with: With) -> Result<Seen, Refusal> {
        let (body, mut again) = (self.body(with), true);
        let mut calmer = ways(m.format, address, self.model).into_iter();
        loop {
            let (status, text) = match self.ask(address, m, &m.whole(&body)).await {
                Ok(s) => return Ok(s),
                Err(Fail::Away) => return Err(Refusal::Unreachable),
                Err(Fail::Strange) => return Err(Refusal::NotAnApi),
                Err(Fail::TooOften) => return Err(too_often()),
                // once can be chance
                Err(Fail::Broken(_)) if std::mem::take(&mut again) => continue,
                Err(Fail::Broken(e)) => return Err(meaning(200, &e).unwrap_or(Refusal::Other(e))),
                Err(Fail::Status(s, text)) => (s, text),
            };
            let low = text.to_lowercase();
            match meaning(status, &text) {
                Some(Refusal::Key(_)) if m.format == Format::Messages && m.without.insert(Extra::OwnHeader) => {}
                Some(Refusal::Busy) if std::mem::take(&mut again) => tokio::time::sleep(Duration::from_secs(3)).await,
                Some(r) => return Err(r),
                None if status >= 500 => {
                    if !std::mem::take(&mut again) {
                        return Err(Refusal::Other(text));
                    }
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                // whoever thinks cannot be made to call a function: then rather no thinking
                None if low.contains("thinking") && low.contains("tool_choice") && let Some((depth, least)) = calmer.next() => (m.depth, m.least) = (depth, least.into()),
                // or it does think as long as nobody says that it is not to
                None if m.depth == Depth::Silent && ["thinking", "reasoning", "effort"].iter().any(|w| low.contains(w)) && m.minding(&text).is_none() && let Some((depth, least)) = calmer.next() => (m.depth, m.least) = (depth, least.into()),
                None => match m.yielding(&text) {
                    Some(next) => *m = next,
                    None if with == With::All => return Err(self.diagnosed(address, m, text).await),
                    None => return Err(Refusal::Other(text)),
                },
            }
        }
    }

    /// It turns the question down in every form. What is it that it does not take?
    async fn diagnosed(&self, address: &str, m: &Manner, text: String) -> Refusal {
        for (with, what) in [(With::NoPicture, Refusal::Blind), (With::NoTools, Refusal::NoHands)] {
            if self.ask(address, m, &m.whole(&self.body(with))).await.is_ok() {
                return what;
            }
        }
        Refusal::Other(text)
    }

    /// How it is asked in this language.
    async fn settle(&self, format: Format, address: &str, on: &impl Fn(Stage)) -> Result<Found, Refusal> {
        let mut m = Manner::new(format);
        let mut seen = self.insist(address, &mut m, With::All).await?;
        on(Stage::Trying);
        if !seen.good() {
            // once can be chance
            let first = seen;
            seen = self.insist(address, &mut m, With::All).await?;
            if !seen.good() {
                let called = !(first.steps.is_empty() && seen.steps.is_empty());
                return Err(if called { Refusal::Blind } else { Refusal::NoHands });
            }
        }
        if seen.thought.is_some() {
            on(Stage::Calming);
            (m, seen) = self.calmed(address, m, seen).await;
        } else if m.depth == Depth::Silent {
            (m, seen) = self.hushed(address, m, seen).await;
        }
        on(Stage::GoingOn);
        let next = self.go_on(address, &mut m, &seen).await?;
        // the better one of two shows what it can do; if they are the same, the first, whose picture nobody has made smaller
        let aims = [&next, &seen].into_iter().filter_map(Seen::aim).max_by_key(|a| a.1);
        let (places, aims) = aims.unwrap_or_default();
        // whoever counts in thousandths is told so, and does it everywhere
        let near = if places == Places::Pixels { self.near(address, &m).await.unwrap_or(places) } else { places };
        let large = next.size == TRIED && next.aim().is_some_and(|a| a.1);
        let thinks = next.thought.is_some();
        Ok(Found { address: address.into(), manner: m, places, near, aims, large, thinks, line: false, ms: pace(&seen, &next) })
    }

    /// In which numbers it says where the black block is when it is asked as in a second look. None: there is nothing to go by.
    async fn near(&self, address: &str, m: &Manner) -> Option<Places> {
        let mut body = second_look(&Prompts::of(Api::Custom), self.model, &picture(CLOSE).ok()?, CLOSE, "黑色的方块");
        body["stream"] = json!(true);
        // once can be chance
        for _ in 0..2 {
            let seen = self.ask(address, m, &m.whole(&body)).await.ok().map(|s| Seen { size: CLOSE, ..s });
            if let Some((places, true)) = seen.and_then(|s| s.aim()) {
                return Some(places);
            }
        }
        None
    }

    /// It has not thought about so easy a question. About a harder one it might, so it is told not to, if it listens to any of the words.
    async fn hushed(&self, address: &str, m: Manner, seen: Seen) -> (Manner, Seen) {
        for (depth, least) in ways(m.format, address, self.model).into_iter().filter(|w| w.1 != "low") {
            let next = Manner { depth, least: least.into(), ..m.clone() };
            match self.ask(address, &next, &next.whole(&self.body(With::All))).await {
                Ok(s) if s.good() && s.thought.is_none() => return (next, s),
                Err(Fail::Status(400 | 422, _)) => {}
                _ => break,
            }
        }
        (m, seen)
    }

    /// The way in which it thinks the least and still does what it is told.
    async fn calmed(&self, address: &str, m: Manner, seen: Seen) -> (Manner, Seen) {
        let (tried, mut best) = (m.depth, (m, seen));
        for (depth, least) in ways(best.0.format, address, self.model) {
            // while it thinks, some cannot be made to call a function
            let mut next = Manner { depth, least: least.into(), ..best.0.clone() };
            if depth == tried && tried != Depth::Silent {
                continue;
            }
            next.without.remove(&Extra::Forced);
            let mut r = self.ask(address, &next, &next.whole(&self.body(With::All))).await;
            if matches!(r, Err(Fail::Status(400 | 422, _))) && best.0.without.contains(&Extra::Forced) {
                next.without.insert(Extra::Forced);
                r = self.ask(address, &next, &next.whole(&self.body(With::All))).await;
            }
            let Ok(s) = r else { continue };
            let less = |a: &Seen, b: &Seen| match (a.thought, b.thought) {
                (None, _) => true,
                (Some(_), None) => false,
                // it does not say how much: then by the time
                (Some(a_), Some(b_)) if a_ == 0 || b_ == 0 => a.ms * 3 < b.ms * 2,
                (Some(a_), Some(b_)) => a_ * 3 < b_ * 2,
            };
            if s.good() && less(&s, &best.1) {
                let over = s.thought.is_none();
                best = (next, s);
                if over {
                    break;
                }
            }
        }
        best
    }

    /// The same once more, as the second question of a conversation: with its first answer, and with what became of its calls. The picture is
    /// larger now, unless it does not take that one.
    async fn go_on(&self, address: &str, m: &mut Manner, first: &Seen) -> Result<Seen, Refusal> {
        let body = self.body(With::All);
        let (mut again, mut size) = (true, TRIED);
        loop {
            let mut whole = m.whole(&body);
            let results = first.calls.iter().map(|id| json!({"type": "function_call_output", "call_id": id, "output": "done"}));
            let [words, picture] = self.screen(size);
            let new: Value = results.chain([json!({"role": "user", "content": [{"type": "input_text", "text": AGAIN}, words, picture]})]).collect();
            let all = whole[m.format.field()].as_array_mut().expect("a list of ours");
            all.extend(m.kept(&first.kept));
            all.extend(m.said(&new));
            match self.ask(address, m, &whole).await {
                Ok(s) if s.good() => return Ok(Seen { size, ..s }),
                Ok(_) if std::mem::take(&mut again) => {}
                // if it does not say what it minds, it may be the size
                Err(Fail::Status(400 | 422, text)) if let Some(next) = if size == SIZE { m.yielding(&text) } else { m.minding(&text) } => *m = next,
                Err(Fail::Status(s, _)) if (s >= 500 || s == 429) && std::mem::take(&mut again) => tokio::time::sleep(Duration::from_secs(1)).await,
                Err(Fail::Broken(_)) if std::mem::take(&mut again) => tokio::time::sleep(Duration::from_secs(1)).await,
                Ok(_) | Err(Fail::Status(..) | Fail::Broken(_)) if size != SIZE => size = SIZE,
                Ok(_) => return Err(Refusal::NoHands),
                Err(Fail::Status(s, text)) => return Err(meaning(s, &text).unwrap_or(Refusal::Other(text))),
                Err(Fail::Broken(e)) => return Err(Refusal::Other(e)),
                Err(Fail::Away) => return Err(Refusal::Unreachable),
                Err(Fail::Strange) => return Err(Refusal::NotAnApi),
                Err(Fail::TooOften) => return Err(too_often()),
            }
        }
    }

    /// Two short questions over a line that stays open; the second one goes on from the first. Whatever goes wrong: then there is none.
    async fn line(&self, f: &Found) -> bool {
        let went = async {
            let mut req = f.address.replacen("http", "ws", 1).into_client_request().ok()?;
            if let Some(h) = header(self.auth).await {
                req.headers_mut().insert(AUTHORIZATION, h);
            }
            req.headers_mut().extend(self.talk.papers(&f.address));
            let (mut ws, _) = crate::proxy::connect(req).await.ok()?;
            let mut from = Value::Null;
            for what in ["Say: one", "Say: two"] {
                let input = json!([{"role": "user", "content": [{"type": "input_text", "text": what}]}]);
                let mut b = f.manner.whole(&json!({"model": self.model, "reasoning": {"effort": "none"}, "input": input}));
                b["type"] = json!("response.create");
                b.as_object_mut()?.remove("include");
                if !from.is_null() {
                    b["previous_response_id"] = from.clone();
                }
                ws.send(Message::text(b.to_string())).await.ok()?;
                from = loop {
                    let Message::Text(t) = ws.next().await?.ok()? else { continue };
                    let e: Value = serde_json::from_str(&t).ok()?;
                    match e["type"].as_str()? {
                        "response.completed" => break e["response"]["id"].clone(),
                        "error" | "response.failed" | "response.incomplete" => return None,
                        _ => {}
                    }
                };
                from.as_str()?;
            }
            let _ = ws.close(None).await;
            Some(())
        };
        tokio::time::timeout(LINE, went).await.is_ok_and(|r| r.is_some())
    }
}

#[cfg(test)]
#[path = "probe_tests.rs"]
mod tests;
