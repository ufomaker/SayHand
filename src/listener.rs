//! gpt-live-1.2 as somebody who writes along: every sound goes to it over a WebSocket, letters come back. It judges nothing, is asked nothing,
//! and its voice is never played. Where a sentence ends this computer notices by itself, as with anybody else who writes along (see
//! `word_by_word`). Live says of each piece how much of the sound it had heard by then, so it is known when nothing more can follow.
use crate::agent::ListenEv;
use crate::audio::{CHUNK, RATE};
use crate::config::at;
use crate::key::Key;
use crate::ledger::{LIVE_PER_MIN, Ledger};
use crate::log::Log;
use crate::voice::{self, Cut, Gate};
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

/// The server answers pings; without any sign of life for this long the connection is dead.
const NO_LIFE: Duration = Duration::from_secs(20);
/// Money is booked every this many chunks (10 s), so a crash or a long session never hides cost.
const BOOK_EVERY: usize = 250;
/// Letters from so many ms after the last sound of a voice are the last ones. Of 60 recorded sentences the last word was written down 0.25 to
/// 0.67 s of sound after its end, and was here after 0.65 to 1.07 s: with this rule none lost a word, and half of them waited 1.0 s.
const THROUGH: u64 = 300;
/// And that long nothing else has come.
const SETTLED: Duration = Duration::from_millis(120);
/// So long after the end of a voice the words are taken for complete in any case, and so long after it that is certain.
const LATEST: Duration = Duration::from_millis(1100);
const CERTAIN: Duration = Duration::from_millis(1300);
/// Somebody was heard, and no word has come of it.
const NO_WORDS: Duration = Duration::from_millis(1500);
/// Letters of a voice that this computer has not noticed are about so old.
const BEHIND: Duration = Duration::from_millis(600);
/// So many chunks back it is known where in the sound of the session they lie.
const PLACES: usize = 128;

const RULES: &str = "You write down what you hear, and nothing else. The user may speak any language, most often Chinese.

Backchannel policy: Never make listening sounds. Stay completely silent at all times. Do not greet, confirm, repeat, answer or acknowledge.

Interruption policy: Never speak, whatever the user says.

Delegation policy: Never delegate. Another program reads the transcript and does the work.";

/// How Live is reached.
pub struct Listener {
    pub model: String,
    pub url: String,
    pub key: Key,
}

/// So much of a pause stays when the rest of it is left out, in chunks.
const PAUSE_KEPT: usize = 5;
/// Below this it is silence.
const QUIET: u16 = 330;

/// What was said before the session was there had to wait. Live does not listen faster than people speak, so its words would come late for as
/// long as the session lasts. Until it has caught up, it does not get to hear all of the silence.
#[derive(Default)]
struct Late {
    /// So many chunks behind.
    chunks: usize,
    quiet: usize,
}

impl Late {
    fn leaves_out(&mut self, chunk: &[i16]) -> bool {
        self.quiet = if chunk.iter().all(|s| s.unsigned_abs() < QUIET) { self.quiet + 1 } else { 0 };
        let out = self.chunks > 0 && self.quiet > PAUSE_KEPT;
        self.chunks -= out as usize;
        out
    }
}

/// What somebody says until they stop for a moment.
struct Turn {
    began: Instant,
    /// The last sound of a voice, and where that lies in the sound of the session, in ms.
    ended: Instant,
    place: u64,
    /// When Live has heard it.
    heard: Instant,
    /// Since when nobody has been speaking.
    cut: Option<Instant>,
    /// When the last letters came, and up to where they go.
    last: Option<(Instant, u64)>,
    /// Only the letters say that there was a voice.
    unnoticed: bool,
}

impl Turn {
    fn new(began: Instant, now: Instant) -> Self {
        Self { began, ended: now, place: 0, heard: now, cut: None, last: None, unnoticed: false }
    }

    /// From when on these are taken for all the words; None: somebody is speaking. `respond`: the user is waited for so long.
    fn settles(&self, respond: Duration) -> Option<Instant> {
        let written = match self.last {
            None => self.heard + NO_WORDS,
            Some((t, to)) if to >= self.place + THROUGH && !self.unnoticed => t + SETTLED,
            Some((t, _)) => (self.heard + LATEST).max(t + SETTLED),
        };
        Some(self.cut?.max(written).max(self.ended + respond))
    }

    fn closes(&self, respond: Duration) -> Option<Instant> {
        Some(self.settles(respond)?.max(self.heard + CERTAIN))
    }
}

/// Knows from the sound when somebody speaks, and from the letters whether all of it is written down.
struct Ear {
    gate: Gate,
    respond: Duration,
    /// When Live began to listen.
    started: Instant,
    /// So much sound it has got, and how much it was at each of the last chunks, the newest first.
    place: u64,
    places: VecDeque<u64>,
    turn: Option<Turn>,
    /// When the words that were passed on last had been spoken, until it is said that these were all.
    wrote: Option<Instant>,
    /// More is coming.
    more: bool,
}

impl Ear {
    fn new(started: Instant, respond: Duration) -> Self {
        Self { gate: Gate::along(), respond, started, place: 0, places: VecDeque::new(), turn: None, wrote: None, more: false }
    }

    /// The next 40 ms, recorded at `then`. `told`: Live gets to hear them.
    fn sound(&mut self, chunk: &[i16], then: Instant, told: bool) {
        self.place += told as u64 * voice::LENGTH.as_millis() as u64;
        self.places.push_front(self.place);
        self.places.truncate(PLACES);
        for cut in self.gate.hear(chunk) {
            match cut {
                Cut::Begun => self.turn = Some(Turn::new(then - voice::LENGTH * voice::WORD as u32, then)),
                Cut::On => self.turn = Some(Turn::new(then - voice::LENGTH, then)),
                Cut::Try(_, ago) => self.stops(ago, then),
                Cut::Stands => {}
            }
        }
        let quiet = self.gate.quiet() as u32;
        if let Some(t) = self.turn.as_mut().filter(|t| t.cut.is_none()) {
            t.ended = then - voice::LENGTH * quiet;
        }
    }

    /// Nobody has been speaking for `ago` chunks.
    fn stops(&mut self, ago: usize, then: Instant) {
        let place = self.places.get(ago).or(self.places.back()).copied().unwrap_or(0);
        let started = self.started;
        if let Some(t) = self.turn.as_mut().filter(|t| t.cut.is_none()) {
            t.ended = (then - voice::LENGTH * ago as u32).max(t.began);
            // sound that had to wait goes to Live at once, but it listens no faster than people speak
            (t.place, t.heard, t.cut) = (place, t.ended.max(started + Duration::from_millis(place)), Some(then));
        }
    }

    /// Something was written down, up to `to` in the sound of the session. When it was spoken: from, until.
    fn letters(&mut self, to: u64, now: Instant) -> (Instant, Instant) {
        let t = self.turn.get_or_insert_with(|| Turn { unnoticed: true, ..Turn::new(now - BEHIND, now) });
        if t.unnoticed {
            (t.ended, t.heard, t.cut) = (now - BEHIND, now - BEHIND, Some(now));
        }
        t.last = Some((now, to));
        self.wrote = Some(t.ended);
        (t.began, t.ended)
    }

    /// When something has to be looked at, although nothing comes from anywhere.
    fn due(&self) -> Option<Instant> {
        self.turn.as_ref().and_then(|t| if self.more { t.settles(self.respond) } else { t.closes(self.respond) })
    }

    /// Whether more is coming, and whether that is certain.
    fn news(&mut self, now: Instant) -> Vec<ListenEv> {
        let mut out = vec![];
        let Some(t) = &self.turn else { return out };
        let more = t.settles(self.respond).is_none_or(|s| s > now);
        if more != std::mem::replace(&mut self.more, more) {
            out.push(ListenEv::Coming(more));
            if !more && let Some(ended) = self.wrote.take() {
                out.push(ListenEv::Pause(if t.last.is_some() { t.ended } else { ended }));
            }
        }
        if !more && t.closes(self.respond).is_some_and(|c| c <= now) {
            self.turn = None;
            out.push(ListenEv::Closed);
        }
        out
    }
}

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

impl Listener {
    /// Until the microphone is closed or the connection ends; then `Down` comes, exactly once. `respond`: so long after a voice what was said
    /// counts as all of it, if the words are there by then.
    pub async fn listen(self: Arc<Self>, sound: mpsc::UnboundedReceiver<Vec<i16>>, respond: Duration, ledger: Ledger, log: Log, on: impl Fn(ListenEv)) {
        let mut sent = 0;
        let r = self.serve(sound, respond, &ledger, &log, &on, &mut sent).await;
        // seconds reported by the server win over our own count
        let secs = match &r {
            Ok(Some(s)) => *s,
            _ => (sent * CHUNK) as f64 / RATE as f64,
        };
        let booked = (sent / BOOK_EVERY * 10) as f64;
        ledger.charge("listener", ((secs - booked) / 60.0 * LIVE_PER_MIN).max(0.0), json!({"model": self.model, "session_seconds": secs}));
        on(ListenEv::Down { error: r.err().map(|e| self.key.redact(&format!("{e:#}"))) });
    }

    async fn open(&self) -> Result<Socket> {
        let mut req = at(&self.url, "live/sessions").replacen("http", "ws", 1).into_client_request()?;
        req.headers_mut().insert("Authorization", self.key.bearer());
        let connect = tokio::time::timeout(Duration::from_secs(10), crate::proxy::connect(req));
        let (mut ws, _) = connect.await.context("连接 Live 超时")?.context("连接 Live 失败")?;
        let session = json!({
            "model": self.model, "instructions": RULES, "speech_eagerness": "low", "store": false,
            "audio": {"format": {"type": "audio/pcm", "rate": RATE}, "output": {"voice": "marin"}},
            "delegation": {"type": "client", "acknowledgement_delay_ms": 800},
        });
        ws.send(Message::text(json!({"type": "session.start", "session": session}).to_string())).await?;
        Ok(ws)
    }

    /// The seconds the server has counted, if it has said so.
    async fn serve(&self, mut sound: mpsc::UnboundedReceiver<Vec<i16>>, respond: Duration, ledger: &Ledger, log: &Log, on: &impl Fn(ListenEv), sent: &mut usize) -> Result<Option<f64>> {
        let t0 = Instant::now();
        let mut ws = self.open().await?;
        let deadline = tokio::time::sleep(Duration::from_secs(10));
        tokio::pin!(deadline);
        let (mut ping, mut alive) = (tokio::time::interval(Duration::from_secs(5)), Instant::now());
        let (mut kinds, mut late) = (HashSet::new(), Late::default());
        // there from the moment the session has started; and whether the microphone is still open
        let (mut ear, mut open) = (None::<Ear>, true);
        loop {
            let (up, due) = (ear.is_some(), ear.as_ref().and_then(Ear::due));
            tokio::select! {
                // chunks queue up in the channel until the session has started, so the first words are not lost
                c = sound.recv(), if up && open => {
                    let now = Instant::now();
                    let Some(c) = c else {
                        open = false;
                        ws.send(Message::text(json!({"type": "session.close"}).to_string())).await?;
                        deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(5));
                        continue;
                    };
                    if *sent == 0 {
                        log.audio_started();
                    }
                    let out = late.leaves_out(&c);
                    ear.as_mut().expect("just looked").sound(&c, now - voice::LENGTH * sound.len() as u32, !out);
                    if out {
                        if late.chunks == 0 {
                            log.ev("caught_up", json!({"s": t0.elapsed().as_secs_f64()}));
                        }
                    } else {
                        let bytes: Vec<u8> = c.iter().flat_map(|s| s.to_le_bytes()).collect();
                        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
                        ws.send(Message::text(json!({"type": "session.input_audio.append", "audio": b64}).to_string())).await?;
                        *sent += 1;
                        if sent.is_multiple_of(BOOK_EVERY) {
                            ledger.charge("listener", LIVE_PER_MIN / 6.0, json!({"model": self.model, "seconds": 10}));
                        }
                    }
                }
                _ = tokio::time::sleep_until(due.unwrap_or(t0).into()), if due.is_some() => {}
                _ = ping.tick(), if up && open => {
                    if alive.elapsed() > NO_LIFE {
                        bail!("Live {} 秒无响应", NO_LIFE.as_secs());
                    }
                    if alive.elapsed() > Duration::from_secs(4) {
                        ws.send(Message::Ping(Default::default())).await?;
                    }
                }
                _ = &mut deadline, if !up || !open => {
                    if !open { return Ok(None) }
                    bail!("Live 会话 10 秒内没有就绪");
                }
                got = ws.next() => {
                    alive = Instant::now();
                    let e: Value = match got {
                        Some(Ok(Message::Text(t))) => serde_json::from_str(&t)?,
                        Some(Ok(m)) if !m.is_close() => continue,
                        _ if !open => return Ok(None),
                        Some(Ok(Message::Close(Some(c)))) => bail!("Live 断开：{}", c.reason),
                        Some(Err(e)) => return Err(e.into()),
                        _ => bail!("Live 连接断开"),
                    };
                    let kind = e["type"].as_str().unwrap_or("");
                    if kinds.insert(kind.to_string()) {
                        log.ev("live_first", json!({"type": kind}));
                    }
                    match (kind, &mut ear) {
                        ("session.started", _) => {
                            late.chunks = sound.len();
                            log.ev("behind", json!({"ms": late.chunks * voice::LENGTH.as_millis() as usize}));
                            ear = Some(Ear::new(alive, respond));
                            on(ListenEv::Up { ms: t0.elapsed().as_millis() as u64 });
                        }
                        ("session.input_transcript.delta", Some(ear)) => {
                            let text = e["delta"].as_str().unwrap_or("").to_string();
                            if !text.is_empty() {
                                let (began, ended) = ear.letters(e["end_ms"].as_u64().unwrap_or(0), alive);
                                on(ListenEv::Words { text, began, ended, more: true });
                            }
                        }
                        // answering every delegation at once keeps the model from talking
                        ("session.delegation.created", _) => {
                            let done = json!({"type": "session.thinking.append", "delegation_id": e["delegation"]["id"], "content": "Done."});
                            ws.send(Message::text(done.to_string())).await?;
                        }
                        ("session.closed", _) => return if open { Err(anyhow!("Live 会话被服务端关闭")) } else { Ok(e["usage"]["seconds"].as_f64()) },
                        ("error", None) => bail!("Live 拒绝会话：{}", e["error"]),
                        ("error", _) => {
                            let t = self.key.redact(&e["error"].to_string());
                            log.ev("ears_error", json!({"body": t}));
                            on(ListenEv::Warn(format!("Live：{t}")));
                        }
                        _ => {}
                    }
                }
            }
            if let Some(ear) = &mut ear {
                ear.news(Instant::now()).into_iter().for_each(on);
            }
        }
    }
}

#[cfg(test)]
#[path = "listener_tests.rs"]
mod tests;
