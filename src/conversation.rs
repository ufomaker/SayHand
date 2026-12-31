//! One long conversation with the model, over a WebSocket that stays open. Nothing of it is stored at OpenAI (`store: false`):
//! an answer can be gone on from only as long as this connection lives. Several questions can be under way at a time, each on a lane of
//! its own; the newest answer of a lane is the one that can be gone on from.
//!
//! With a ChatGPT plan lanes cannot be named. Then there is one without a name: one question after another, and each answer, whether somebody
//! still wants it or not, takes the place of the one before.
//!
//! DeepSeek has nothing like that: it remembers nothing, and there is no connection to keep. There every question is a request of its own
//! that brings along everything said before it, which is kept here. For everybody else this looks like a connection that never breaks. The
//! same goes for the services the user brings along, which speak languages of their own, see `wire`: there what was said is kept as they have it.
use crate::auth::Auth;
use crate::config::Provider;
use crate::log::Log;
use crate::wire::{Manner, Service};
use anyhow::{Context, Result, bail};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use bytes::Bytes;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use std::sync::atomic::Ordering;
use tokio_tungstenite::tungstenite::{self, Message, client::IntoClientRequest};

/// OpenAI answers at most sixteen questions at a time on one connection.
const LANES: usize = 16;
/// OpenAI closes a connection after an hour. A new one is opened a little earlier, when nothing is under way.
const OLD: Duration = Duration::from_secs(55 * 60);
/// After a connection could not be made, the next try comes no sooner than this.
const AGAIN: Duration = Duration::from_secs(5);
const PING: Duration = Duration::from_secs(15);
const NO_LIFE: Duration = Duration::from_secs(40);
/// An answer that nobody reads any more counts as one that never ends when nothing has come of it for this long.
const STUCK: Duration = Duration::from_secs(2);
/// So many answers can still be gone on from, where all that was said is kept here.
const KEPT: usize = 16;

/// Block-hysteresis KV cache compaction thresholds for inline screenshots.
/// Keep accumulating without touching the prefix until `IMAGE_COMPACT_TRIGGER` inline images exist,
/// then compact the oldest batch down to `IMAGE_COMPACT_KEEP` in one step so DeepSeek/OpenAI KV caches stay warm.
pub const IMAGE_COMPACT_TRIGGER: usize = 8;
pub const IMAGE_COMPACT_KEEP: usize = 4;
const ARCHIVED_IMAGE_PLACEHOLDER: &str = "[archived screenshot omitted to preserve KV prefix]";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CompactionStats {
    pub images_before: usize,
    pub images_after: usize,
    pub compacted_images: usize,
    pub bytes_saved: usize,
}

fn may_contain_inline_image(s: &str) -> bool {
    s.contains("input_image") || s.contains("image_url") || s.contains("base64")
}

fn is_inline_image_part(part: &Value) -> bool {
    match part.get("type").and_then(Value::as_str) {
        Some("input_image") => part.get("image_url").is_some(),
        Some("image_url") => part.get("image_url").and_then(|v| v.get("url")).is_some(),
        Some("image") => part.get("source").and_then(|s| s.get("type")).and_then(Value::as_str) == Some("base64"),
        _ => false,
    }
}

fn archived_placeholder_for(part: &Value) -> Value {
    if part.get("type").and_then(Value::as_str) == Some("input_image") {
        json!({"type": "input_text", "text": ARCHIVED_IMAGE_PLACEHOLDER})
    } else {
        json!({"type": "text", "text": ARCHIVED_IMAGE_PLACEHOLDER})
    }
}

/// Compact oldest inline screenshots in `said` in one block once `trigger` is reached, leaving `keep` newest.
/// Invariant: never modifies or removes assistant messages, reasoning/thoughts, or tool call/output pairing.
pub fn compact_inline_images(said: &mut [Arc<str>], trigger: usize, keep: usize) -> CompactionStats {
    let mut total = 0usize;
    let mut candidates: Vec<(usize, Value, usize)> = vec![];
    for (idx, item) in said.iter().enumerate() {
        if !may_contain_inline_image(item) {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(item) else { continue };
        // Only compact user content arrays; never touch assistant thoughts or tool calls/outputs.
        if v.get("role").and_then(Value::as_str) != Some("user") {
            continue;
        }
        let Some(arr) = v.get("content").and_then(Value::as_array) else { continue };
        let count = arr.iter().filter(|p| is_inline_image_part(p)).count();
        if count > 0 {
            total += count;
            candidates.push((idx, v, count));
        }
    }
    if total < trigger {
        return CompactionStats { images_before: total, images_after: total, compacted_images: 0, bytes_saved: 0 };
    }
    let mut remaining_to_compact = total.saturating_sub(keep);
    let mut compacted = 0usize;
    let mut bytes_saved = 0usize;
    for (idx, mut v, _) in candidates {
        if remaining_to_compact == 0 {
            break;
        }
        let mut changed = false;
        if let Some(arr) = v.get_mut("content").and_then(Value::as_array_mut) {
            for part in arr.iter_mut() {
                if remaining_to_compact == 0 {
                    break;
                }
                if is_inline_image_part(part) {
                    *part = archived_placeholder_for(part);
                    remaining_to_compact -= 1;
                    compacted += 1;
                    changed = true;
                }
            }
        }
        if changed {
            if let Some(arr) = v.get_mut("content").and_then(Value::as_array_mut) {
                for part in arr.iter_mut() {
                    let kind = part.get("type").and_then(Value::as_str);
                    if matches!(kind, Some("input_text" | "text"))
                        && let Some(text) = part.get("text").and_then(Value::as_str)
                    {
                        let cleaned = strip_ephemeral_text(text);
                        if cleaned != text {
                            part["text"] = Value::String(cleaned);
                        }
                    }
                }
            }
            let old_len = said[idx].len();
            let new_json = v.to_string();
            bytes_saved += old_len.saturating_sub(new_json.len());
            said[idx] = new_json.into();
        }
    }
    CompactionStats { images_before: total, images_after: total.saturating_sub(compacted), compacted_images: compacted, bytes_saved }
}

/// Remove only explicit transient observation tag lines so normal turns stay byte-identical for KV prefix caching.
pub fn strip_explicit_ephemeral_text(text: &str) -> String {
    let is_explicit = |line: &str| {
        let t = line.trim();
        t.starts_with("[EPHEMERAL]") || t.starts_with("[OCR_HINT]") || t.starts_with("[TRANSIENT]")
    };
    let mut kept = String::with_capacity(text.len());
    let mut first = true;
    for line in text.split('\n') {
        if is_explicit(line) {
            continue;
        }
        if !first {
            kept.push('\n');
        }
        kept.push_str(line);
        first = false;
    }
    kept
}

/// Remove explicit transient lines AND stale per-frame clock/pointer/murmur lines during block compaction.
pub fn strip_ephemeral_text(text: &str) -> String {
    let is_ephemeral = |line: &str| {
        let t = line.trim();
        t.starts_with("[EPHEMERAL]")
            || t.starts_with("[OCR_HINT]")
            || t.starts_with("[TRANSIENT]")
            || (t.starts_with("It is ") && t.contains("The user's mouse pointer is at ("))
            || t.starts_with("Someone who hears and watches everything says (")
    };
    let mut kept = String::with_capacity(text.len());
    let mut first = true;
    for line in text.split('\n') {
        if is_ephemeral(line) {
            continue;
        }
        if !first {
            kept.push('\n');
        }
        kept.push_str(line);
        first = false;
    }
    kept
}

/// A part of a message with this field goes along once, and is not told again with the rest of the conversation. Nobody else knows the field.
pub const ONCE: &str = "once";

/// Send one request. If the strict address does not take it and the usual one does, it is the usual one from now on.
pub async fn post(http: &reqwest::Client, to: &Provider, auth: &HeaderValue, body: Bytes) -> reqwest::Result<reqwest::Response> {
    post_to(http, to.strict(), to, auth, body).await
}

async fn post_to(http: &reqwest::Client, strict: Option<String>, to: &Provider, auth: &HeaderValue, body: Bytes) -> reqwest::Result<reqwest::Response> {
    let send = |url: String| http.post(url).header(AUTHORIZATION, auth.clone()).header(CONTENT_TYPE, "application/json").body(body.clone()).send();
    let usual = to.at("responses");
    let Some(strict) = strict else { return send(usual).await };
    let r = send(strict).await?;
    // it is gone, or does not like how the functions are described; whatever else is wrong would be wrong at the other one as well
    if !matches!(r.status().as_u16(), 400 | 404 | 405 | 410 | 422 | 501) {
        return Ok(r);
    }
    let r = send(usual).await?;
    if r.status().is_success() {
        to.loose.store(true, Ordering::Relaxed);
    }
    Ok(r)
}

/// The request ends with whoever waits for its answer, also while nothing has come of it yet.
async fn wanted(by: &mpsc::UnboundedSender<Value>, went: impl Future<Output = Result<()>>) -> Result<()> {
    tokio::select! {
        r = went => r,
        _ = by.closed() => Ok(()),
    }
}

/// The message as the service is to get it.
pub fn as_sent(message: &mut Value) {
    for part in parts(message).into_iter().flatten().filter_map(Value::as_object_mut) {
        part.remove(ONCE);
    }
}

/// Not everything has parts: the result of a step has none. Asking for them by `[]` would add an empty field, which is turned down.
fn parts(message: &mut Value) -> Option<&mut Vec<Value>> {
    message.get_mut("content")?.as_array_mut()
}

/// The message as it is told again later.
fn as_kept(message: &mut Value) {
    if let Some(parts) = parts(message) {
        parts.retain(|p| p.get(ONCE).is_none());
        for part in parts.iter_mut() {
            let kind = part.get("type").and_then(Value::as_str);
            if matches!(kind, Some("input_text" | "text"))
                && let Some(text) = part.get("text").and_then(Value::as_str)
            {
                let cleaned = strip_explicit_ephemeral_text(text);
                if cleaned != text {
                    part["text"] = Value::String(cleaned);
                }
            }
        }
    }
}

/// The question for a service with a language of its own. `body`: all of it except what was said. `said`: that, one after the other, as the
/// service has it.
fn in_its_words(m: &Manner, body: &Value, said: &str) -> Bytes {
    let (head, rules) = (m.head(body).to_string(), m.rules(body).map(|r| r.to_string()).unwrap_or_default());
    let between = if rules.is_empty() || said.is_empty() { "" } else { "," };
    format!("{{\"{}\":[{rules}{between}{said}],{}", m.format.field(), &head[1..]).into()
}

#[derive(Default)]
struct State {
    /// Counts the connections: what was said on an earlier one is gone.
    number: u64,
    out: Option<mpsc::UnboundedSender<String>>,
    born: Option<Instant>,
    opening: bool,
    failed: Option<Instant>,
    /// Questions whose answers are not complete yet.
    lanes: HashMap<String, mpsc::UnboundedSender<Value>>,
    /// When something was last asked, or came of an answer.
    stirred: Option<Instant>,
    /// The lane to try first: each in turn, so that what was said last on one of them stays there for a while.
    turn: usize,
    /// What was said up to each of the last answers and with it, where the other side does not remember it: every piece as it is sent.
    /// Conversations that share a beginning share the pieces, for the pictures in them are large.
    told: VecDeque<(String, Vec<Arc<str>>)>,
}

#[derive(Clone)]
pub struct Line {
    url: String,
    auth: Auth,
    log: Log,
    /// Set for a service that remembers nothing.
    http: Option<(reqwest::Client, Provider)>,
    /// One that the user has brought along.
    service: Option<Arc<Service>>,
    /// There is only the lane without a name.
    single: bool,
    state: Arc<Mutex<State>>,
}

/// The answer to one question, piece by piece.
pub struct Answer {
    pub lane: String,
    pub events: mpsc::UnboundedReceiver<Value>,
}

/// Nothing more comes on this lane after that.
fn last(kind: &str) -> bool {
    matches!(kind, "response.completed" | "response.incomplete" | "response.failed" | "error")
}

impl Line {
    /// `url`: the address for ordinary requests.
    pub fn new(url: &str, auth: Auth, log: Log) -> Self {
        Self { url: url.replacen("http", "ws", 1), auth, log, http: None, service: None, single: false, state: Arc::default() }
    }

    /// Without names for the lanes, if that is so.
    pub fn on_one_lane(self, single: bool) -> Self {
        Self { single: single && self.http.is_none(), ..self }
    }

    pub fn one_lane(&self) -> bool {
        self.single
    }

    /// For a service that remembers nothing.
    pub fn telling_all(to: Provider, auth: Auth, log: Log, http: reqwest::Client) -> Self {
        Self { url: String::new(), auth, log, http: Some((http, to)), service: None, single: false, state: Arc::default() }
    }

    pub fn service(&self) -> Option<&Arc<Service>> {
        self.service.as_ref()
    }

    /// Of all services that remember nothing this one is asked, in its own language.
    pub fn at_service(self, service: Option<Arc<Service>>) -> Self {
        Self { service, ..self }
    }

    /// The number of the connection, if there is one that can be used now.
    pub fn number(&self) -> Option<u64> {
        let mut s = self.state.lock().unwrap();
        if self.http.is_some() {
            return Some(s.number);
        }
        if s.lanes.is_empty() && s.born.is_some_and(|b| b.elapsed() > OLD) {
            (s.out, s.born) = (None, None);
        }
        if self.single && s.lanes.values().any(|l| l.is_closed()) {
            // nobody reads this answer any more. While something still comes of it, it is waited for; otherwise only a new connection is free
            if s.stirred.is_none_or(|t| t.elapsed() > STUCK) {
                (s.out, s.born) = (None, None);
                s.lanes.clear();
            }
            return None;
        }
        s.out.as_ref().map(|_| s.number)
    }

    /// Connect in the background, unless that is done or being done.
    pub fn open(&self) {
        if self.http.is_some() {
            return;
        }
        {
            let mut s = self.state.lock().unwrap();
            if s.out.is_some() || s.opening || s.failed.is_some_and(|t| t.elapsed() < AGAIN) {
                return;
            }
            s.opening = true;
        }
        let me = self.clone();
        tokio::spawn(async move {
            let t0 = Instant::now();
            if let Err(e) = me.serve(t0).await {
                me.log.ev("line_down", json!({"error": me.auth.redact(&format!("{e:#}")), "after_s": t0.elapsed().as_secs()}));
            }
        });
    }

    async fn serve(&self, t0: Instant) -> Result<()> {
        let connect = async {
            let (mut req, auth) = (self.url.as_str().into_client_request()?, self.auth.header().await?);
            req.headers_mut().insert(AUTHORIZATION, auth.clone());
            let c = tokio::time::timeout(Duration::from_secs(10), crate::proxy::connect(req)).await.context("连接超时")?;
            if let (Err(tungstenite::Error::Http(r)), Some(p)) = (&c, self.auth.plan())
                && r.status() == 401
            {
                p.renew_refused(&auth).await?;
            }
            anyhow::Ok(c?.0)
        };
        let ws = connect.await;
        let (out, mut to_send) = mpsc::unbounded_channel::<String>();
        let number = {
            let mut s = self.state.lock().unwrap();
            s.opening = false;
            if ws.is_err() {
                s.failed = Some(Instant::now());
            } else {
                s.number += 1;
                (s.out, s.born, s.failed) = (Some(out), Some(Instant::now()), None);
                s.lanes.clear();
            }
            s.number
        };
        let (mut write, mut read) = ws?.split();
        self.log.ev("line_up", json!({"ms": t0.elapsed().as_millis() as u64, "number": number}));
        let writing = tokio::spawn(async move {
            let mut ping = tokio::time::interval(PING);
            loop {
                let m = tokio::select! {
                    t = to_send.recv() => match t {
                        Some(t) => Message::text(t),
                        None => break drop(write.close().await),
                    },
                    _ = ping.tick() => Message::Ping(Default::default()),
                };
                if write.send(m).await.is_err() {
                    break;
                }
            }
        });
        let r = loop {
            let m = match tokio::time::timeout(NO_LIFE, read.next()).await {
                Err(_) => break Err(anyhow::anyhow!("连接无响应")),
                Ok(None) => break Ok(()),
                Ok(Some(Err(e))) => break Err(e.into()),
                Ok(Some(Ok(m))) => m,
            };
            match m {
                Message::Text(t) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&t) {
                        self.pass_on(number, v);
                    }
                }
                Message::Close(c) => break c.map_or(Ok(()), |c| Err(anyhow::anyhow!("{} {}", c.code, c.reason))),
                _ => {}
            }
        };
        writing.abort();
        self.drop_line(number);
        r
    }

    /// Take a new connection for what comes next, if nothing is under way: this one goes by what was allowed when it was made.
    pub fn replace(&self) {
        {
            let mut s = self.state.lock().unwrap();
            if s.out.is_none() || !s.lanes.is_empty() {
                return;
            }
            (s.out, s.born) = (None, None);
        }
        self.open();
    }

    /// Give this connection up. The next one gets another number.
    pub fn cut(&self) {
        let number = self.state.lock().unwrap().number;
        self.drop_line(number);
    }

    /// Whoever still waits for an answer on this connection finds the end of it.
    fn drop_line(&self, number: u64) {
        let mut s = self.state.lock().unwrap();
        if s.number == number {
            (s.out, s.born) = (None, None);
            s.lanes.clear();
            if self.http.is_some() {
                s.number += 1;
                s.told.clear();
            }
        }
    }

    fn pass_on(&self, number: u64, v: Value) {
        let (kind, mut s) = (v["type"].as_str().unwrap_or("").to_string(), self.state.lock().unwrap());
        if s.number != number {
            return; // from a connection that was given up; without names it would pass for the answer to a newer question
        }
        s.stirred = Some(Instant::now());
        // an error may come without a name; it can only be about the one question there is, or about all of them
        let lanes: Vec<String> = match v["stream_id"].as_str() {
            Some(l) => vec![l.into()],
            None => s.lanes.keys().cloned().collect(),
        };
        for l in lanes {
            if let Some(tx) = s.lanes.get(&l) {
                let _ = tx.send(v.clone());
            }
            if last(&kind) {
                s.lanes.remove(&l);
            }
        }
    }

    /// One request with all that was said before it.
    fn tell_all(&self, (http, to): &(reqwest::Client, Provider), number: u64, mut body: Value) -> Result<Answer> {
        let (tx, events) = mpsc::unbounded_channel();
        let b = body.as_object_mut().context("请求格式错误")?;
        let (from, new) = (b.remove("previous_response_id"), b.remove("input"));
        let (mut said, lane) = {
            let mut s = self.state.lock().unwrap();
            if s.number != number {
                bail!("之前的对话已失效");
            }
            s.turn += 1;
            let before = match from.as_ref().and_then(Value::as_str) {
                Some(id) => s.told.iter().find(|t| t.0 == id).context("之前的对话已失效")?.1.clone(),
                None => vec![],
            };
            (before, format!("lane-{}", s.turn))
        };
        let manner = self.service.as_ref().map(|s| s.manner());
        let written = |as_: fn(&mut Value)| -> Vec<Arc<str>> {
            let mut all: Vec<Value> = new.as_ref().and_then(Value::as_array).cloned().unwrap_or_default();
            all.iter_mut().for_each(as_);
            let all = match &manner {
                Some(m) => m.said(&Value::Array(all)),
                None => all,
            };
            all.into_iter().map(|i| i.to_string().into()).collect()
        };
        // the pictures are put into the request as they are, not read and written again each time
        let whole = said.iter().cloned().chain(written(as_sent)).collect::<Vec<_>>().join(",");
        said.extend(written(as_kept));
        let (http, to, me) = (http.clone(), to.clone(), self.clone());
        if let Some(service) = self.service.clone() {
            tokio::spawn(async move {
                let went = async {
                    let auth = me.auth.header().await?;
                    let mut answer = service.ask(&http, Some(&auth), |m| in_its_words(m, &body, &whole)).await?;
                    while let Some(v) = answer.next().await? {
                        if v["type"] == "response.completed" {
                            me.keep(number, &v["response"]["id"], service.manner().kept(&v["response"]["kept"]), std::mem::take(&mut said));
                        }
                        // nobody waits for it any more: that also ends the request
                        if tx.send(v).is_err() {
                            break;
                        }
                    }
                    anyhow::Ok(())
                };
                if let Err(e) = wanted(&tx, went).await {
                    let _ = tx.send(json!({"type": "error", "message": me.auth.redact(&format!("{e:#}"))}));
                }
            });
            return Ok(Answer { lane, events });
        }
        let whole = format!("{{\"input\":[{whole}],{}", &body.to_string()[1..]);
        tokio::spawn(async move {
            let went = async {
                let r = post(&http, &to, &me.auth.header().await?, whole.into()).await?;
                if !r.status().is_success() {
                    bail!("HTTP {}: {}", r.status(), r.text().await.unwrap_or_default().chars().take(300).collect::<String>());
                }
                let (mut buf, mut stream) = (vec![], r.bytes_stream());
                while let Some(chunk) = stream.next().await {
                    buf.extend_from_slice(&chunk?);
                    while let Some(p) = buf.iter().position(|&c| c == b'\n') {
                        let line: Vec<u8> = buf.drain(..=p).collect();
                        let Some(v) = crate::vision::sse_json(&line) else { continue };
                        if v["type"] == "response.completed" {
                            let r = &v["response"];
                            me.keep(number, &r["id"], r["output"].as_array().cloned().unwrap_or_default(), std::mem::take(&mut said));
                        }
                        // nobody waits for it any more: that also ends the request
                        if tx.send(v).is_err() {
                            return Ok(());
                        }
                    }
                }
                anyhow::Ok(())
            };
            if let Err(e) = wanted(&tx, went).await {
                let _ = tx.send(json!({"type": "error", "message": me.auth.redact(&format!("{e:#}"))}));
            }
        });
        Ok(Answer { lane, events })
    }

    /// This answer can be gone on from. All of it belongs to the conversation: DeepSeek turns down a request without the thoughts that
    /// led to an earlier step.
    fn keep(&self, number: u64, id: &Value, answer: Vec<Value>, mut said: Vec<Arc<str>>) {
        let Some(id) = id.as_str() else { return };
        said.extend(answer.into_iter().map(|i| i.to_string().into()));
        let stats = compact_inline_images(&mut said, IMAGE_COMPACT_TRIGGER, IMAGE_COMPACT_KEEP);
        if stats.compacted_images > 0 {
            self.log.ev(
                "kv_compact",
                json!({
                    "before": stats.images_before,
                    "after": stats.images_after,
                    "compacted": stats.compacted_images,
                    "bytes_saved": stats.bytes_saved,
                }),
            );
        }
        let mut s = self.state.lock().unwrap();
        if s.number == number {
            s.told.push_back((id.into(), said));
            if s.told.len() > KEPT {
                s.told.pop_front();
            }
        }
    }

    /// Ask on the connection with this number. `not`: the lane of the answer it goes on from, which other questions may still need.
    pub fn ask(&self, number: u64, mut body: Value, not: Option<&str>) -> Result<Answer> {
        if let Some(http) = &self.http {
            return self.tell_all(http, number, body);
        }
        let mut s = self.state.lock().unwrap();
        let out = s.out.clone().filter(|_| s.number == number).context("长连接已断开")?;
        let lane = if self.single {
            // what comes back does not say which question it answers
            if !s.lanes.is_empty() {
                bail!("上一个请求还没有结束");
            }
            String::new()
        } else {
            let mut lanes = (s.turn..s.turn + LANES).map(|i| (i, format!("lane-{}", i % LANES)));
            let Some((i, lane)) = lanes.find(|(_, l)| !s.lanes.contains_key(l) && not != Some(l)) else {
                bail!("并发请求过多");
            };
            s.turn = (i + 1) % LANES;
            lane
        };
        let (tx, events) = mpsc::unbounded_channel();
        s.lanes.insert(lane.clone(), tx);
        s.stirred = Some(Instant::now());
        drop(s);
        let b = body.as_object_mut().context("请求格式错误")?;
        b.insert("type".into(), json!("response.create"));
        if !self.single {
            b.insert("stream_id".into(), json!(lane));
        }
        b.remove("stream");
        // the other side keeps the conversation itself and does not know the field
        b.get_mut("input").and_then(Value::as_array_mut).into_iter().flatten().for_each(as_sent);
        out.send(body.to_string()).ok().context("长连接已断开")?;
        Ok(Answer { lane, events })
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Answers every question that comes over a WebSocket by what `reply` says: events, each some milliseconds after the one before.
    /// The lane is added to them. None: the connection breaks.
    pub async fn stand_in(reply: impl Fn(&Value) -> Option<Vec<(u64, Value)>> + Send + Sync + 'static) -> (String, mpsc::UnboundedReceiver<Value>) {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", server.local_addr().unwrap());
        let ((tx, rx), reply) = (mpsc::unbounded_channel(), Arc::new(reply));
        tokio::spawn(async move {
            while let Ok((s, _)) = server.accept().await {
                let (tx, reply) = (tx.clone(), reply.clone());
                tokio::spawn(async move {
                    let Ok(ws) = tokio_tungstenite::accept_async(s).await else { return };
                    let (mut write, mut read) = ws.split();
                    let (back, mut out) = mpsc::unbounded_channel::<Option<String>>();
                    tokio::spawn(async move {
                        while let Some(Some(t)) = out.recv().await {
                            if write.send(Message::text(t)).await.is_err() {
                                break;
                            }
                        }
                        let _ = write.close().await;
                    });
                    while let Some(Ok(m)) = read.next().await {
                        let Message::Text(t) = m else { continue };
                        let q: Value = serde_json::from_str(&t).unwrap();
                        let (lane, events, back) = (q["stream_id"].clone(), reply(&q), back.clone());
                        let _ = tx.send(q);
                        tokio::spawn(async move {
                            let Some(events) = events else { return drop(back.send(None)) };
                            for (ms, mut e) in events {
                                tokio::time::sleep(Duration::from_millis(ms)).await;
                                if !lane.is_null() {
                                    e["stream_id"] = lane.clone();
                                }
                                let _ = back.send(Some(e.to_string()));
                            }
                        });
                    }
                });
            }
        });
        (url, rx)
    }

    pub async fn connected(l: &Line) -> u64 {
        l.open();
        for _ in 0..200 {
            if let Some(n) = l.number() {
                return n;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no connection");
    }

    /// Whoever pays for every question must not pay for one that nobody waits for any more, even if nothing has come of it yet.
    #[tokio::test]
    async fn a_request_ends_with_whoever_waits_for_it() {
        use tokio::io::AsyncReadExt;
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut to = crate::config::Config::default().named("deepseek").unwrap();
        to.url = format!("http://{}", server.local_addr().unwrap());
        let dir = std::env::temp_dir().join(format!("sayhand-called-off-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let line = Line::telling_all(to, Auth::Key(crate::key::Key::fake("test")), Log::open(&dir, true).unwrap(), crate::vision::client().unwrap());
        let number = connected(&line).await;
        let answer = line.ask(number, json!({"model": "m", "input": [{"role": "user", "content": []}]}), None).unwrap();
        let (mut s, _) = server.accept().await.unwrap();
        let mut b = vec![];
        while !String::from_utf8_lossy(&b).contains("\"m\"") {
            assert!(s.read_buf(&mut b).await.unwrap() > 0);
        }
        assert!(tokio::time::timeout(Duration::from_millis(100), s.read_buf(&mut b)).await.is_err(), "it waits for the answer");
        drop(answer);
        let end = tokio::time::timeout(Duration::from_secs(3), s.read_buf(&mut b)).await.expect("the request goes on");
        assert!(matches!(end, Ok(0) | Err(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Answers one request after another with these statuses, and counts them.
    async fn answering(statuses: Vec<u16>) -> (String, Arc<Mutex<Vec<u16>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (url, left) = (format!("http://{}", server.local_addr().unwrap()), Arc::new(Mutex::new(statuses)));
        let mine = left.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = server.accept().await {
                let mut b = vec![];
                while !b.ends_with(b"{}") && s.read_buf(&mut b).await.unwrap_or(0) > 0 {}
                let status = mine.lock().unwrap().remove(0);
                let _ = s.write_all(format!("HTTP/1.1 {status} X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").as_bytes()).await;
            }
        });
        (url, left)
    }

    #[tokio::test]
    async fn the_usual_address_is_there_when_the_strict_one_is_not() {
        use crate::config::{Api, DEEPSEEK};
        let dir = std::env::temp_dir().join(format!("sayhand-strict-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let provider = |text: &str| {
            std::fs::write(dir.join("s.toml"), text).unwrap();
            crate::config::Config::load(&dir.join("s.toml"), Some(DEEPSEEK), None).unwrap().provider
        };
        let p = provider("");
        assert_eq!((p.api, p.strict().as_deref(), p.at("models").as_str()), (Api::DeepSeek, Some("https://api.deepseek.com/beta/responses"), "https://api.deepseek.com/models"));
        assert_eq!(provider("[provider.deepseek]\nurl = \"https://example.com/v1\"").strict(), None, "somebody else's address is taken as it is");
        std::fs::remove_dir_all(&dir).unwrap();
        // strict, usual, what comes back, and whether it is the usual one from then on
        for (strict, usual, back, loose) in [(200, 500, 200, false), (429, 200, 429, false), (404, 200, 200, true), (400, 400, 400, false)] {
            let ((a, _), (b, left)) = (answering(vec![strict]).await, answering(vec![usual]).await);
            let to = Provider { url: b, loose: Arc::default(), ..p.clone() };
            let r = post_to(&crate::vision::client().unwrap(), Some(a), &to, &HeaderValue::from_static("x"), Bytes::from_static(b"{}")).await.unwrap();
            assert_eq!((r.status().as_u16(), to.loose.load(Ordering::Relaxed)), (back, loose), "{strict} {usual}");
            assert_eq!(left.lock().unwrap().is_empty(), matches!(strict, 400 | 404));
        }
        p.loose.store(true, Ordering::Relaxed);
        assert_eq!(p.clone().strict(), None, "for all that belongs to this run");
    }

    #[test]
    fn what_has_no_parts_stays_as_it_is() {
        let result = json!({"type": "function_call_output", "call_id": "c", "output": "done"});
        for f in [as_sent, as_kept] {
            let mut r = result.clone();
            f(&mut r);
            assert_eq!(r, result);
        }
    }

    #[tokio::test]
    async fn our_own_marks_do_not_go_out_on_the_line() {
        let dir = std::env::temp_dir().join(format!("sayhand-marks-{}", std::process::id()));
        let (url, mut got) = stand_in(|_| Some(vec![(0, json!({"type": "response.completed"}))])).await;
        let l = Line::new(&url, Auth::Key(crate::key::Key::fake("test")), Log::open(&dir, true).unwrap());
        let n = connected(&l).await;
        let mut part = json!({"type": "input_text", "text": "a part"});
        part[ONCE] = json!(true);
        l.ask(n, json!({"input": [{"type": "function_call_output", "call_id": "c", "output": "done"}, {"role": "user", "content": [part, {"type": "input_text", "text": "all"}]}]}), None).unwrap();
        let q = got.recv().await.unwrap();
        let result = json!({"type": "function_call_output", "call_id": "c", "output": "done"});
        let sent = json!([result, {"role": "user", "content": [{"type": "input_text", "text": "a part"}, {"type": "input_text", "text": "all"}]}]);
        assert_eq!(q["input"], sent, "all of it is sent, without the mark and with nothing added");
        let mut kept = result.clone();
        as_kept(&mut kept);
        assert_eq!(kept, result);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn without_names_one_question_follows_the_other() {
        let dir = std::env::temp_dir().join(format!("sayhand-one-lane-{}", std::process::id()));
        let (url, mut got) = stand_in(|q| Some(vec![(30, json!({"type": "response.created"})), (0, json!({"type": "response.completed", "n": q["input"]}))])).await;
        let l = Line::new(&url, Auth::Key(crate::key::Key::fake("test")), Log::open(&dir, true).unwrap()).on_one_lane(true);
        let n = connected(&l).await;
        for i in 1..=2 {
            let mut a = l.ask(n, json!({"input": i}), Some("")).unwrap();
            assert!(l.ask(n, json!({"input": 9}), None).is_err(), "nobody could tell the answers apart");
            assert_eq!(a.events.recv().await.unwrap()["type"], "response.created");
            assert_eq!(a.events.recv().await.unwrap()["n"], i);
            assert!(a.events.recv().await.is_none());
            assert!(got.recv().await.unwrap().get("stream_id").is_none(), "the plan turns that down");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With a plan one lane is all there is. An answer that somebody reads is left alone; one that nobody reads any more may never end, and
    /// must not stand in the way of every later question.
    #[tokio::test]
    async fn a_lane_whose_answer_never_ends_is_free_again() {
        let dir = std::env::temp_dir().join(format!("sayhand-stuck-lane-{}", std::process::id()));
        let (url, _got) = stand_in(|q| {
            let (begins, ends) = (json!({"type": "response.created"}), json!({"type": "response.completed"}));
            Some(if q["input"] == "never ends" { vec![(0, begins)] } else { vec![(0, begins), (300, ends)] })
        })
        .await;
        let l = Line::new(&url, Auth::Key(crate::key::Key::fake("test")), Log::open(&dir, true).unwrap()).on_one_lane(true);
        let n = connected(&l).await;
        // slow, but somebody reads it: it comes to its end, whatever is asked for in the meantime
        let mut read = l.ask(n, json!({"input": "slow"}), None).unwrap();
        assert_eq!(read.events.recv().await.unwrap()["type"], "response.created");
        l.open();
        let _ = l.number();
        assert!(l.ask(n, json!({"input": "too early"}), None).is_err());
        assert_eq!(read.events.recv().await.expect("nobody may cut this one off")["type"], "response.completed");
        drop(read);
        // begun, never ended, and given up by whoever read it
        let n = connected(&l).await;
        let mut stuck = l.ask(n, json!({"input": "never ends"}), None).unwrap();
        assert_eq!(stuck.events.recv().await.unwrap()["type"], "response.created");
        drop(stuck);
        let mut next = None;
        for _ in 0..300 {
            l.open();
            next = l.number().and_then(|n| l.ask(n, json!({"input": "next"}), None).ok());
            if next.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let mut next = next.expect("the lane is still taken by an answer that nobody reads");
        for kind in ["response.created", "response.completed"] {
            assert_eq!(next.events.recv().await.unwrap()["type"], kind);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn several_questions_at_a_time_each_get_their_own_answer() {
        let dir = std::env::temp_dir().join(format!("sayhand-line-{}", std::process::id()));
        let (url, mut got) = stand_in(|q| {
            let n = q["input"].as_u64().unwrap();
            (n < 9).then(|| vec![(80 / n, json!({"type": "response.created", "n": n})), (20, json!({"type": "response.completed", "n": n}))])
        })
        .await;
        let l = Line::new(&url, Auth::Key(crate::key::Key::fake("test")), Log::open(&dir, true).unwrap());
        assert!(l.number().is_none() && l.ask(1, json!({}), None).is_err(), "nothing without a connection");
        let n = connected(&l).await;
        let ask = |v: u64, not: Option<&str>| l.ask(n, json!({"input": v, "stream": true}), not).unwrap();
        let (mut a, mut b) = (ask(1, None), ask(4, Some("lane-1")));
        assert_eq!((a.lane.as_str(), b.lane.as_str()), ("lane-0", "lane-2"), "the lane that is still needed is left alone");
        for (x, n) in [(&mut b, 4), (&mut a, 1)] {
            for kind in ["response.created", "response.completed"] {
                let e = x.events.recv().await.unwrap();
                assert_eq!((e["type"].as_str(), e["n"].as_u64()), (Some(kind), Some(n)));
            }
            assert!(x.events.recv().await.is_none(), "that was all");
        }
        let q = got.recv().await.unwrap();
        assert_eq!((q["type"].as_str(), q.get("stream")), (Some("response.create"), None));
        // the connection breaks: whoever waits is told, and a new one gets another number
        let mut c = ask(9, None);
        assert!(c.events.recv().await.is_none() && l.number().is_none());
        assert!(connected(&l).await > n && l.ask(n, json!({}), None).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn user_with_img(label: &str, payload: &str, fmt: &str) -> Arc<str> {
        let img = match fmt {
            "chat" => json!({"type": "image_url", "image_url": {"url": payload}}),
            "messages" => json!({"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": payload}}),
            _ => json!({"type": "input_image", "image_url": payload, "detail": "original"}),
        };
        json!({"role": "user", "content": [{"type": "input_text", "text": label}, img]}).to_string().into()
    }

    #[test]
    fn block_hysteresis_compacts_in_blocks_and_preserves_assistant_reasoning() {
        let fake_url = format!("data:image/jpeg;base64,{}", "A".repeat(4096));
        let mut said: Vec<Arc<str>> = vec![];
        for i in 0..7 {
            said.push(user_with_img(&format!("turn {i}"), &fake_url, "responses"));
            said.push(json!({"role": "assistant", "reasoning_content": format!("think-{i}"), "content": "ok"}).to_string().into());
        }
        let ptr_before = Arc::as_ptr(&said[0]);
        let s7 = compact_inline_images(&mut said, IMAGE_COMPACT_TRIGGER, IMAGE_COMPACT_KEEP);
        assert_eq!(s7.compacted_images, 0);
        assert_eq!(s7.images_before, 7);
        assert_eq!(Arc::as_ptr(&said[0]), ptr_before, "below trigger must mutate zero bytes");

        // 8th image triggers a single block compaction 8 -> 4.
        said.push(user_with_img("turn 7", &fake_url, "responses"));
        let s8 = compact_inline_images(&mut said, IMAGE_COMPACT_TRIGGER, IMAGE_COMPACT_KEEP);
        assert_eq!((s8.images_before, s8.images_after, s8.compacted_images), (8, 4, 4));
        assert!(s8.bytes_saved > 15_000, "bytes_saved={}", s8.bytes_saved);
        assert!(said[0].contains(ARCHIVED_IMAGE_PLACEHOLDER));
        assert!(said[1].contains("think-0"), "assistant reasoning must never be dropped");
        assert!(said.last().unwrap().contains("data:image/jpeg;base64,"));

        // Turns 9..11 (images 5..7) stay untouched — hysteresis keeps KV prefix hot.
        let ptr_after_compact = Arc::as_ptr(&said[0]);
        for i in 8..11 {
            said.push(user_with_img(&format!("turn {i}"), &fake_url, "responses"));
            let st = compact_inline_images(&mut said, IMAGE_COMPACT_TRIGGER, IMAGE_COMPACT_KEEP);
            assert_eq!(st.compacted_images, 0);
            assert_eq!(Arc::as_ptr(&said[0]), ptr_after_compact);
        }

        // 12th turn (8th inline image) triggers second block compaction.
        said.push(user_with_img("turn 11", &fake_url, "responses"));
        let s12 = compact_inline_images(&mut said, IMAGE_COMPACT_TRIGGER, IMAGE_COMPACT_KEEP);
        assert_eq!((s12.images_before, s12.images_after, s12.compacted_images), (8, 4, 4));
    }

    #[test]
    fn compact_inline_images_handles_chat_and_messages_formats() {
        let mut chat = vec![
            user_with_img("c0", "data:image/jpeg;base64,XXXX", "chat"),
            user_with_img("c1", "data:image/jpeg;base64,YYYY", "chat"),
        ];
        let st = compact_inline_images(&mut chat, 2, 1);
        assert_eq!((st.images_before, st.images_after, st.compacted_images), (2, 1, 1));
        assert!(chat[0].contains(r#""type":"text""#) && chat[0].contains(ARCHIVED_IMAGE_PLACEHOLDER));

        let mut msgs = vec![
            user_with_img("m0", "AAAA", "messages"),
            user_with_img("m1", "BBBB", "messages"),
        ];
        let st = compact_inline_images(&mut msgs, 2, 1);
        assert_eq!((st.images_before, st.images_after, st.compacted_images), (2, 1, 1));
        assert!(msgs[0].contains(ARCHIVED_IMAGE_PLACEHOLDER));
    }

    #[test]
    fn ephemeral_lines_are_sent_once_and_stripped_from_kept_history() {
        let raw = "The user says: 打开微信\n[EPHEMERAL] toast=已复制\n[OCR_HINT] 临时气泡\nSomeone who hears and watches everything says (names may be wrong): foo\nIt is 2026-12-31 12:00:00. Nothing on the screen has changed for 120 ms. The user's mouse pointer is at (100, 200), and they hold down nothing.\nclick(100, 200) -> done";
        let mut sent = json!({"role": "user", "content": [{"type": "input_text", "text": raw}]});
        as_sent(&mut sent);
        assert_eq!(sent["content"][0]["text"].as_str().unwrap(), raw);

        // as_kept strips only explicit transient tags so normal turns stay byte-identical for KV prefix reuse.
        let mut kept = json!({"role": "user", "content": [{"type": "input_text", "text": raw}]});
        as_kept(&mut kept);
        let cleaned_kept = kept["content"][0]["text"].as_str().unwrap();
        assert!(!cleaned_kept.contains("[EPHEMERAL]") && !cleaned_kept.contains("[OCR_HINT]"));
        assert!(cleaned_kept.contains("The user says: 打开微信") && cleaned_kept.contains("It is 2026-12-31"));

        // Block compaction calls strip_ephemeral_text to also drop stale clock/pointer/murmur lines.
        let cleaned_full = strip_ephemeral_text(raw);
        assert_eq!(cleaned_full, "The user says: 打开微信\nclick(100, 200) -> done");
    }
}
