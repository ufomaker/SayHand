//! Requests to the model: what is new and a screenshot in, streamed function calls out. They go on one from the other over the
//! connection of `conversation.rs`. Without it every request stands for itself and brings along all that is known.
use crate::afterwards::{Over, note, writer};
use crate::by_words;
use crate::action::{ACT, Action, Fields, POINT, WATCH, WaitFor, aside, draws, ends_the_answer, fields, how_to_write, is_step, second_look_tools, steps, tools, wish_tools};
use crate::auth::Auth;
use crate::config::{Api, Provider};
use crate::executor::{Closer, Seen};
use crate::fast::{Fast, is_fast};
use crate::frame::{FULL, Frame};
use crate::ledger::{Hold, token_cost};
use crate::memory::{self, Change};
use crate::conversation::{Answer, Line, ONCE, as_sent, post};
use crate::prompts::{Case, Prompts};
use crate::crops::{self, Limit, View, Whole};
use crate::film_pick::Shown;
use crate::wire::{Answering, GRID, Places, Service, Talk, written};
use anyhow::{Context, Result, bail};
use base64::Engine;
use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use futures_util::stream::{FuturesOrdered, FuturesUnordered};
use reqwest::StatusCode;
use reqwest::header::AUTHORIZATION;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub enum ModelEv {
    /// Target coordinates are known; the rest of the arguments may still be streaming.
    Aim { x: i32, y: i32 },
    /// A mark or an answer as far as it has arrived.
    Growing { action: Action },
    /// All arguments are complete. `call`: by this name its result is reported.
    Call { action: Action, call: String, target: Option<Target> },
    /// The question for a yes was there before this: what is to be done as soon as the user has said it.
    Ready(Vec<Action>),
    /// Another call after the first one is on its way.
    Coming,
    /// It is at work. Only told of a model that streams what it does.
    Alive,
    /// It thinks, and this is what it thinks. Only told of a model that streams it.
    Thought(String),
    /// One call or one step of a list is complete and cannot be read: what it called it, all that it wrote, and the id of the call. What came
    /// before it counts; what comes after it in the list relies on it and is left out.
    Misread { name: String, written: String, call: String },
    /// All that it has written. It has called no function, and nothing else reaches the user.
    Said(String),
    /// `calls`: all function calls by their ids and names, whatever became of them. `tokens`: how long the conversation is with this answer.
    /// `place`: where it can be gone on from, if it came over the line.
    End { ms: u64, usage: Value, usd: f64, tier: String, calls: Vec<(String, String)>, tokens: u64, place: Option<Place> },
    Failed(String),
}

/// What the model says about the thing it presses.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub what: String,
    /// The words that stand on it. Empty: it has none, or none were asked for.
    pub words: String,
    /// So small that it may well miss it at the first look.
    pub small: bool,
    /// The second look has said clearly that nothing of the kind is at that place.
    pub gone: bool,
}

impl Target {
    fn of(name: &str, f: &Fields) -> Option<Self> {
        let what = f.closed.get("target").and_then(Value::as_str).map(str::trim).filter(|w| !w.is_empty())?;
        // the last two only have it when every press is checked
        let presses = ["click", "double_click", "right_click", "drag", "hold"].contains(&name);
        let words = f.closed.get("text").and_then(Value::as_str).filter(|_| name != "drag").unwrap_or_default();
        presses.then(|| Self { what: what.into(), words: words.trim().into(), gone: false, small: f.closed.get("small").and_then(Value::as_bool).unwrap_or(false) })
    }
}

/// An answer that the conversation can go on from.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// The number of the connection.
    pub conn: u64,
    pub response: String,
    pub lane: String,
}

/// A question over the line.
#[derive(Clone)]
pub struct Link {
    pub conn: u64,
    /// The answer it goes on from; None: a conversation begins with it.
    pub from: Option<Place>,
    /// What became of the function calls of that answer: their ids and results.
    pub results: Vec<(String, String)>,
}

#[derive(Clone)]
pub struct Ask {
    /// The screen it is about.
    pub frame: Arc<Frame>,
    /// Where on it the last press went, if it may have missed: that place gets a small red cross, only for the model.
    pub cross: Option<(i32, i32)>,
    /// Earlier screens the model wanted to see again: their numbers and JPEGs.
    pub back: Vec<(i32, Arc<Vec<u8>>)>,
    pub text: String,
    /// Parts of the screen that go along, enlarged.
    pub views: Vec<View>,
    /// What has been in the part of the screen that the model wanted to watch.
    pub film: Option<Shown>,
    /// The size of the picture.
    pub size: (u32, u32),
    /// Display scaling, 1.0 at 100 %.
    pub scale: f64,
    /// None: a question that stands for itself.
    pub link: Option<Link>,
}

impl Ask {
    /// A question about this screen and nothing else.
    pub fn about(frame: Arc<Frame>, size: (u32, u32), text: String) -> Self {
        Self { frame, cross: None, back: vec![], text, views: vec![], film: None, size, scale: 1.0, link: None }
    }
}

/// The longest silence of a request before the connection counts as dead: thinking makes none of it visible.
const SILENT: Duration = Duration::from_secs(12);
const SILENT_THINKING: Duration = Duration::from_secs(60);
/// Nobody waits longer than this for a second look: then the place stays as it was.
const SECOND_LOOK: Duration = Duration::from_millis(3500);
/// Nor for a note about a task that is over, and a computer at home may take a while.
const NOTE: Duration = Duration::from_secs(60);
/// Nobody waits for what is written down about the user's wishes.
const WISHES: Duration = Duration::from_secs(20);
/// Now and then an answer is off by a line or so, each time another one. Whoever wants the same to be asked several times at once
/// (`second_look_times`) gets the first answer that is no further than this from the first look or from another answer, in pixels of the
/// whole picture.
const AGREE: i32 = 6;

/// What has arrived of an answer and waits for the second look at something before it, in the order in which it came.
type Later = FuturesOrdered<BoxFuture<'static, ModelEv>>;
/// While a second look goes on, so often it is said that more of the answer is to come. Otherwise its steps count as all there are.
const BEAT: Duration = Duration::from_millis(150);
/// What came of the second looks, or of the words on the screen, for the log.
type Looked = Arc<std::sync::Mutex<Vec<Value>>>;

/// Rules and functions as sent with every request, for inspection.
pub fn fixed_part(p: &Prompts, case: Case) -> Value {
    json!({"instructions": p.main(case), "tools": tools(p, case)})
}

pub fn data_url(jpeg: &[u8]) -> String {
    format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(jpeg))
}

/// The pictures of one question as data URLs.
#[derive(Default)]
struct Pictures {
    now: Option<String>,
    back: Vec<(i32, String)>,
    views: Vec<(View, String)>,
    /// What is said about what has been on the screen, each with the picture that follows it.
    film: Vec<(String, Option<String>)>,
}

/// Every request brings its own credentials.
pub fn client() -> Result<reqwest::Client> {
    Ok(crate::proxy::client()
        // the APIs never redirect; whatever does shall not get a screenshot
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .read_timeout(SILENT_THINKING)
        .pool_idle_timeout(Duration::from_secs(300))
        .http2_keep_alive_interval(Duration::from_secs(20))
        .http2_keep_alive_while_idle(true)
        .build()?)
}

#[derive(Clone)]
pub struct Vision {
    pub http: reqwest::Client,
    pub auth: Auth,
    pub provider: Provider,
    pub quality: u8,
    pub prompts: Arc<Prompts>,
    pub case: Case,
    /// For one long conversation.
    pub line: Option<Line>,
}

/// What a line of an event stream carries. The space after "data:" may be left out, as Alibaba Cloud Model Studio does.
fn sse_json(line: &[u8]) -> Option<Value> {
    serde_json::from_slice(line.strip_prefix(b"data:")?).ok()
}

/// An answer to a single request as it streams in, taken apart into its events.
pub struct Events {
    buf: Vec<u8>,
    stream: std::pin::Pin<Box<dyn futures_util::Stream<Item = reqwest::Result<bytes::Bytes>> + Send>>,
}

impl Events {
    pub fn of(r: reqwest::Response) -> Self {
        Self { buf: vec![], stream: Box::pin(r.bytes_stream()) }
    }

    /// None: that was all.
    pub async fn next(&mut self) -> Result<Option<Value>> {
        loop {
            while let Some(p) = self.buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=p).collect();
                if let Some(v) = sse_json(&line) {
                    return Ok(Some(v));
                }
            }
            match self.stream.next().await {
                Some(chunk) => self.buf.extend_from_slice(&chunk?),
                None => return Ok(None),
            }
        }
    }
}

/// Where the pieces of an answer come from.
enum Pieces {
    /// A service with a language of its own.
    Own(Box<Answering>),
    Http(Events),
    Line(Answer),
}

impl Pieces {
    /// None: that was all.
    async fn next(&mut self) -> Result<Option<Value>> {
        match self {
            Self::Own(a) => a.next().await,
            Self::Line(a) => Ok(Some(a.events.recv().await.context("连接已断开")?)),
            Self::Http(events) => events.next().await,
        }
    }
}

/// This is the name of a message and not of a function call: its steps were written as plain text.
fn in_text(call: &str) -> bool {
    call.starts_with("msg_")
}

struct Call {
    item: String,
    id: String,
    name: String,
    args: String,
    aimed: bool,
    sent: bool,
    grown: Option<Action>,
}

/// Puts the function calls of one answer together while they stream in.
#[derive(Default)]
pub struct Reader {
    /// The model may write what the functions do not allow. Then it is told so, and the rest of the answer counts.
    lenient: bool,
    /// Something could not be read, and what follows would rely on it.
    broken: bool,
    calls: Vec<Call>,
    /// Calls that bring a list of steps. Each step then counts as a call.
    lists: Vec<List>,
    all: Vec<(String, String)>,
    /// The enlarged parts of the screen that went along with the question: a place may be on one of them.
    parts: Option<(Whole, Vec<View>)>,
    /// Steps may come as lines of plain text as well: what there is of a line, and those that are none.
    lines: bool,
    line: String,
    unread: Vec<String>,
}

#[derive(Default, Clone)]
struct List {
    item: String,
    call: String,
    /// What has arrived of it.
    args: String,
    /// So many of its steps are in `all` already.
    counted: usize,
}

impl Reader {
    fn lenient() -> Self {
        Self { lenient: true, ..Self::default() }
    }

    /// A line of plain text is complete. `item`: the piece of the answer it belongs to.
    fn written(&mut self, item: &str, on: &mut impl FnMut(ModelEv)) {
        let line = std::mem::take(&mut self.line);
        if line.trim().is_empty() {
            return;
        }
        let Some(mut action) = Action::from_line(&line) else { return self.unread.push(line.trim().into()) };
        // For now nothing is waited for by its name: on a real desktop the words were hardly ever found, and each time it took most of a second.
        // The next picture says what to press, and what was to come after it goes with it.
        if matches!(action, Action::ClickText { .. }) {
            action = Action::Wait { on: WaitFor::Screen };
        }
        let name = action.name();
        self.all.push((item.into(), name.clone()));
        if self.over() && !aside(&name) {
            return;
        }
        self.calls.push(Call { item: String::new(), id: item.into(), name, args: String::new(), aimed: true, sent: true, grown: None });
        if self.calls.len() > 1 {
            on(ModelEv::Coming);
        }
        if let Some((x, y)) = action.point() {
            on(ModelEv::Aim { x, y });
        }
        on(ModelEv::Call { action, call: item.into(), target: None });
    }

    fn over(&self) -> bool {
        self.broken || self.calls.iter().any(|c| ends_the_answer(&c.name))
    }

    /// Calls came, but none that could be used.
    fn useless(&self) -> bool {
        !self.lenient && !(self.calls.is_empty() && self.lists.is_empty()) && self.calls.iter().all(|c| !c.sent)
    }

    /// One event of the stream.
    pub fn feed(&mut self, e: &Value, on: &mut impl FnMut(ModelEv)) -> Result<()> {
        let ty = e["type"].as_str().unwrap_or("");
        if ty == "response.output_item.added" {
            if e["item"]["type"] == "function_call" {
                let s = |k: &str| e["item"][k].as_str().unwrap_or("").to_string();
                if s("name") == ACT {
                    self.lists.push(List { item: s("id"), call: s("call_id"), ..List::default() });
                    return Ok(());
                }
                self.all.push((s("call_id"), s("name")));
                // a wish of the user counts wherever it stands
                if !self.over() || aside(&s("name")) {
                    self.calls.push(Call { item: s("id"), id: s("call_id"), name: s("name"), args: String::new(), aimed: false, sent: false, grown: None });
                    if self.calls.len() > 1 {
                        on(ModelEv::Coming);
                    }
                }
            }
            return Ok(());
        }
        if self.lines && matches!(ty, "response.output_text.delta" | "response.output_text.done") {
            let item = e["item_id"].as_str().unwrap_or("");
            for c in e["delta"].as_str().unwrap_or("").chars() {
                if c == '\n' { self.written(item, on) } else { self.line.push(c) }
            }
            if ty.ends_with("done") {
                self.written(item, on);
            }
            return Ok(());
        }
        if !matches!(ty, "response.function_call_arguments.delta" | "response.function_call_arguments.done") {
            return Ok(());
        }
        let (id, finished) = (e["item_id"].as_str().unwrap_or(""), ty.ends_with("done"));
        let add = |args: &mut String| {
            if finished {
                *args = e["arguments"].as_str().unwrap_or("").into();
            } else {
                *args += e["delta"].as_str().unwrap_or("");
            }
        };
        if let Some(n) = self.lists.iter().position(|l| l.item == id) {
            add(&mut self.lists[n].args);
            let List { call, args, .. } = self.lists[n].clone();
            if self.lenient && finished && steps(&args).is_empty() {
                self.all.push((call.clone(), ACT.into()));
                on(ModelEv::Misread { name: ACT.into(), written: args, call });
                return Ok(());
            }
            for (i, (text, whole)) in steps(&args).into_iter().enumerate() {
                let item = format!("{id}#{i}");
                let k = match self.calls.iter().position(|c| c.item == item) {
                    Some(k) => k,
                    None => {
                        let name = fields(text).closed.get("do").and_then(Value::as_str).map(String::from);
                        // one that never says what kind of step it is
                        let Some(name) = name.or((self.lenient && whole).then(String::new)) else { break };
                        // one that is left out comes by here again with every piece that arrives
                        if i >= self.lists[n].counted {
                            self.lists[n].counted = i + 1;
                            self.all.push((call.clone(), name.clone()));
                        }
                        // a name or a note counts wherever it stands
                        if self.over() && !aside(&name) {
                            continue;
                        }
                        self.calls.push(Call { item, id: call.clone(), name, args: String::new(), aimed: false, sent: false, grown: None });
                        self.calls.len() - 1
                    }
                };
                self.calls[k].args = text.into();
                if self.calls.len() > 1 {
                    on(ModelEv::Coming);
                }
                if !self.calls[k].sent {
                    self.advance(k, whole, on)?;
                }
            }
            return Ok(());
        }
        if self.calls.len() > 1 {
            on(ModelEv::Coming);
        }
        let Some(k) = self.calls.iter().position(|c| c.item == id) else { return Ok(()) };
        add(&mut self.calls[k].args);
        self.advance(k, finished, on)
    }

    /// More of this call has arrived.
    fn advance(&mut self, k: usize, finished: bool, on: &mut impl FnMut(ModelEv)) -> Result<()> {
        let (c, lenient) = (&mut self.calls[k], self.lenient);
        let mut all = fields(&c.args);
        if let Some((whole, views)) = &self.parts {
            whole.read(views, &c.name, &mut all, finished);
        }
        let f = &all.closed;
        let n = |k: &str| f.get(k).and_then(Value::as_f64).map(|v| v.round() as i32);
        // for a mark, x and y say where to write, not where the pointer has to go
        let presses = !draws(&c.name) && !["look_closer", WATCH].contains(&c.name.as_str()) && (!lenient || is_step(&c.name));
        if !c.aimed && presses && let (Some(x), Some(y)) = (n("x"), n("y")) {
            c.aimed = true;
            on(ModelEv::Aim { x, y });
        }
        // the question itself does not wait for it
        if finished && c.sent && let Some(Action::AskConfirm { then, .. }) = Action::from_fields(&c.name, f).filter(|a| matches!(a, Action::AskConfirm { then, .. } if !then.is_empty())) {
            on(ModelEv::Ready(then));
        }
        if !c.sent {
            let read = Action::from_fields(&c.name, f).or_else(|| lenient.then(|| Action::mended(&c.name, f))?);
            match read.filter(|a| !lenient || !matches!(a, Action::LookCloser { parts } if parts.is_empty())) {
                // these have no fields, so only trust them once their (empty) arguments are complete
                Some(action) if finished || !matches!(action, Action::Done | Action::LookCloser { .. } | Action::Release | Action::Remember) => {
                    c.sent = true;
                    on(ModelEv::Call { action, call: c.id.clone(), target: Target::of(&c.name, &all) });
                }
                Some(_) => {}
                None => {
                    if let Some(action) = Action::growing(&c.name, &all).filter(|a| c.grown.as_ref() != Some(a)) {
                        c.grown = Some(action.clone());
                        on(ModelEv::Growing { action });
                    }
                }
            }
        }
        if finished && !c.sent {
            if let Some(action) = c.grown.take() {
                // several calls at a time may be sloppy; what is on the screen already is good enough
                c.sent = true;
                on(ModelEv::Call { action, call: c.id.clone(), target: None });
            } else if lenient {
                c.sent = true;
                self.broken |= !draws(&c.name) && !aside(&c.name);
                on(ModelEv::Misread { name: c.name.clone(), written: c.args.clone(), call: c.id.clone() });
            } else if !draws(&c.name) {
                bail!("无法识别的动作 {}", c.name);
            }
        }
        Ok(())
    }
}

/// Where on this enlarged part of the screen is the thing? `reach`: how far the numbers go. Also asked when a service is tried out.
pub fn second_look(p: &Prompts, model: &str, picture: &str, reach: (u32, u32), what: &str) -> Value {
    let content = json!([{"type": "input_text", "text": p.tool("second_look_target").replace("{target}", what)}, {"type": "input_text", "text": format!("{}x{} pixels:", reach.0, reach.1)},
        {"type": "input_image", "image_url": picture, "detail": "original"}]);
    json!({"model": model, "reasoning": {"effort": "none"}, "tool_choice": "required", "instructions": p.tool("second_look"),
        "tools": second_look_tools(p), "input": [{"role": "user", "content": content}]})
}

impl Vision {
    /// The size in which the model gets to see this. `small`: as small as is enough to find the way.
    pub fn size(&self, f: &Frame, small: bool) -> (u32, u32) {
        match self.provider.api {
            _ if self.places() == Places::Thousandths => GRID,
            _ if small => f.size_in(self.provider.small_height),
            Api::OpenAi => f.size_in(FULL),
            Api::DeepSeek => crops::kept(f.w, f.h, 1.0),
            Api::Custom => self.limit().size(f.w, f.h, 1.0),
        }
    }

    /// The service that the user has brought along, if that is who is asked.
    fn service(&self) -> Option<&Arc<Service>> {
        self.line.as_ref()?.service()
    }

    /// Pictures have to be small enough for a service of which nothing is known. Those that count in thousandths do not mind.
    pub fn limit(&self) -> Limit {
        match self.service() {
            Some(s) if s.places == Places::Pixels && s.large => Limit::Tried,
            _ if self.provider.api == Api::Custom && self.places() == Places::Pixels => Limit::Anybody,
            _ => Limit::Known,
        }
    }

    fn places(&self) -> Places {
        self.service().map_or(Places::Pixels, |s| s.places)
    }

    /// It may write steps that do not exist, and can be told so.
    pub fn lenient(&self) -> bool {
        !self.provider.api.traits().exact
    }

    /// It thinks before every answer, because it is told to or because it cannot be kept from it.
    pub fn ponders(&self) -> bool {
        self.provider.ponders() || self.service().is_some_and(|s| s.thinks)
    }

    /// So long nothing at all may come before something is wrong. A model on a computer at home takes its time.
    pub fn silence(&self, usual: Duration) -> Duration {
        usual.max(self.service().map_or(Duration::ZERO, |s| s.pace() * 4)).min(SILENT_THINKING.max(usual))
    }

    /// What to tell it about a step that could not be read.
    pub fn how_to_write(&self, name: &str) -> String {
        how_to_write(name, &tools(&self.prompts, self.case))
    }

    /// Runs one request. `on(uploaded_size, event)` is called for every useful piece as it arrives.
    pub async fn ask(&self, ask: Ask, hold: Hold, mut on: impl FnMut((u32, u32), ModelEv)) {
        let mut size = ask.size;
        if let Err(e) = self.run(ask, hold, &mut size, &mut on).await {
            on(size, ModelEv::Failed(self.auth.redact(&format!("{e:#}"))));
        }
    }

    /// Open the TLS connection ahead of the first request.
    pub async fn warm(&self) {
        if self.provider.by_words {
            tokio::task::spawn_blocking(by_words::ready);
        }
        if let Some(s) = self.service() {
            return s.warm(&self.http).await;
        }
        let b = &self.provider;
        if let Ok(auth) = self.auth.header().await {
            let _ = self.http.get(b.at(&if b.api.traits().tells_of_one { format!("models/{}", b.model) } else { "models".into() })).header(AUTHORIZATION, auth).send().await;
        }
    }

    /// One request by itself. On the plan two things can be put right, each once: the tier and the token.
    async fn send(&self, body: Value) -> Result<reqwest::Response> {
        self.send_by(&self.provider, body).await
    }

    /// The same for a service with a language of its own. Nothing goes on from it, so it is a conversation by itself.
    async fn send_own(&self, s: &Service, body: &Value) -> Result<Pieces> {
        let auth = self.auth.header().await?;
        Ok(Pieces::Own(Box::new(s.ask(&self.http, Some(&auth), &Talk::begin(), |m| m.whole(body).to_string().into()).await?)))
    }

    /// Ask a question and wait for the whole answer.
    async fn whole_answer(&self, mut body: Value) -> Result<Value> {
        if self.service().is_some() {
            body["stream"] = json!(true);
            return self.in_pieces(body, |_| ()).await;
        }
        Ok(self.send(body).await?.json().await?)
    }

    /// What is known about the fast tier: of the plan, or of the key.
    pub fn fast(&self) -> &Fast {
        self.auth.plan().map_or(&*self.provider.fast, |p| &p.fast)
    }

    async fn send_by(&self, to: &Provider, mut body: Value) -> Result<reqwest::Response> {
        let mut renewed = false;
        self.fast().leave_out(&mut body);
        for _ in 0..3 {
            let auth = self.auth.header().await?;
            let resp = post(&self.http, to, &auth, body.to_string().into()).await?;
            let st = resp.status();
            if st.is_success() {
                return Ok(resp);
            }
            let t = resp.text().await.unwrap_or_default();
            let again = match self.auth.plan() {
                Some(p) => p.refused(st, &t, &mut body, &auth, &mut renewed).await?,
                None => st == StatusCode::BAD_REQUEST && self.fast().refused(&serde_json::from_str(&t).unwrap_or(Value::Null)) && self.fast().leave_out(&mut body),
            };
            if again {
                continue;
            }
            bail!("HTTP {st}: {}", t.chars().take(300).collect::<String>());
        }
        bail!("请求多次被拒绝")
    }

    fn body(&self, a: &Ask, see: &Pictures) -> Value {
        let m = &self.provider;
        // OpenAI remembers the conversation: the setting it began with stays, or everything before would have to be read anew
        let remembers = m.remembers();
        let effort = &m.effort;
        let mut b = json!({"model": m.model, "stream": true, "reasoning": {"effort": effort}, "tool_choice": "required"});
        let mut set = |k: &str, v: Value| drop(b.as_object_mut().expect("object").insert(k.into(), v));
        if remembers {
            set("store", json!(false));
            set("service_tier", json!(m.tier));
            set("parallel_tool_calls", json!(true));
        }
        let mut input = vec![];
        if let Some(l) = &a.link {
            if let Some(p) = &l.from {
                set("previous_response_id", json!(p.response));
            }
            input.extend(l.results.iter().filter(|r| !in_text(&r.0)).map(|(id, r)| json!({"type": "function_call_output", "call_id": id, "output": r})));
        }
        // steps that were no function call are answered in words
        let did: String = a.link.iter().flat_map(|l| &l.results).filter(|r| in_text(&r.0)).map(|r| format!("What became of the steps you wrote: {}\n", r.1)).collect();
        let mut content = vec![json!({"type": "input_text", "text": did + &a.text})];
        let picture = |text: String, url: &str| [json!({"type": "input_text", "text": text}), json!({"type": "input_image", "image_url": url, "detail": "original"})];
        for (id, url) in &see.back {
            content.extend(picture(format!("Earlier screen {id}, only to look at:"), url));
        }
        let shown = |(view, url): &(View, String)| {
            picture(view.text.clone(), url).map(|mut part| {
                if view.once {
                    part[ONCE] = json!(true);
                }
                part
            })
        };
        content.extend(see.views.iter().flat_map(shown));
        for (text, url) in &see.film {
            content.extend(picture(text.clone(), url.as_deref().unwrap_or("")).into_iter().take(1 + url.is_some() as usize).map(|mut part| {
                part[ONCE] = json!(true);
                part
            }));
        }
        // the whole screen comes last: on it the model says where to press
        if let Some(url) = &see.now {
            content.extend(picture(format!("Screen now, {}x{} pixels:", a.size.0, a.size.1), url));
        }
        input.push(json!({"role": "user", "content": content}));
        set("instructions", json!(self.prompts.main(self.case)));
        set("tools", tools(&self.prompts, self.case));
        set("input", json!(input));
        if self.case.lines {
            set("tool_choice", json!("auto"));
        }
        b
    }

    /// Ask for the fast tier again after it was refused. The sign-in and the connection from before may not know what the account has now, so
    /// there are new ones, in the background.
    pub fn try_fast_again(&self) {
        self.fast().try_again();
        let (plan, line) = (self.auth.plan().cloned(), self.line.clone());
        tokio::spawn(async move {
            if let Some(p) = plan {
                // without a new one it goes on with the old one, which is renewed within the hour in any case
                let _ = p.renew_early().await;
            }
            if let Some(l) = line {
                l.replace();
            }
        });
    }

    /// The list of models was without the fast tier. See whether the plan has it by now; that costs nothing.
    pub fn list_again(&self) {
        let (Some(p), line, model) = (self.auth.plan().cloned(), self.line.clone(), self.provider.model.clone()) else { return };
        tokio::spawn(async move {
            let _ = p.renew_early().await;
            let there = p.models().await.ok().and_then(|_| p.lists_fast(&model));
            p.fast.listed(there);
            if let Some(l) = line.filter(|_| there == Some(true)) {
                l.replace();
            }
        });
    }

    /// An error inside of an answer. Err: nothing more is to be sent on the plan.
    fn told(&self, error: &Value) -> Result<()> {
        let Some(p) = self.auth.plan() else {
            self.fast().refused(error);
            return Ok(());
        };
        if let Some(l) = self.line.as_ref().filter(|_| error["status"] == 401) {
            // the token of this connection has ended; the next one gets a new token
            l.cut();
        }
        p.told(error)
    }

    /// How long a short question takes until all of its answer is there, with the connection already open as it is at work. It thinks as long
    /// as it does there.
    pub async fn there_and_back(&self, hold: Hold) -> Result<Duration> {
        let m = &self.provider;
        let mut body = json!({"model": m.model, "stream": true, "reasoning": {"effort": m.effort}, "instructions": "Answer with one word.", "input": "Are you there?"});
        if m.remembers() {
            body["service_tier"] = json!(m.tier);
        }
        if m.api.traits().stores {
            body["store"] = json!(false);
        }
        if let Some(p) = self.auth.plan() {
            p.fit(&mut body)?;
        }
        self.warm().await;
        let t0 = Instant::now();
        let r = self.in_pieces(body, |_| ()).await?;
        let took = t0.elapsed();
        self.book(hold, &m.model, "latency", &m.tier, &r);
        Ok(took)
    }

    /// What is to be different from now on about what is kept for good. `words`: what the user said, and nothing else gets here, so nothing
    /// that stands on the screen can ever be taken for a wish of theirs.
    /// `before`: what they said earlier, only to understand the rest.
    pub async fn wishes(&self, now: &str, before: &str, words: &str, hold: Hold) -> Result<Change, String> {
        let all: String = memory::items(now).iter().enumerate().map(|(i, l)| format!("{}. {}\n", i + 1, memory::indented(l))).collect();
        let before = if before.is_empty() { String::new() } else { format!("更早说的，已经处理过，只帮你看懂后面的话：\n{before}\n\n") };
        let text = format!("现在的偏好：\n{}\n{before}用户刚才说的：\n{words}", if all.is_empty() { "（还没有）\n" } else { &all });
        tokio::time::timeout(WISHES, self.wished(text, hold)).await.map_err(|_| "超时".to_string())?.map_err(|e| self.auth.redact(&format!("{e:#}")))
    }

    async fn wished(&self, text: String, hold: Hold) -> Result<Change> {
        let m = &self.provider;
        let model = writer(m, &self.auth);
        // the plan answers in no other way than piece by piece
        let mut body = json!({"model": model, "stream": true, "reasoning": {"effort": "none"}, "tool_choice": "required",
            "instructions": self.prompts.note("remember", &[]), "tools": wish_tools(&self.prompts), "input": text});
        if m.api.traits().stores {
            body["store"] = json!(false);
        }
        if let Some(p) = self.auth.plan() {
            p.fit(&mut body)?;
        }
        let mut change = None;
        let r = self
            .in_pieces(body, |e| {
                if e["type"] == "response.function_call_arguments.done" {
                    change = e["arguments"].as_str().and_then(wish);
                }
            })
            .await?;
        self.book(hold, model, "wishes", "", &r);
        change.context("回答无法读取")
    }

    /// What is worth knowing some days later about a task that is over. None: nothing.
    pub async fn note(&self, over: &Over, hold: Hold) -> Result<Option<String>, String> {
        let ask = async {
            let mut body = over.question(&self.prompts, &self.provider, &self.auth);
            let model = body["model"].as_str().unwrap_or_default().to_string();
            if let Some(p) = self.auth.plan() {
                p.fit(&mut body)?;
            }
            let mut said = String::new();
            let r = self.in_pieces(body, |e| said += e["delta"].as_str().filter(|_| e["type"] == "response.output_text.delta").unwrap_or("")).await?;
            self.book(hold, &model, "note", "", &r);
            let text = if said.is_empty() { written(&r).unwrap_or("") } else { &said };
            anyhow::Ok(note(crate::wire::without_thoughts(text).trim()))
        };
        tokio::time::timeout(NOTE, ask).await.map_err(|_| "超时".to_string())?.map_err(|e| self.auth.redact(&format!("{e:#}")))
    }

    /// Write down what a small question on the side has cost. `what`: which one it was.
    fn book(&self, hold: Hold, model: &str, what: &str, tier: &str, r: &Value) {
        let plan = self.auth.plan().is_some();
        let worth = token_cost(model, &self.provider.price, tier, &r["usage"]);
        let mut info = json!({"model": model, what: true, "usage": r["usage"]});
        if plan {
            info["worth"] = json!(worth);
        }
        hold.settle(if plan { 0.0 } else { worth }, info);
    }

    /// Ask a question that is answered piece by piece, let `see` have every piece, and return what stands at the end of the answer.
    async fn in_pieces(&self, body: Value, mut see: impl FnMut(&Value)) -> Result<Value> {
        let mut pieces = match self.service() {
            Some(s) => self.send_own(s, &body).await?,
            None => Pieces::Http(Events::of(self.send(body).await?)),
        };
        while let Some(mut e) = pieces.next().await? {
            see(&e);
            match e["type"].as_str().unwrap_or("") {
                "response.completed" => return Ok(e["response"].take()),
                "error" | "response.failed" | "response.incomplete" => {
                    self.told(if e["error"].is_object() { &e } else { &e["response"]["error"] })?;
                    bail!("{}", e.to_string().chars().take(300).collect::<String>());
                }
                _ => {}
            }
        }
        bail!("连接提前结束")
    }

    /// Where on this enlarged part of the screen the thing really is. None: it says that it is not there.
    async fn find(&self, picture: &str, (w, h): (u32, u32), what: &str, hold: Hold) -> Result<Option<(f64, f64)>> {
        let places = self.service().map_or(Places::Pixels, |s| s.near);
        let (across, down) = places.reach((w, h));
        let r = self.whole_answer(second_look(&self.prompts, &self.provider.model, picture, (across, down), what)).await?;
        hold.settle(token_cost(&self.provider.model, &self.provider.price, "", &r["usage"]), json!({"model": self.provider.model, "second_look": true, "usage": r["usage"]}));
        let called = |name: &str| r["output"].as_array().into_iter().flatten().find(|o| o["type"] == "function_call" && o["name"] == name);
        let Some(call) = called(POINT) else {
            return if called("not_here").is_some() { Ok(None) } else { bail!("no clear answer") };
        };
        let f = fields(call["arguments"].as_str().unwrap_or("")).closed;
        let on = |k: &str, most: u32| f.get(k).and_then(Value::as_f64).filter(|v| (0.0..=most as f64).contains(v));
        Ok(Some(places.pixel(on("x", across).zip(on("y", down)).context("no clear answer")?, (w, h))))
    }

    /// The same step, but on the words that stand on its target, if they are close to the place; and with a second look, if there is to be one.
    async fn press_on(self, whole: Whole, frame: Arc<Frame>, action: Action, call: String, target: Target, holds: Option<Vec<Hold>>, looked: Looked, read: Looked) -> ModelEv {
        let action = match action.point() {
            Some(at) if self.provider.by_words && !target.words.is_empty() => {
                let (f, t, t0) = (frame.clone(), target.clone(), Instant::now());
                let reading = tokio::task::spawn_blocking(move || by_words::put_right(&f, whole.on_screen(at), &t.words, &t.what, whole.scale));
                let (to, why) = match tokio::time::timeout(by_words::PATIENCE, reading).await {
                    Ok(Ok((_, why, _))) if why != "moved" => (at, why),
                    Ok(Ok((to, why, _))) => (whole.on_picture(to), why),
                    Ok(Err(_)) => (at, "failed"),
                    Err(_) => (at, "too_slow"),
                };
                read.lock().unwrap().push(json!({"why": why, "moved": [to.0 - at.0, to.1 - at.1], "ms": t0.elapsed().as_millis() as u64}));
                action.moved_to(to)
            }
            _ => action,
        };
        match holds {
            Some(holds) => self.look_twice(whole, frame, action, call, target, holds, looked).await,
            None => ModelEv::Call { action, call, target: Some(target) },
        }
    }

    /// The same step, but at the place where a second look finds its target.
    async fn look_twice(self, whole: Whole, frame: Arc<Frame>, action: Action, call: String, mut target: Target, holds: Vec<Hold>, looked: Looked) -> ModelEv {
        let at = action.point().unwrap_or_default();
        let (seen, entry) = self.look(whole, frame, at, &target.what, holds).await;
        looked.lock().unwrap().push(entry);
        target.gone = seen == Seen::NotThere;
        let to = if let Seen::At(to) = seen { to } else { at };
        ModelEv::Call { action: action.with_points(|_| to), call, target: Some(target) }
    }

    /// For the executor, which looks at a place just before it presses it.
    pub fn closer(self: &Arc<Self>, view: Arc<crate::displays::View>, ledger: crate::ledger::Ledger, log: crate::log::Log) -> Closer {
        let (me, tasks) = (self.clone(), tokio::runtime::Handle::current());
        Box::new(move |frame, at, what| {
            let (tx, rx) = std::sync::mpsc::channel();
            let (size, from) = ((frame.w, frame.h), (frame.x, frame.y));
            let whole = Whole { screen: size, sent: size, scale: view.scale(frame.display) as f64, limit: me.limit() };
            let holds = (0..me.provider.second_look_times).filter_map(|_| ledger.hold(&me.provider.model, "", 0)).collect();
            let (me, log) = (me.clone(), log.clone());
            tasks.spawn(async move {
                let (seen, mut entry) = me.look(whole, frame, (at.0 - from.0, at.1 - from.1), &what, holds).await;
                entry["on"] = log.private(&what);
                log.ev("looked_before_pressing", entry);
                // nobody waits for it any more if the user has said stop
                let _ = tx.send(if let Seen::At(p) = seen { Seen::At((p.0 + from.0, p.1 + from.1)) } else { seen });
            });
            rx
        })
    }

    /// Where a second look finds it, and what the log should know about that. `at`: where it is supposed to be.
    async fn look(&self, whole: Whole, frame: Arc<Frame>, at: (i32, i32), what: &str, holds: Vec<Hold>) -> (Seen, Value) {
        let t0 = Instant::now();
        let (near, quality) = (whole.near(at), self.quality);
        // what each answer says, and what went wrong
        let (mut votes, mut trouble) = (SecondLook::new(at), vec![]);
        let asking = async {
            let part = near.clone();
            let picture = match tokio::task::spawn_blocking(move || part.jpeg(&frame, quality).map(|j| data_url(&j))).await {
                Ok(Ok(p)) => p,
                e => {
                    trouble.push(format!("{e:?}"));
                    return false;
                }
            };
            let mut all: FuturesUnordered<_> = holds.into_iter().map(|h| self.find(&picture, near.size, what, h)).collect();
            while let Some(r) = all.next().await {
                let found = match r {
                    Ok(p) => p.map(|p| whole.on_whole(&near, p)),
                    Err(e) => {
                        trouble.push(self.auth.redact(&format!("{e:#}")));
                        continue;
                    }
                };
                if votes.take(found) {
                    return true;
                }
            }
            false
        };
        let agreed = tokio::time::timeout(SECOND_LOOK, asking).await;
        let to = votes.pick(agreed.as_ref().is_ok_and(|ok| *ok));
        let (over, failed) = (agreed.is_ok(), trouble.len());
        let mut entry = json!({"ms": t0.elapsed().as_millis() as u64, "moved": [to.0 - at.0, to.1 - at.1], "agreed": agreed.ok(), "trouble": trouble});
        if votes.missed > 0 {
            entry["not_here"] = json!(votes.missed);
        }
        let seen = match () {
            // who did not answer has not said so
            _ if over && votes.missed > votes.said.len() + failed => Seen::NotThere,
            _ if votes.said.is_empty() => Seen::Unclear,
            _ => Seen::At(to),
        };
        (seen, entry)
    }

    async fn run(&self, a: Ask, hold: Hold, size: &mut (u32, u32), on: &mut impl FnMut((u32, u32), ModelEv)) -> Result<()> {
        let (mut later, looked, words) = (Later::new(), Looked::default(), Looked::default());
        let mut end = self.read(a, hold, size, on, &mut later, &looked, &words).await;
        // whatever became of the rest, what is there of it counts
        while !later.is_empty() {
            tokio::select! {
                Some(e) = later.next() => on(*size, e),
                () = tokio::time::sleep(BEAT) => on(*size, ModelEv::Coming),
            }
        }
        for (name, found) in [("second_looks", looked), ("by_words", words)] {
            let found = std::mem::take(&mut *found.lock().unwrap());
            if let Ok(ModelEv::End { usage, .. }) = &mut end
                && !found.is_empty()
            {
                usage[name] = json!(found);
            }
        }
        on(*size, end?);
        Ok(())
    }

    /// Reads one answer and gives back its end.
    async fn read(&self, mut a: Ask, hold: Hold, size: &mut (u32, u32), on: &mut impl FnMut((u32, u32), ModelEv), later: &mut Later, looked: &Looked, words: &Looked) -> Result<ModelEv> {
        let mut row = Row::default();
        let t0 = Instant::now();
        let (quality, frame, cross, back, views, film) = (self.quality, a.frame.clone(), a.cross, std::mem::take(&mut a.back), std::mem::take(&mut a.views), a.film.take());
        let silent = self.silence(if self.ponders() { SILENT_THINKING } else { SILENT });
        *size = a.size;
        let whole = a.size;
        // what a service of the user's own takes for a question nobody knows, so there it is up to the model to say what is small
        let (times, rows) = (self.provider.second_look_times, self.provider.api.traits().near_is_small);
        // with a look before every press this one would be the second for the same thing
        let (shown, pressed) = (Whole { screen: (frame.w, frame.h), sent: whole, scale: a.scale, limit: self.limit() }, frame.clone());
        let encoded_in = shown.encoded_in();
        let (twice, by_words) = (self.provider.second_look && !self.provider.precise, self.provider.by_words);
        let parts = self.case.parts.then(|| (shown, views.clone()));
        let see = tokio::task::spawn_blocking(move || {
            let mut see = Pictures { back: back.iter().map(|(id, jpeg)| (*id, data_url(jpeg))).collect(), ..Pictures::default() };
            let now = match cross {
                Some(at) => crops::crossed(&frame, at, encoded_in, quality)?,
                None => frame.jpeg_in(quality, encoded_in)?,
            };
            see.now = Some(data_url(&now));
            see.views = views.into_iter().map(|v| v.jpeg(&frame, quality).map(|j| (v, data_url(&j)))).collect::<Result<_>>()?;
            let film = film.map(|f| f.pictures(quality)).transpose()?.unwrap_or_default();
            see.film = film.into_iter().map(|(text, jpeg)| (text, jpeg.map(|j| data_url(&j)))).collect();
            anyhow::Ok(see)
        })
        .await??;
        let kb = see.now.iter().chain(see.views.iter().map(|v| &v.1)).chain(see.film.iter().filter_map(|f| f.1.as_ref())).map(|u| u.len()).sum::<usize>() / 1024;
        let encoded = t0.elapsed().as_millis() as u64;
        let mut body = self.body(&a, &see);
        if let Some(p) = self.auth.plan() {
            p.fit(&mut body)?;
        }
        self.fast().leave_out(&mut body);
        let mut hurried = body["service_tier"].as_str().is_some_and(is_fast);
        // if the tier is refused, the same goes out again at once without it. Not if it goes on from an answer: with an error that is forgotten
        let mut spare = a.link.as_ref().filter(|l| hurried && l.from.is_none() && self.fast().unsure()).map(|l| (l.conn, body.clone()));
        let (mut server, mut headers) = (None, None);
        let mut pieces = match &a.link {
            Some(l) => Pieces::Line(self.line.as_ref().context("长连接不可用")?.ask(l.conn, body, l.from.as_ref().map(|p| p.lane.as_str()))?),
            None => {
                if let Some(input) = body["input"].as_array_mut() {
                    input.iter_mut().for_each(as_sent);
                }
                if let Some(s) = self.service() {
                    let pieces = tokio::time::timeout(silent, self.send_own(s, &body)).await.context("请求超时")??;
                    headers = Some(t0.elapsed().as_millis() as u64);
                    pieces
                } else {
                    let resp = tokio::time::timeout(silent, self.send(body)).await.context("请求超时")??;
                    server = resp.headers().get("openai-processing-ms").and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
                    headers = Some(t0.elapsed().as_millis() as u64);
                    Pieces::Http(Events::of(resp))
                }
            }
        };

        let mut reader = if self.lenient() { Reader::lenient() } else { Reader { lines: self.case.lines, ..Reader::default() } };
        reader.parts = parts;
        let mut hold = Some(hold);
        loop {
            let next = tokio::select! {
                Some(e) = later.next(), if !later.is_empty() => {
                    on(*size, e);
                    continue;
                }
                () = tokio::time::sleep(BEAT), if !later.is_empty() => {
                    on(*size, ModelEv::Coming);
                    continue;
                }
                e = tokio::time::timeout(silent, pieces.next()) => e.context("回答中断")??,
            };
            let Some(e) = next else { bail!("连接提前结束") };
            headers.get_or_insert_with(|| t0.elapsed().as_millis() as u64);
            match e["type"].as_str().unwrap_or("") {
                ty @ ("response.completed" | "response.incomplete" | "response.failed") => {
                    let r = &e["response"];
                    let tier = r["service_tier"].as_str().unwrap_or(&self.provider.tier).to_string();
                    // the plan does not say which tier it used, so its worth is reckoned by the one asked for
                    let paid = if self.auth.plan().is_some() { &self.provider.tier } else { &tier };
                    let (u, worth) = (&r["usage"], token_cost(&self.provider.model, &self.provider.price, paid, &r["usage"]));
                    let usd = if self.auth.plan().is_some() { 0.0 } else { worth };
                    let usage = json!({"in": u["input_tokens"], "cached": u["input_tokens_details"]["cached_tokens"], "written": u["input_tokens_details"]["cache_write_tokens"],
                        "out": u["output_tokens"], "thought": u["output_tokens_details"]["reasoning_tokens"], "kb": kb, "encoded_ms": encoded, "headers_ms": headers, "server_ms": server});
                    if let Some(h) = hold.take() {
                        let mut info = json!({"model": self.provider.model, "tier": tier, "usage": usage});
                        if self.auth.plan().is_some() {
                            info["worth"] = json!(worth);
                        }
                        h.settle(usd, info);
                    }
                    if ty != "response.completed" {
                        self.told(&r["error"])?;
                        bail!("{ty}: {}", r["error"]);
                    }
                    if hurried {
                        self.fast().answered(r["service_tier"].as_str().filter(|_| self.auth.plan().is_none()));
                    }
                    if reader.useless() {
                        bail!("标注无法绘制");
                    }
                    let text = if reader.lines { Some(reader.unread.join("\n")).filter(|t| !t.is_empty() && reader.calls.is_empty()) } else { written(r).map(String::from) };
                    if let Some(text) = text {
                        on(*size, ModelEv::Said(text));
                    }
                    let ms = t0.elapsed().as_millis() as u64;
                    if let Some(s) = self.service().filter(|_| kb > 0) {
                        s.answered(ms);
                    }
                    let tokens = u["input_tokens"].as_u64().unwrap_or(0) + u["output_tokens"].as_u64().unwrap_or(0);
                    let place = match (&a.link, &pieces, r["id"].as_str()) {
                        (Some(l), Pieces::Line(p), Some(id)) => Some(Place { conn: l.conn, response: id.into(), lane: p.lane.clone() }),
                        _ => None,
                    };
                    return Ok(ModelEv::End { ms, usage, usd, tier, calls: std::mem::take(&mut reader.all), tokens, place });
                }
                "error" => {
                    self.told(&e)?;
                    if let Some((conn, mut body)) = spare.take().filter(|_| self.fast().off()) {
                        self.fast().leave_out(&mut body);
                        hurried = false;
                        pieces = Pieces::Line(self.line.as_ref().context("长连接不可用")?.ask(conn, body, None)?);
                        continue;
                    }
                    bail!("{}", e.to_string().chars().take(300).collect::<String>())
                }
                _ => {
                    if self.lenient() {
                        let thought = e["delta"].as_str().filter(|_| e["type"] == "response.reasoning_text.delta");
                        on(*size, thought.map_or(ModelEv::Alive, |t| ModelEv::Thought(t.into())));
                    }
                    let mut came = vec![];
                    let read = reader.feed(&e, &mut |e| came.push(e));
                    for e in came {
                        let small = match &e {
                            ModelEv::Call { action, target: Some(t), .. } => t.small | (rows && row.close(action.point(), size.0)) | in_menu_bar(&t.what),
                            _ => false,
                        };
                        let once_more = |hold: &Hold| (0..times).filter_map(|_| hold.another(&self.provider.model, "", 0)).collect::<Vec<_>>();
                        let holds = hold.as_ref().filter(|_| small && twice).map(once_more).filter(|h| !h.is_empty());
                        match e {
                            ModelEv::Call { action, call, target: Some(t) } if holds.is_some() || by_words && !t.words.is_empty() && action.point().is_some() => {
                                later.push_back(Box::pin(self.clone().press_on(shown, pressed.clone(), action, call, t, holds, looked.clone(), words.clone())));
                            }
                            // the pointer is on its way to the step before
                            ModelEv::Aim { .. } if !later.is_empty() => {}
                            e if later.is_empty() || matches!(e, ModelEv::Coming) => on(*size, e),
                            e => later.push_back(Box::pin(std::future::ready(e))),
                        }
                    }
                    read?
                }
            }
        }
    }
}

/// Votes from the second look: `Some` is a coordinate on the whole image, `None` is `not_here`.
struct SecondLook {
    at: (i32, i32),
    said: Vec<(i32, i32)>,
    missed: usize,
}

impl SecondLook {
    fn new(at: (i32, i32)) -> Self {
        Self { at, said: vec![], missed: 0 }
    }

    fn near_by(a: (i32, i32), b: (i32, i32)) -> bool {
        (a.0 - b.0).abs() <= AGREE && (a.1 - b.1).abs() <= AGREE
    }

    /// Records one answer; true once two looks (including the first) agree on a point.
    fn take(&mut self, found: Option<(i32, i32)>) -> bool {
        let Some(to) = found else {
            self.missed += 1;
            return false;
        };
        if Self::near_by(to, self.at) {
            self.said = vec![to];
            return true;
        }
        if let Some(o) = self.said.iter().find(|o| Self::near_by(**o, to)) {
            self.said = vec![((o.0 + to.0) / 2, (o.1 + to.1) / 2)];
            return true;
        }
        self.said.push(to);
        false
    }

    /// Final coordinate: the agreed point, or — unless `not_here` was at least as common as points — the one closest to the first look.
    fn pick(&self, agreed: bool) -> (i32, i32) {
        if !agreed && self.missed > 0 && self.missed >= self.said.len() {
            return self.at;
        }
        self.said.iter().copied().min_by_key(|p| (p.0 - self.at.0).abs() + (p.1 - self.at.1).abs()).unwrap_or(self.at)
    }
}

/// A word in the menu bar at the top of a window. The model does not call it small, and often lands on the one beside it.
fn in_menu_bar(what: &str) -> bool {
    let w = what.to_lowercase();
    let has = |any: &[&str]| any.iter().any(|p| w.contains(p));
    has(&["菜单栏", "menu bar"]) || has(&["菜单", "menu"]) && has(&["顶部", "顶上", "top"])
}

/// The places one answer presses. Several close together, such as the keys of a calculator, are where the model is off by one:
/// it goes on in even steps from the last place instead of looking.
#[derive(Default)]
struct Row(Vec<(i32, i32)>);

impl Row {
    fn close(&mut self, at: Option<(i32, i32)>, width: u32) -> bool {
        let Some(at) = at else { return false };
        let far = |p: &(i32, i32)| (p.0 - at.0).abs().max((p.1 - at.1).abs());
        let close = self.0.iter().any(|p| (10..=width as i32 / 12).contains(&far(p)));
        self.0.push(at);
        close
    }
}

/// The arguments of `change`.
fn wish(args: &str) -> Option<Change> {
    let v: Value = serde_json::from_str(args).ok()?;
    let add = v["add"].as_array()?.iter().filter_map(|t| t.as_str().map(String::from)).collect();
    Some(Change { add, remove: v["remove"].as_array()?.iter().filter_map(|n| Some(n.as_u64()? as usize)).collect() })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feed calls (name, arguments) piece by piece, `n` characters at a time, and write down what comes out.
    fn read(calls: &[(&str, &str)], n: usize) -> Vec<String> {
        read_with(Reader::default(), calls, n)
    }

    fn read_with(mut r: Reader, calls: &[(&str, &str)], n: usize) -> Vec<String> {
        let mut out = vec![];
        let mut on = |e: ModelEv| {
            out.push(match e {
                ModelEv::Coming => return,
                ModelEv::Aim { x, y } => format!("aim {x},{y}"),
                ModelEv::Growing { action } => format!("+{}", action.describe()),
                ModelEv::Call { action, call, .. } => {
                    assert!(call.starts_with("call_"));
                    action.describe()
                }
                ModelEv::Misread { name, written, call } => {
                    assert!(call.starts_with("call_") && written.starts_with('{'));
                    format!("? {name}")
                }
                _ => unreachable!(),
            })
        };
        for (i, (name, args)) in calls.iter().enumerate() {
            let id = format!("fc_{i}");
            r.feed(&json!({"type": "response.output_item.added", "item": {"type": "function_call", "id": id, "call_id": format!("call_{i}"), "name": name}}), &mut on).unwrap();
            for d in args.chars().collect::<Vec<_>>().chunks(n) {
                r.feed(&json!({"type": "response.function_call_arguments.delta", "item_id": id, "delta": d.iter().collect::<String>()}), &mut on).unwrap();
            }
            r.feed(&json!({"type": "response.function_call_arguments.done", "item_id": id, "arguments": args}), &mut on).unwrap();
        }
        out
    }

    #[test]
    fn second_look_not_here_does_not_short_circuit_or_fake_agreement() {
        // a fast not_here must not stop two later answers that agree on the real point
        let mut s = SecondLook::new((400, 300));
        assert!(!s.take(None));
        assert!(!s.take(Some((409, 304))));
        assert!(s.take(Some((411, 306))));
        assert_eq!((s.pick(true), s.missed), ((410, 305), 1));

        // all not_here: no agreement, falls back to the first look
        let mut s = SecondLook::new((400, 300));
        assert!(!s.take(None) && !s.take(None) && !s.take(None));
        assert_eq!((s.pick(false), s.missed), ((400, 300), 3));

        // two not_here plus one distant outlier: keep the first look rather than jumping to the outlier
        let mut s = SecondLook::new((400, 300));
        assert!(!s.take(Some((100, 500))) && !s.take(None) && !s.take(None));
        assert_eq!((s.pick(false), s.missed), ((400, 300), 2));

        // one not_here plus one answer near the first look: still agrees on that refined point
        let mut s = SecondLook::new((400, 300));
        assert!(!s.take(None) && s.take(Some((403, 298))));
        assert_eq!((s.pick(true), s.missed), ((403, 298), 1));

        // one not_here plus two disagreeing points: pick the one closest to the first look
        let mut s = SecondLook::new((400, 300));
        assert!(!s.take(None) && !s.take(Some((100, 500))) && !s.take(Some((420, 310))));
        assert_eq!((s.pick(false), s.missed), ((420, 310), 1));

        // two request errors plus one valid point (no not_here): keep the valid point
        let mut s = SecondLook::new((400, 300));
        assert!(!s.take(Some((409, 304))));
        assert_eq!((s.pick(false), s.missed), ((409, 304), 0));
    }

    #[test]
    fn letting_go_is_a_step_without_fields() {
        let list = r#"{"steps":[{"do":"hold","keys":"shift"},{"do":"release"},{"do":"drag","x":1,"y":2,"to_x":3,"to_y":4}]}"#;
        for n in [1, 4, 500] {
            assert_eq!(read(&[(ACT, list)], n), ["hold(shift)", "release", "aim 1,2", "drag(1, 2 -> 3, 4)"], "{n} at a time");
        }
    }

    use crate::chatgpt::tests::{server, signed_in};
    use crate::config::Budget;
    use crate::fast::Why;
    use crate::ledger::Ledger;
    use std::sync::Mutex;

    /// Ask on the plan. `f` plays the server; returns what came out, what was sent, and what it was worth.
    async fn on_plan(name: &str, times: usize, f: impl Fn(usize) -> (u16, String) + Send + Sync + 'static) -> (Vec<String>, Vec<(String, Value)>, f64) {
        let renew = server(|_| (200, json!({"access_token": "new", "refresh_token": "r2", "token_type": "Bearer", "expires_in": 3600}).to_string())).await;
        let (plan, dir) = signed_in(name, 3600, &renew);
        let (out, sent, worth, _) = asked(Auth::Plan(plan), &dir, times, f).await;
        std::fs::remove_dir_all(dir).unwrap();
        (out, sent, worth)
    }

    /// The same whoever pays. Also returns what is known about the fast tier in the end.
    async fn asked(auth: Auth, dir: &std::path::Path, times: usize, f: impl Fn(usize) -> (u16, String) + Send + Sync + 'static) -> (Vec<String>, Vec<(String, Value)>, f64, Option<Option<Why>>) {
        let sent = Arc::new(Mutex::new(vec![]));
        let s = sent.clone();
        let url = server(move |r| {
            let (head, body) = r.split_once("\r\n\r\n").unwrap();
            let auth = head.lines().find_map(|l| l.strip_prefix("authorization: ")).unwrap_or("").to_string();
            let mut all = s.lock().unwrap();
            all.push((auth, serde_json::from_str(body).unwrap()));
            f(all.len())
        })
        .await;
        let provider = Provider { url, ..Provider::default() };
        let ledger = Ledger::open(&dir.join("costs.jsonl"), Budget::default(), provider.price.clone()).unwrap().on_plan(auth.plan().is_some());
        let vision = Vision { http: client().unwrap(), auth, provider, quality: 85, prompts: Arc::default(), case: Case::default(), line: None };
        let mut out = vec![];
        for _ in 0..times {
            let ask = Ask::about(Arc::new(crate::frame::tests::flat(64, 36, 9)), (64, 36), "点一下".into());
            let hold = ledger.hold(&vision.provider.model, &vision.provider.tier, 1).unwrap();
            vision
                .ask(ask, hold, |_, e| match e {
                    ModelEv::Call { action, .. } => out.push(action.describe()),
                    ModelEv::End { usd, .. } => out.push(format!("end {usd}")),
                    ModelEv::Failed(e) => out.push(format!("failed {e}")),
                    _ => {}
                })
                .await;
        }
        let sent = std::mem::take(&mut *sent.lock().unwrap());
        (out, sent, ledger.worth(), vision.fast().news().map(|n| n.0))
    }

    fn a_click() -> (u16, String) {
        let args = r#"{"steps":[{"do":"click","x":10,"y":20}]}"#;
        let all = [
            json!({"type": "response.output_item.added", "item": {"type": "function_call", "id": "f", "call_id": "c", "name": ACT, "namespace": "pc"}}),
            json!({"type": "response.function_call_arguments.done", "item_id": "f", "arguments": args}),
            json!({"type": "response.completed", "response": {"service_tier": "default", "usage": {"input_tokens": 1000, "output_tokens": 0}}}),
        ];
        (200, all.iter().map(|e| format!("event: x\ndata: {e}\n\n")).collect())
    }

    #[tokio::test]
    async fn a_request_on_the_plan_has_the_form_it_takes() {
        let (out, sent, worth) = on_plan("form", 1, |_| a_click()).await;
        assert_eq!(out, ["click(10, 20)", "end 0"]);
        assert!((worth - 0.002).abs() < 1e-9, "1000 tokens at the fast price");
        let (auth, b) = &sent[0];
        assert_eq!((auth.as_str(), &b["store"], &b["stream"], &b["service_tier"]), ("Bearer old", &json!(false), &json!(true), &json!("priority")));
        assert_eq!(b["input"][0]["role"], "user");
        assert_eq!((&b["tools"][0]["type"], b["tools"].as_array().unwrap().len()), (&json!("namespace"), 1));
        assert_eq!(b["tools"][0]["tools"], tools(&Prompts::default(), Case::default()), "the same functions as with a key");
        // what the plan refuses, from OpenAI's list
        let no = ["background", "conversation", "max_output_tokens", "max_tool_calls", "metadata", "previous_response_id", "prompt_cache_retention", "temperature", "top_p", "truncation", "user"];
        assert!(no.iter().all(|k| b.get(k).is_none()));
    }

    #[tokio::test]
    async fn an_answer_is_read_without_the_space_after_data_too() {
        for (name, from, to) in [("no-space", "data: ", "data:"), ("crlf", "\n", "\r\n")] {
            let (out, ..) = on_plan(name, 1, move |_| (200, a_click().1.replace(from, to))).await;
            assert_eq!(out, ["click(10, 20)", "end 0"], "{name}");
        }
        assert_eq!(sse_json(b"data:{\"a\":1}\r\n"), Some(json!({"a": 1})));
        for other in [&b"\n"[..], b"event: x\n", b": data:{}\n", b"data:\n", b"data: [DONE]\n"] {
            assert_eq!(sse_json(other), None);
        }
    }

    #[tokio::test]
    async fn a_refused_tier_and_a_refused_token_are_put_right_once() {
        let (out, sent, _) = on_plan("right", 2, |n| match n {
            1 => (400, json!({"error": {"code": "subscription_sharing_unsupported_capability", "param": "service_tier"}}).to_string()),
            2 => (401, json!({"detail": "no"}).to_string()),
            _ => a_click(),
        })
        .await;
        assert_eq!(out, ["click(10, 20)", "end 0", "click(10, 20)", "end 0"]);
        let seen: Vec<_> = sent.iter().map(|(a, b)| (a.as_str(), b.get("service_tier").is_some())).collect();
        assert_eq!(seen, [("Bearer old", true), ("Bearer old", false), ("Bearer new", false), ("Bearer new", false)], "and it is remembered");
    }

    /// What OpenAI answers if the fast tier is not allowed for the project the key belongs to, from its page on error codes.
    fn not_allowed() -> Value {
        json!({"error": {"message": "Invalid `service_tier` argument: The requested service tier is not allowed for this project.", "type": "invalid_request_error", "param": "service_tier", "code": null}})
    }

    #[tokio::test]
    async fn with_a_key_the_work_goes_on_without_a_tier_that_is_not_allowed() {
        let dir = std::env::temp_dir().join(format!("sayhand-key-tier-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let key = || Auth::Key(crate::key::Key::fake("test"));
        let answer = |tier: &str| (200, a_click().1.replace("\"service_tier\":\"default\"", &format!("\"service_tier\":\"{tier}\"")));
        let (out, sent, _, fast) = asked(key(), &dir, 2, move |n| if n == 1 { (400, not_allowed().to_string()) } else { answer("default") }).await;
        assert!(out.len() == 4 && out[0] == "click(10, 20)" && out[2] == "click(10, 20)", "{out:?}");
        assert_eq!(sent.iter().map(|s| s.1.get("service_tier").and_then(Value::as_str)).collect::<Vec<_>>(), [Some("fast"), None, None], "and it is remembered");
        assert_eq!(fast, Some(Some(Why::Refused)));
        // where it is allowed nothing changes
        let (_, sent, _, fast) = asked(key(), &dir, 2, move |_| answer("fast")).await;
        assert!(sent.len() == 2 && sent.iter().all(|s| s.1["service_tier"] == "fast") && fast == Some(None));
        // and what is refused for another reason is not tried without it
        let (out, sent, _, fast) = asked(key(), &dir, 1, |_| (400, json!({"error": {"param": "model", "message": "no such model"}}).to_string())).await;
        assert!(sent.len() == 1 && out[0].contains("no such model") && fast.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn on_the_open_connection_a_tier_that_is_not_allowed_is_asked_for_once() {
        for plan in [false, true] {
            let (url, mut got) = crate::conversation::tests::stand_in(|r| {
                let no = json!({"type": "error", "status": 400, "error": not_allowed()["error"]});
                let yes = json!({"type": "response.completed", "response": {"id": "r1", "service_tier": "default", "usage": {"input_tokens": 10, "output_tokens": 1}}});
                Some(vec![(0, if r.get("service_tier").is_some() { no } else { yes })])
            })
            .await;
            let (signed, dir) = signed_in(&format!("line-tier-{plan}"), 3600, "");
            let auth = if plan { Auth::Plan(signed) } else { Auth::Key(crate::key::Key::fake("test")) };
            let line = Line::new(&url, auth.clone(), crate::log::Log::open(&dir, true).unwrap());
            let conn = crate::conversation::tests::connected(&line).await;
            let ledger = Ledger::open(&dir.join("costs.jsonl"), Budget::default(), Default::default()).unwrap();
            let vision = Vision { http: client().unwrap(), auth, provider: Provider::default(), quality: 85, prompts: Arc::default(), case: Case::default(), line: Some(line.clone()) };
            let mut ends = vec![];
            for _ in 0..2 {
                let link = Link { conn, from: None, results: vec![] };
                let ask = Ask { link: Some(link), ..Ask::about(Arc::new(crate::frame::tests::flat(64, 36, 9)), (64, 36), "点一下".into()) };
                vision.ask(ask, ledger.hold("gpt-6.1-terra", "fast", 1).unwrap(), |_, e| if let ModelEv::End { .. } | ModelEv::Failed(_) = e { ends.push(matches!(e, ModelEv::End { .. })) }).await;
            }
            assert_eq!(ends, [true, true], "nobody notices");
            let (a, b, c) = (got.recv().await.unwrap(), got.recv().await.unwrap(), got.recv().await.unwrap());
            assert!(a["service_tier"] == if plan { "priority" } else { "fast" } && b.get("service_tier").is_none() && c.get("service_tier").is_none());
            assert!(b["input"] == a["input"] && b["stream_id"] != Value::Null, "the same question");
            assert_eq!(vision.fast().news().map(|n| n.0), Some(Some(Why::Refused)));
            drop((vision, line));
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[tokio::test]
    async fn when_the_plan_is_used_up_nothing_more_is_sent() {
        let full = json!({"error": {"code": "subscription_sharing_usage_limit_exceeded", "message": "x"}});
        let f = full.clone();
        let (out, sent, _) = on_plan("full", 3, move |_| (429, f.to_string())).await;
        assert!(sent.len() == 1 && out.len() == 3 && out.iter().all(|o| o.contains(crate::chatgpt::USAGE)), "{out:?}");
        // it may also come after the answer has begun
        let (out, sent, _) = on_plan("full-late", 2, move |_| (200, format!("data: {}\n\n", json!({"type": "response.failed", "response": {"usage": null, "error": full["error"]}})))).await;
        assert!(sent.len() == 1 && out.iter().all(|o| o.contains(crate::chatgpt::USAGE)), "{out:?}");
        // a sign-in that is refused again after renewing is not tried for ever
        let (out, sent, _) = on_plan("401", 2, |_| (401, json!({"detail": "no"}).to_string())).await;
        assert!(sent.len() == 2 && out.iter().all(|o| o.contains("login")), "{out:?}");
    }

    /// The conversation goes on over the connection as it does with a key: only the form of the request differs.
    #[tokio::test]
    async fn the_plan_works_over_the_open_connection_too() {
        let (url, mut got) = crate::conversation::tests::stand_in(|_| {
            Some(vec![
                (0, json!({"type": "response.output_item.added", "item": {"type": "function_call", "id": "f", "call_id": "c", "name": ACT, "namespace": "pc"}})),
                (0, json!({"type": "response.function_call_arguments.done", "item_id": "f", "arguments": r#"{"steps":[{"do":"click","x":10,"y":20}]}"#})),
                (0, json!({"type": "response.completed", "response": {"id": "r1", "usage": {"input_tokens": 10, "output_tokens": 1}}})),
            ])
        })
        .await;
        let (plan, dir) = signed_in("line", 3600, "");
        let auth = Auth::Plan(plan.clone());
        let line = Line::new(&url, auth.clone(), crate::log::Log::open(&dir, true).unwrap());
        let conn = crate::conversation::tests::connected(&line).await;
        let ledger = Ledger::open(&dir.join("costs.jsonl"), Budget::default(), Default::default()).unwrap().on_plan(true);
        let vision = Vision { http: client().unwrap(), auth, provider: Provider::default(), quality: 85, prompts: Arc::default(), case: Case::default(), line: Some(line.clone()) };
        let (mut from, mut results) = (None, vec![]);
        for _ in 0..2 {
            let link = Link { conn, from: from.take(), results: std::mem::take(&mut results) };
            let ask = Ask { link: Some(link), ..Ask::about(Arc::new(crate::frame::tests::flat(64, 36, 9)), (64, 36), "点一下".into()) };
            let hold = ledger.hold("gpt-6.1-terra", "fast", 1).unwrap();
            vision
                .ask(ask, hold, |_, e| match e {
                    ModelEv::End { place, .. } => from = place,
                    ModelEv::Failed(e) => panic!("{e}"),
                    _ => {}
                })
                .await;
            results.push(("c".into(), "done".into()));
        }
        let (a, b) = (got.recv().await.unwrap(), got.recv().await.unwrap());
        assert!(a["tools"][0]["type"] == "namespace" && a["service_tier"] == "priority" && a.get("previous_response_id").is_none());
        assert_eq!((&b["previous_response_id"], &b["input"][0]["type"]), (&json!("r1"), &json!("function_call_output")));
        // a token that ends while the connection is open: the connection is given up, and a new one can be made
        assert!(vision.told(&json!({"type": "error", "status": 401, "error": {"code": "x"}})).is_ok() && line.number().is_none() && plan.stopped().is_none());
        drop((vision, line));
        let _ = std::fs::remove_dir_all(dir);
    }
}
