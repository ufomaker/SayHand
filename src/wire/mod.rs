//! Services the user brings along: an address, a key and the name of a model. The rest of the program speaks OpenAI's Responses API and
//! nothing else. What a service speaks is turned into that here, on its way out and on its way in.
//!
//! These services remember nothing: every question brings the whole conversation along, see `conversation.rs`. So what was said is turned
//! into the words of the service once and never again, and an answer goes back exactly as it came. Some services tie their thoughts to
//! that, and all of them only find in their cache what is the same letter by letter.
//!
//! What a service takes differs even among those that speak the same language. `Manner` says how it wants to be asked; `probe.rs` finds that
//! out before the service is used for the first time.
//!
//! The ways from one language into the other began as `endpoint.rs` by INKT-love (https://github.com/Lenfaa/SayHand/pull/7).
use crate::ui;
use anyhow::{Context, Result, bail};
use bytes::Bytes;
use futures_util::{Stream, StreamExt};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use reqwest::{RequestBuilder, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeSet, VecDeque};
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

mod chat;
mod messages;
mod responses;
mod talk;
#[cfg(test)]
pub mod tests;
pub use talk::Talk;

/// The beginning of the id of a call the model never made as one: it has written it down as text. What became of it is told as text, too.
pub const WRITTEN: &str = "written_";
/// The version of Anthropic's API that every service knows that is made after it. Nothing we use has changed since.
const VERSION: &str = "2023-06-01";
/// Claude has to be told how long an answer may get. The others know by themselves.
const LONGEST: u64 = 16_000;
/// More than this is no answer of a model.
const TOO_MUCH: usize = 16 << 20;

/// The language a service speaks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// OpenAI's newer one.
    #[default]
    Responses,
    /// OpenAI's older one, which nearly everybody offers.
    Chat,
    /// Anthropic's.
    Messages,
}

/// How a service is told how long to think. Nobody complains about the words of the others, and most don't listen to them either.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Depth {
    /// Nothing is said about it.
    #[default]
    Silent,
    /// By one word: OpenAI, Gemini, xAI, Claude.
    Effort,
    /// The same word in a field of its own: OpenRouter, and most who speak the Responses API.
    Reasoning,
    /// On or off: DeepSeek, Kimi, GLM, MiniMax, 豆包, some of Claude.
    Thinking,
    /// On or off as well: 阿里云百炼.
    Enable,
}

/// What goes along with a question if the service does not mind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Extra {
    /// What was said so far is to be kept in the cache.
    Cache,
    /// The arguments of a function are to arrive while they are being written.
    Eager,
    /// The thoughts are to come along, sealed.
    Sealed,
    /// The answer is not to be stored.
    Unstored,
    /// How many tokens it took is to be told at the end of a stream.
    Counts,
    /// Whether there may be several calls in an answer.
    Several,
    /// It has to call a function.
    Forced,
    /// It gets its own thoughts back.
    Thoughts,
    /// The key goes into the header that Anthropic has made up for it.
    OwnHeader,
}

/// How a service wants to be asked.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Manner {
    pub format: Format,
    pub depth: Depth,
    /// The word for thinking as little as possible, where there is one.
    pub least: String,
    /// What it does not take.
    pub without: BTreeSet<Extra>,
    /// It has turned down what the user wants it to think, so it thinks as little as it can. Only until the program is started again.
    #[serde(skip)]
    pub turned_down: bool,
}

impl Format {
    pub const ALL: [Self; 3] = [Self::Responses, Self::Chat, Self::Messages];

    fn path(self) -> &'static str {
        match self {
            Self::Responses => "responses",
            Self::Chat => "chat/completions",
            Self::Messages => "messages",
        }
    }

    /// The field with everything that is said.
    pub fn field(self) -> &'static str {
        if self == Self::Responses { "input" } else { "messages" }
    }

    /// Everything that can go along with a question in this language, in the order in which it can be done without.
    fn extras(self) -> &'static [Extra] {
        match self {
            Self::Responses => &[Extra::Sealed, Extra::Unstored, Extra::Several, Extra::Forced, Extra::Thoughts],
            Self::Chat => &[Extra::Counts, Extra::Several, Extra::Forced, Extra::Thoughts],
            Self::Messages => &[Extra::Cache, Extra::Eager, Extra::Several, Extra::Forced, Extra::Thoughts],
        }
    }
}

// ---- addresses ----

/// What is wrong with an address before anybody was asked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BadAddress {
    Unreadable,
    /// Without encryption everybody on the way could read the key and see the screen.
    Open,
    /// The key does not belong into it: addresses end up in logs.
    Secret,
}

/// The address the user has written, without the end that belongs to one kind of question, and the language that this end speaks of.
pub fn base(written: &str) -> Result<(Url, Option<Format>), BadAddress> {
    let written = written.trim();
    let full = if written.contains("://") { written.to_string() } else { format!("https://{written}") };
    let mut url = Url::parse(&full).map_err(|_| BadAddress::Unreadable)?;
    let host = url.host_str().ok_or(BadAddress::Unreadable)?.to_string();
    match url.scheme() {
        "https" => {}
        "http" if near(&host) => {}
        "http" => return Err(BadAddress::Open),
        _ => return Err(BadAddress::Unreadable),
    }
    let secret = |k: &str| ["key", "api_key", "api-key", "token", "access_token"].contains(&k.to_lowercase().as_str());
    if !url.username().is_empty() || url.password().is_some() || url.query_pairs().any(|(k, _)| secret(&k)) {
        return Err(BadAddress::Secret);
    }
    url.set_fragment(None);
    let path = url.path().trim_end_matches('/').to_string();
    let said = Format::ALL.into_iter().find_map(|f| Some((path.strip_suffix(f.path())?.strip_suffix('/')?, f)));
    let (root, format) = match said {
        Some((root, f)) => (root, Some(f)),
        None => (path.strip_suffix("/models").unwrap_or(&path), None),
    };
    url.set_path(root);
    Ok((url, format))
}

/// This computer, or one in the same house.
fn near(host: &str) -> bool {
    let host = host.trim_matches(['[', ']']);
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<std::net::IpAddr>().is_ok_and(|ip| match ip {
            std::net::IpAddr::V4(v4) => v4.is_loopback() || v4.is_private(),
            std::net::IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local(),
        })
}

/// The address of a part of the service.
pub fn under(base: &Url, path: &str) -> String {
    let mut url = base.clone();
    url.set_path(&format!("{}/{path}", base.path().trim_end_matches('/')));
    url.to_string()
}

/// `/v1`, `/api/v3`, `/v1beta/openai`: nothing is missing here.
fn has_version(base: &Url) -> bool {
    base.path_segments().into_iter().flatten().any(|s| s.strip_prefix('v').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit())))
}

/// The roots below which the parts of the service may be, the likeliest first. Whoever copies an address from somewhere often leaves the
/// version out.
pub fn roots(base: &Url) -> Vec<Url> {
    if has_version(base) {
        return vec![base.clone()];
    }
    let mut versioned = base.clone();
    versioned.set_path(&format!("{}/v1", base.path().trim_end_matches('/')));
    vec![versioned, base.clone()]
}

/// Where a question may have to go, and in which language, the likeliest first.
pub fn addresses(written: &str) -> Result<Vec<(Format, String)>, BadAddress> {
    let (base, said) = base(written)?;
    if let Some(f) = said {
        return Ok(vec![(f, under(&base, f.path()))]);
    }
    let mut formats = Format::ALL.to_vec();
    if format!("{}{}", base.host_str().unwrap_or(""), base.path()).to_lowercase().contains("anthropic") {
        formats.rotate_right(1);
    }
    Ok(formats.into_iter().flat_map(|f| roots(&base).into_iter().map(move |r| (f, under(&r, f.path())))).collect())
}

// ---- questions ----

/// It is to think as little as it can, as the Responses API has it.
pub fn little(effort: &str) -> bool {
    matches!(effort, "none" | "minimal")
}

impl Manner {
    pub fn new(format: Format) -> Self {
        Self { format, ..Self::default() }
    }

    fn with(&self, e: Extra) -> bool {
        !self.without.contains(&e)
    }

    /// What it can be made to do without, given what it said when it turned a question down. None: there is nothing left.
    pub fn yielding(&self, error: &str) -> Option<Self> {
        self.minding(error).or_else(|| {
            // it does not say what it minds
            let mut next = self.clone();
            match self.format.extras().iter().find(|e| self.with(**e)) {
                Some(e) => drop(next.without.insert(*e)),
                None if self.depth != Depth::Silent => next.depth = Depth::Silent,
                None => return None,
            }
            Some(next)
        })
    }

    /// The same, but only if it says what it minds.
    pub fn minding(&self, error: &str) -> Option<Self> {
        let low = error.to_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| low.contains(w));
        let named = |e: Extra| match e {
            Extra::Cache => has(&["cache_control"]),
            Extra::Eager => has(&["eager_input_streaming"]),
            Extra::Sealed => has(&["encrypted_content", "'include'", "\"include\"", "`include`", "include["]),
            Extra::Unstored => has(&["'store'", "\"store\"", "`store`", "parameter: store"]),
            Extra::Counts => has(&["stream_options", "include_usage"]),
            Extra::Several => has(&["parallel_tool"]),
            Extra::Forced => has(&["tool_choice", "tool choice"]),
            Extra::Thoughts => has(&["reasoning_content", "reasoning_details"]),
            Extra::OwnHeader => false,
        };
        let mut next = self.clone();
        let about_depth = self.depth != Depth::Silent && has(&["thinking", "reasoning", "effort"]);
        match self.format.extras().iter().find(|e| self.with(**e) && named(**e)) {
            Some(e) => drop(next.without.insert(*e)),
            None if about_depth => next.depth = Depth::Silent,
            None => return None,
        }
        Some(next)
    }

    /// The same for the next question. Before nothing at all is said of how long to think, it is told to think as little as it can: whoever is
    /// left to themselves may think for a long time.
    fn after(&self, error: &str) -> Option<Self> {
        let next = self.minding(error)?;
        let too_much = next.depth != self.depth && !self.turned_down;
        Some(if too_much { Self { turned_down: true, ..self.clone() } } else { next })
    }

    /// Say how long it is to think. `effort`: as the Responses API has it; empty: as long as it likes.
    fn deepen(&self, out: &mut Value, effort: &str) {
        let little = self.turned_down || little(effort);
        let word = if little { self.least.as_str() } else { effort };
        if effort.is_empty() {
            return;
        }
        match self.depth {
            Depth::Silent => {}
            Depth::Effort | Depth::Reasoning if word.is_empty() => {}
            Depth::Effort if self.format == Format::Messages => out["output_config"] = json!({"effort": word}),
            Depth::Effort => out["reasoning_effort"] = json!(word),
            Depth::Reasoning => out["reasoning"] = json!({"effort": word}),
            Depth::Thinking if little => out["thinking"] = json!({"type": "disabled"}),
            Depth::Thinking => out["thinking"] = json!({"type": if self.format == Format::Messages { "adaptive" } else { "enabled" }}),
            Depth::Enable => out["enable_thinking"] = json!(!little),
        }
    }

    /// Everything of a question except what is said.
    pub fn head(&self, body: &Value) -> Value {
        let mut out = match self.format {
            Format::Responses => responses::head(body, self),
            Format::Chat => chat::head(body, self),
            Format::Messages => messages::head(body, self),
        };
        self.deepen(&mut out, body["reasoning"]["effort"].as_str().unwrap_or(""));
        out
    }

    /// The rules, where they are the first thing that is said and not a field of their own.
    pub fn rules(&self, body: &Value) -> Option<Value> {
        let rules = body["instructions"].as_str().filter(|r| !r.is_empty() && self.format == Format::Chat)?;
        Some(json!({"role": "system", "content": rules}))
    }

    /// What is new, in the words of the service: the results of calls and what comes with them.
    pub fn said(&self, input: &Value) -> Vec<Value> {
        match self.format {
            Format::Responses => responses::said(input),
            Format::Chat => chat::said(input),
            Format::Messages => messages::said(input),
        }
    }

    /// An answer as it goes back with the next question: `kept` of the last event.
    pub fn kept(&self, kept: &Value) -> Vec<Value> {
        let mut all = kept.as_array().cloned().unwrap_or_default();
        if self.with(Extra::Thoughts) {
            return all;
        }
        all.retain(|i| i["type"] != "reasoning");
        for i in &mut all {
            if let Some(blocks) = i.get_mut("content").and_then(Value::as_array_mut) {
                blocks.retain(|b| !matches!(b["type"].as_str(), Some("thinking" | "redacted_thinking")));
            }
            if let Some(i) = i.as_object_mut() {
                ["reasoning", "reasoning_content", "reasoning_details"].iter().for_each(|k| drop(i.remove(*k)));
            }
        }
        all
    }

    /// A question that stands for itself.
    pub fn whole(&self, body: &Value) -> Value {
        let mut out = self.head(body);
        out[self.format.field()] = self.rules(body).into_iter().chain(self.said(&body["input"])).collect();
        out
    }

    pub fn signed(&self, r: RequestBuilder, auth: Option<&HeaderValue>) -> RequestBuilder {
        let r = if self.format == Format::Messages { r.header("anthropic-version", VERSION) } else { r };
        let Some(auth) = auth else { return r };
        if self.format != Format::Messages || !self.with(Extra::OwnHeader) {
            return r.header(AUTHORIZATION, auth.clone());
        }
        let bare = auth.as_bytes().strip_prefix(b"Bearer ").unwrap_or(auth.as_bytes());
        let mut key = HeaderValue::from_bytes(bare).expect("a part of a valid header");
        key.set_sensitive(true);
        r.header("x-api-key", key)
    }

    pub async fn post(&self, http: &reqwest::Client, address: &str, auth: Option<&HeaderValue>, talk: &Talk, body: Bytes) -> reqwest::Result<reqwest::Response> {
        self.signed(http.post(address), auth).headers(talk.papers(address)).header(CONTENT_TYPE, "application/json").body(body).send().await
    }
}

/// How a model says where something is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Places {
    /// In pixels of the picture.
    #[default]
    Pixels,
    /// From 0 to 1000 in both directions, whatever the size of the picture: 千问, Gemini.
    Thousandths,
}

/// To a model that counts in thousandths every picture is as large as this. Nothing else has to know that it counts in another way.
pub const GRID: (u32, u32) = (1000, 1000);

impl Places {
    /// How far the numbers go on a picture of this size.
    pub fn reach(self, size: (u32, u32)) -> (u32, u32) {
        if self == Self::Thousandths { GRID } else { size }
    }

    /// The pixel of a picture of this size.
    pub fn pixel(self, (x, y): (f64, f64), size: (u32, u32)) -> (f64, f64) {
        match self {
            Self::Pixels => (x, y),
            Self::Thousandths => (x * size.0 as f64 / GRID.0 as f64, y * size.1 as f64 / GRID.1 as f64),
        }
    }
}

/// A service while it is being used.
#[derive(Debug)]
pub struct Service {
    pub address: String,
    pub places: Places,
    /// The same on an enlarged part of the screen, where a second look is taken: some count in another way there.
    pub near: Places,
    /// A picture of the size `crops::TRIED` arrives as it was sent.
    pub large: bool,
    /// It thinks before every answer, whatever it is told.
    pub thinks: bool,
    /// So many milliseconds an answer takes: at first as it was when it was tried, then as the quickest one since.
    ms: AtomicU64,
    manner: Mutex<Manner>,
}

impl Service {
    pub fn new(address: &str, manner: Manner, (places, large): (Places, bool), thinks: bool, ms: u64) -> Self {
        Self { address: address.into(), places, near: places, large, thinks, ms: ms.into(), manner: Mutex::new(manner) }
    }

    pub fn nearby(self, near: Places) -> Self {
        Self { near, ..self }
    }

    pub fn pace(&self) -> Duration {
        Duration::from_millis(self.ms.load(Ordering::Relaxed))
    }

    /// An answer about a picture has come. It may have been tried in a bad moment, and nobody tries it again as long as it works.
    pub fn answered(&self, ms: u64) {
        self.ms.fetch_min(ms, Ordering::Relaxed);
    }

    pub fn manner(&self) -> Manner {
        self.manner.lock().unwrap().clone()
    }

    /// Ask. `question`: as it is written in this manner. Services change: what one turns down by name today is left out from then on.
    pub async fn ask(&self, http: &reqwest::Client, auth: Option<&HeaderValue>, talk: &Talk, question: impl Fn(&Manner) -> Bytes) -> Result<Answering> {
        let mut m = self.manner();
        loop {
            let r = m.post(http, &self.address, auth, talk, question(&m)).await?;
            let status = r.status();
            if status.is_success() {
                let before = std::mem::replace(&mut *self.manner.lock().unwrap(), m.clone());
                if m.depth != before.depth {
                    ui::note(ui::t("当前模型不能设置推理强度", "Reasoning effort can’t be set for this model"));
                } else if m.turned_down && !before.turned_down {
                    ui::note(ui::t("当前模型不支持所选推理强度，已改用“关”", "This model doesn’t support the chosen reasoning effort. Using Off instead"));
                }
                return Ok(Answering::new(r, m.format));
            }
            let text = r.text().await.unwrap_or_default();
            match m.after(&text) {
                Some(next) if matches!(status.as_u16(), 400 | 422) => m = next,
                _ => bail!("HTTP {status}: {}", text.chars().take(300).collect::<String>()),
            }
        }
    }

    /// Open the connection ahead of the first question.
    pub async fn warm(&self, http: &reqwest::Client) {
        if let Ok(mut url) = Url::parse(&self.address) {
            url.set_path("/");
            let _ = http.get(url).headers(Talk::begin().papers(&self.address)).send().await;
        }
    }
}

/// What the model has written in its answer, if it has only written something. `r`: the response of the last event.
pub fn written(r: &Value) -> Option<&str> {
    r["said"].as_str()
}

/// The parts of something the user has said, results of calls that never were calls among them, and the results of the others.
struct New<'a> {
    results: Vec<(&'a str, &'a str)>,
    /// Texts, and pictures as data URLs.
    parts: Vec<Part<'a>>,
}

enum Part<'a> {
    Text(String),
    Picture(&'a str),
}

impl<'a> New<'a> {
    fn of(input: &'a Value) -> Self {
        let (mut results, mut parts) = (vec![], vec![]);
        if let Some(t) = input.as_str() {
            parts.push(Part::Text(t.into()));
        }
        for i in input.as_array().into_iter().flatten() {
            if i["type"] == "function_call_output" {
                let (id, what) = (i["call_id"].as_str().unwrap_or(""), i["output"].as_str().unwrap_or(""));
                if id.starts_with(WRITTEN) { parts.push(Part::Text(format!("Result of the call you wrote down as text: {what}"))) } else { results.push((id, what)) }
            }
            if let Some(t) = i["content"].as_str() {
                parts.push(Part::Text(t.into()));
            }
            for p in i["content"].as_array().into_iter().flatten() {
                match (p["text"].as_str(), p["image_url"].as_str()) {
                    (_, Some(url)) => parts.push(Part::Picture(url)),
                    (Some(t), _) if !t.is_empty() => parts.push(Part::Text(t.into())),
                    _ => {}
                }
            }
        }
        Self { results, parts }
    }
}

// ---- answers ----

/// Reads an answer that comes piece by piece, and tells it as the Responses API would.
///
/// The last event is `response.completed`, `response.incomplete`, `response.failed` or `error`. The response in it has two fields of ours:
/// `kept` is the answer as the service has to get it back with the next question, and `said` is what the model has written if it has called
/// no function at all.
pub struct Reading {
    kind: Kind,
    over: bool,
}

enum Kind {
    Responses(responses::Reading),
    Chat(chat::Reading),
    Messages(messages::Reading),
}

/// An id that no other answer has. Those of the services are not always different from each other.
fn number() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// It is at work.
fn alive() -> Vec<Value> {
    vec![json!({"type": "alive"})]
}

fn begun(item: &str, call: &str, name: &str) -> Value {
    json!({"type": "response.output_item.added", "item": {"type": "function_call", "id": item, "call_id": call, "name": name}})
}

fn more(item: &str, args: &str) -> Value {
    json!({"type": "response.function_call_arguments.delta", "item_id": item, "delta": args})
}

fn done(item: &str, args: &str) -> Value {
    json!({"type": "response.function_call_arguments.done", "item_id": item, "arguments": args})
}

/// Arguments are written as they come to the model's mind, so they may be broken. It has to get back an object in any case.
fn object(args: &str) -> Value {
    serde_json::from_str(args).ok().filter(Value::is_object).unwrap_or_else(|| json!({"INVALID_JSON": args}))
}

/// The end of an answer, whatever the language.
struct End {
    id: String,
    /// Name, id and arguments of every call.
    calls: Vec<(String, String, String)>,
    text: String,
    kept: Vec<Value>,
    usage: Value,
    /// Why it ended, if that was no good reason: the kind of event and what the service says.
    bad: Option<(&'static str, String)>,
}

impl End {
    fn told(mut self) -> Vec<Value> {
        let mut out = vec![];
        let text = without_thoughts(&self.text);
        if self.calls.is_empty() && self.bad.is_none() && let Some((name, args)) = written_call(&text) {
            let (item, call) = ("written", format!("{WRITTEN}{}", self.id));
            out.extend([begun(item, &call, &name), done(item, &args)]);
            self.calls.push((name, call, args));
        }
        let mut output: Vec<Value> = if text.is_empty() { vec![] } else { vec![json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": text}]})] };
        output.extend(self.calls.iter().map(|(name, id, args)| json!({"type": "function_call", "call_id": id, "name": name, "arguments": args})));
        let mut r = json!({"id": self.id, "output": output, "usage": self.usage, "kept": self.kept});
        let kind = match self.bad {
            Some((kind, why)) => {
                r["error"] = json!({"message": why});
                kind
            }
            None => "response.completed",
        };
        if self.calls.is_empty() && !text.is_empty() {
            r["said"] = json!(text);
        }
        out.push(json!({"type": kind, "response": r}));
        out
    }
}

/// Some services leave the thoughts in the text.
pub fn without_thoughts(text: &str) -> String {
    let t = text.trim_start();
    match t.strip_prefix("<think>").and_then(|t| t.split_once("</think>")) {
        Some((_, rest)) => rest.trim().into(),
        None => t.trim_end().into(),
    }
}

/// A call that was written into the text instead of being made: smaller models do that, and so do services that do not recognise the calls of
/// their models. The name of the function and its arguments.
fn written_call(text: &str) -> Option<(String, String)> {
    // nothing but the call, with whatever is put around it
    let t = text.trim();
    let from = t.find(['{', '['])?;
    let mut all = serde_json::Deserializer::from_str(&t[from..]).into_iter::<Value>();
    let v = all.next()?.ok()?;
    let around = |s: &str| {
        let bare: String = ["<tool_call>", "</tool_call>", "```json", "```"].iter().fold(s.to_string(), |s, w| s.replace(w, ""));
        bare.chars().all(char::is_whitespace)
    };
    if !around(&t[..from]) || !around(&t[from + all.byte_offset()..]) {
        return None;
    }
    let act = |steps: Value| Some((crate::action::ACT.to_string(), json!({"steps": steps}).to_string()));
    let steps = |v: &Value| v.as_array().is_some_and(|a| !a.is_empty() && a.iter().all(|s| s["do"].is_string()));
    if steps(&v) {
        return act(v);
    }
    if steps(&v["steps"]) {
        return act(v["steps"].clone());
    }
    if v["do"].is_string() {
        return act(json!([v]));
    }
    let name = v["name"].as_str().filter(|n| !n.is_empty())?.to_string();
    let args = ["arguments", "parameters", "input"].iter().find_map(|k| v.get(*k))?;
    let args = args.as_str().map_or_else(|| args.to_string(), String::from);
    serde_json::from_str::<Value>(&args).ok().filter(Value::is_object)?;
    Some((name, args))
}

impl Reading {
    pub fn new(format: Format) -> Self {
        let kind = match format {
            Format::Responses => Kind::Responses(responses::Reading::default()),
            Format::Chat => Kind::Chat(chat::Reading::default()),
            Format::Messages => Kind::Messages(messages::Reading::default()),
        };
        Self { kind, over: false }
    }

    /// One line of the stream, as the events it stands for.
    pub fn line(&mut self, line: &[u8]) -> Vec<Value> {
        let line = line.trim_ascii();
        match line.strip_prefix(b"data:").map(<[u8]>::trim_ascii) {
            _ if self.over => vec![],
            Some(b"[DONE]") => self.end(),
            Some(data) => serde_json::from_slice(data).map_or_else(|_| alive(), |v| self.take(&v)),
            // a comment keeps the connection alive
            None if line.starts_with(b":") => alive(),
            None => vec![],
        }
    }

    /// One event.
    pub fn take(&mut self, v: &Value) -> Vec<Value> {
        if self.over {
            return vec![];
        }
        // Responses has events of its own for that
        let error = v.get("error").filter(|e| !e.is_null() && !v["type"].as_str().is_some_and(|t| t.starts_with("response.")));
        let out = match (&mut self.kind, error) {
            (_, Some(e)) => {
                let what = e["message"].as_str().or(e.as_str()).map_or_else(|| e.to_string(), String::from);
                vec![json!({"type": "error", "message": what, "code": if e["code"].is_null() { &e["type"] } else { &e["code"] }})]
            }
            (Kind::Responses(r), _) => r.take(v),
            (Kind::Chat(r), _) => r.take(v),
            (Kind::Messages(r), _) => r.take(v),
        };
        self.over |= out.last().is_some_and(last);
        out
    }

    /// Nothing more will come.
    pub fn end(&mut self) -> Vec<Value> {
        if std::mem::replace(&mut self.over, true) {
            return vec![];
        }
        match &mut self.kind {
            // these say so themselves, and have not
            Kind::Responses(_) | Kind::Messages(_) => vec![cut_off()],
            Kind::Chat(r) => r.end(),
        }
    }

    /// An answer that has come in one piece, although a stream was asked for or because none was.
    pub fn at_once(&mut self, v: &Value) -> Vec<Value> {
        if v["error"].is_object() || v["error"].is_string() {
            return self.take(&json!({"error": v["error"]}));
        }
        self.over = true;
        match &mut self.kind {
            Kind::Responses(r) => r.at_once(v),
            Kind::Chat(r) => r.at_once(v),
            Kind::Messages(r) => r.at_once(v),
        }
    }
}

fn cut_off() -> Value {
    json!({"type": "error", "message": "连接提前结束"})
}

/// Nothing more comes after that.
fn last(e: &Value) -> bool {
    matches!(e["type"].as_str(), Some("response.completed" | "response.incomplete" | "response.failed" | "error"))
}

/// An answer on its way.
pub struct Answering {
    reading: Reading,
    stream: Pin<Box<dyn Stream<Item = reqwest::Result<Bytes>> + Send>>,
    buf: Vec<u8>,
    ready: VecDeque<Value>,
    /// Something of a stream has come, so it is not an answer in one piece.
    streams: bool,
    over: bool,
}

impl Answering {
    pub fn new(r: reqwest::Response, format: Format) -> Self {
        Self { reading: Reading::new(format), stream: Box::pin(r.bytes_stream()), buf: vec![], ready: VecDeque::new(), streams: false, over: false }
    }

    /// None: that was all.
    pub async fn next(&mut self) -> Result<Option<Value>> {
        loop {
            if let Some(v) = self.ready.pop_front() {
                self.over |= last(&v);
                return Ok(Some(v));
            }
            if self.over {
                return Ok(None);
            }
            match self.stream.next().await {
                Some(chunk) => {
                    self.buf.extend_from_slice(&chunk?);
                    if self.buf.len() > TOO_MUCH {
                        bail!("回答过长");
                    }
                    self.streams = self.streams || [&b"data:"[..], b"event:", b":", b"id:", b"retry:"].iter().any(|p| self.buf.trim_ascii_start().starts_with(p));
                    while self.streams && let Some(p) = self.buf.iter().position(|&b| b == b'\n') {
                        let line: Vec<u8> = self.buf.drain(..=p).collect();
                        self.ready.extend(self.reading.line(&line));
                    }
                }
                None => {
                    self.over = true;
                    let rest = std::mem::take(&mut self.buf);
                    if self.streams {
                        self.ready.extend(self.reading.line(&rest));
                        self.ready.extend(self.reading.end());
                    } else {
                        let v = serde_json::from_slice(&rest).ok().context("回答的不是 API")?;
                        self.ready.extend(self.reading.at_once(&v));
                    }
                }
            }
        }
    }
}
