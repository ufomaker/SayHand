//! The microphone is always open and no model listens to it, as in `open_mic`; but what is said is written down while it is being said. Nothing
//! leaves this computer before somebody speaks, and a fifth of a second after they have stopped the sentence is closed. Only sound costs money
//! there, so a line that stays open in silence costs nothing.
//!
//! The letters are there 0.2 s after the voice, but the word that they were all comes only half a second later. Nobody waits for that: once
//! nothing has been added for `SETTLED`, and the user has paused for as long as they want to be waited for, they are taken for all of it, and
//! whoever is at work is asked. If a last word comes after all, it is asked again. Only a yes to something that cannot be taken back waits for
//! that word.
//!
//! Whom it was meant for nobody says beforehand. The model at work sees the words, what was said before, and the screen, and does nothing if it
//! was not for us. When it has found nothing to do several times in a row, people are talking to each other: until it does something again
//! it is asked only after a longer pause.
use super::*;
use crate::transcriber::Transcriber;
use crate::voice::{self, Cut, Gate};
use crate::write_along::{PING_EVERY, Socket, Writer};
use crate::hearing::Told;
use anyhow::{Result, bail};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::future::pending;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;

/// Nothing has been added for so long, and nobody speaks: these were all the words. Of 150 sentences 28 had a last word that came later still;
/// with 0.2 s there were 4, but every sentence would have waited for that.
const SETTLED: Duration = Duration::from_millis(120);
/// Somebody was heard, and no word has come of it.
const NO_WORDS: Duration = Duration::from_millis(1500);
/// So long after its end a sentence has to be closed, or the line is dead.
const CLOSED: Duration = Duration::from_secs(6);
/// Whoever has spoken so short a time ago will most likely do so again, so a line that was lost is made anew at once.
const RECENT: Duration = Duration::from_secs(600);
/// Between two attempts to get a line.
const AGAIN: Duration = Duration::from_millis(500);
const AGAIN_MOST: u32 = 6;
/// Whatever could not be written down over so many lines never will be.
const LINES: u32 = 3;
/// A word begins more softly than anything that is noticed, so so many pieces from before go along.
const BEFORE: usize = 5;

/// What was said between two pauses, while it is being written down.
struct Turn {
    /// All of it, for the case that it has to be told once more over another line, and how much of it was told.
    sound: Vec<i16>,
    told: usize,
    /// The other side knows that this was the end.
    committed: bool,
    item: Option<String>,
    words: String,
    /// So much of them has been passed on.
    given: String,
    began: Instant,
    /// The last sound of a voice.
    ended: Instant,
    /// Since when nothing more belongs to it.
    cut: Option<Instant>,
    /// When the first and the last letters came.
    first: Option<Instant>,
    last: Option<Instant>,
    /// When it was said that this was all of it.
    closed: Option<Instant>,
    /// Over so many lines it has been told.
    lines: u32,
}

impl Turn {
    fn new(sound: Vec<i16>, began: Instant, now: Instant) -> Self {
        Self { sound, told: 0, committed: false, item: None, words: String::new(), given: String::new(), began, ended: now, cut: None, first: None, last: None, closed: None, lines: 0 }
    }

    /// From when on these are taken for all the words; None: not before something else happens. `respond`: the user is waited for so long.
    fn settles(&self, respond: Duration) -> Option<Instant> {
        let cut = self.cut?;
        let written = match self.last {
            _ if self.closed.is_some() => cut,
            Some(l) => l.max(cut) + SETTLED,
            None => cut + NO_WORDS,
        };
        Some(written.max(self.ended + respond))
    }

    fn anew(&mut self) {
        (self.told, self.committed, self.item, self.lines) = (0, false, None, self.lines + 1);
        self.words.clear();
    }
}

/// The next thing that comes over the line, if there is one. None: only a sign of life. An error means that it is gone.
async fn next(line: Option<&mut Socket>) -> Result<Option<Value>> {
    let Some(ws) = line else { return pending().await };
    match ws.next().await {
        Some(Ok(Message::Text(t))) => Ok(Some(serde_json::from_str(&t)?)),
        Some(Ok(Message::Close(c))) => bail!("连接断开：{}", c.map(|c| c.reason.to_string()).unwrap_or_default()),
        Some(Ok(_)) => Ok(None),
        Some(Err(e)) => Err(e.into()),
        None => bail!("连接断开"),
    }
}

async fn made(line: Option<&mut JoinHandle<Result<Socket>>>) -> Result<Socket> {
    match line {
        Some(l) => l.await?,
        None => pending().await,
    }
}

async fn at(when: Option<Instant>) {
    match when {
        Some(t) => tokio::time::sleep_until(t.into()).await,
        None => pending().await,
    }
}

/// Until the microphone is closed. If no line can be had at all, what is said is written down at the pauses instead. `respond`: so long after a
/// voice what was said counts as all of it.
pub(super) async fn listen(by: Arc<Transcriber>, writer: Writer, mut sound: mpsc::UnboundedReceiver<Vec<i16>>, respond: Duration, ledger: Ledger, log: Log, on: impl Fn(ListenEv)) {
    on(ListenEv::Up { ms: 0 });
    let left = Ear { by: &by, writer, respond, log: &log, on: &on, turns: VecDeque::new(), line: None, coming: None, works: false, warned: false, failed: 0, lost: None, spoke: None, told: (false, true) }.listen(&mut sound).await;
    let Some(left) = left else { return };
    log.ev("ears_by_pauses", json!({}));
    for t in left {
        if let Ok(text) = by.piece(&t.sound, &ledger).await && text.chars().any(char::is_alphanumeric) {
            on(ListenEv::Words { text, began: t.began, ended: t.ended, more: false });
        }
    }
    on(ListenEv::Letters(false));
    open_mic::listen(by, sound, Gate::open(respond), ledger, log, on).await;
}

struct Ear<'a, F> {
    by: &'a Transcriber,
    writer: Writer,
    respond: Duration,
    log: &'a Log,
    on: &'a F,
    turns: VecDeque<Turn>,
    line: Option<Socket>,
    /// The next one is being made.
    coming: Option<JoinHandle<Result<Socket>>>,
    /// A line has brought words before.
    works: bool,
    warned: bool,
    /// So many attempts in a row have failed, and when the last one was.
    failed: u32,
    lost: Option<Instant>,
    /// When somebody spoke last.
    spoke: Option<Instant>,
    /// What the others know: whether more is coming, and whether every sentence is closed.
    told: (bool, bool),
}

impl<F: Fn(ListenEv)> Ear<'_, F> {
    /// Gives back what is not written down yet if there is no way to have it done like this.
    async fn listen(mut self, sound: &mut mpsc::UnboundedReceiver<Vec<i16>>) -> Option<VecDeque<Turn>> {
        let (mut gate, mut open) = (Gate::along(), true);
        // what has come since the last cut, in case that it was none
        let mut since: VecDeque<Vec<i16>> = VecDeque::new();
        let (mut ping, mut alive) = (tokio::time::interval(PING_EVERY), Instant::now());
        loop {
            let wanted = self.line.is_none() && self.coming.is_none() && (self.turns.iter().any(|t| t.closed.is_none()) || self.failed == 0 && self.spoke.is_none_or(|t| t.elapsed() < RECENT));
            let try_at = wanted.then(|| self.lost.map_or_else(Instant::now, |t| t + if self.failed == 0 { Duration::ZERO } else { AGAIN * (1 << self.failed.min(AGAIN_MOST)) }));
            let due = self.due();
            tokio::select! {
                biased;
                c = sound.recv(), if open => {
                    let now = Instant::now();
                    open = c.is_some();
                    let cuts = match &c {
                        Some(c) => gate.hear(c),
                        None => gate.end(),
                    };
                    let speaking = self.turns.back().is_some_and(|t| t.cut.is_none());
                    if let Some(c) = c {
                        if speaking {
                            self.turns.back_mut().expect("just seen").sound.extend(&c);
                        }
                        since.push_back(c);
                        if since.len() > BEFORE {
                            since.pop_front();
                        }
                    }
                    for cut in cuts {
                        match cut {
                            Cut::Begun => self.turns.push_back(Turn::new(gate.sound().to_vec(), now - voice::LENGTH * voice::WORD as u32, now)),
                            Cut::On => self.turns.push_back(Turn::new(since.iter().flatten().copied().collect(), now - voice::LENGTH, now)),
                            Cut::Try(_, ago) => if let Some(t) = self.turns.back_mut().filter(|t| t.cut.is_none()) {
                                // after a hitch the sound of a while comes all at once
                                (t.ended, t.cut) = ((now - voice::LENGTH * ago as u32).max(t.began), Some(now));
                                // the silence before the next word belongs to it as well: it begins there more softly than anybody notices
                                since.drain(..since.len().saturating_sub(ago));
                            },
                            Cut::Stands => {}
                        }
                    }
                    if let Some(t) = self.turns.back_mut().filter(|t| t.cut.is_none()) {
                        t.ended = now - voice::LENGTH * gate.quiet() as u32;
                        self.spoke = Some(now);
                        // nobody speaks into a closed microphone
                        t.cut = (!open).then_some(now);
                    }
                }
                e = next(self.line.as_mut()) => {
                    alive = Instant::now();
                    match e {
                        Ok(Some(e)) => self.heard(&e),
                        Ok(None) => {}
                        Err(e) => self.gone(&format!("{e:#}")),
                    }
                }
                _ = ping.tick(), if self.line.is_some() => {
                    let ws = self.line.as_mut().expect("just looked");
                    if alive.elapsed() > PING_EVERY * 2 || ws.send(Message::Ping(Default::default())).await.is_err() {
                        self.gone("没有回应");
                    }
                }
                _ = at(try_at) => {
                    let writer = self.writer.clone();
                    (self.coming, self.lost) = (Some(tokio::spawn(async move { writer.connect().await })), Some(Instant::now()));
                }
                r = made(self.coming.as_mut()) => {
                    let ms = self.lost.map(|t| t.elapsed().as_millis() as u64);
                    (self.coming, self.lost, alive) = (None, Some(Instant::now()), Instant::now());
                    match r {
                        Ok(ws) => {
                            self.line = Some(ws);
                            self.turns.iter_mut().filter(|t| t.closed.is_none()).for_each(Turn::anew);
                            self.log.ev("ear_line", json!({"ms": ms}));
                        }
                        Err(e) => {
                            self.failed += 1;
                            self.trouble(&format!("{e:#}"));
                        }
                    }
                }
                _ = at(due) => {}
            }
            // whatever stands between us and the service does not let a line through
            if !self.works && self.by.word_by_word(&self.writer.ledger).is_none() {
                return Some(self.turns);
            }
            if let Err(e) = self.tell().await {
                self.gone(&format!("{e:#}"));
            }
            self.pass_on();
            if !open && self.turns.is_empty() {
                return None;
            }
        }
    }

    /// When something has to be looked at, although nothing comes from anywhere.
    fn due(&self) -> Option<Instant> {
        let now = Instant::now();
        let through = self.told.0 && self.turns.iter().all(|t| t.cut.is_some());
        let settles = self.turns.iter().filter_map(|t| t.settles(self.respond)).max().filter(|_| through).map(|t| t.max(now));
        let closed = self.turns.iter().filter(|t| self.line.is_some() && t.closed.is_none()).filter_map(|t| t.cut).map(|t| t + CLOSED).min();
        [settles, closed].into_iter().flatten().min()
    }

    /// What has been said since the last time goes over the line, each sentence with its end.
    async fn tell(&mut self) -> Result<()> {
        let Some(ws) = &mut self.line else { return Ok(()) };
        for t in &mut self.turns {
            if t.told < t.sound.len() {
                ws.send(Message::text(self.writer.line.sound(&t.sound[t.told..]).to_string())).await?;
                t.told = t.sound.len();
            }
            if t.cut.is_some() && !t.committed {
                ws.send(Message::text(json!({"type": "input_audio_buffer.commit"}).to_string())).await?;
                t.committed = true;
            }
        }
        Ok(())
    }

    /// Something was written down.
    fn heard(&mut self, e: &Value) {
        let now = Instant::now();
        let id = e["item_id"].as_str().filter(|i| !i.is_empty());
        // the first letters of a sentence may come before it is said which one it is
        let ends = e["type"] == "input_audio_buffer.committed";
        let known = self.turns.iter().position(|t| id.is_some() && t.item.as_deref() == id);
        let turn = known.or_else(|| self.turns.iter().position(|t| t.item.is_none() && t.told > 0 && (!ends || t.committed)));
        let mut nobody = String::new();
        match self.writer.line.told(e, turn.map_or(&mut nobody, |i| &mut self.turns[i].words)) {
            Told::SoFar(_) => {}
            Told::All(text) => {
                if let Some(t) = turn.map(|i| &mut self.turns[i]) {
                    t.closed = Some(now);
                    t.words = text;
                }
            }
            Told::Item(_) => {}
            Told::Failed(why) => return self.refused(&why),
            Told::Nothing => {
                // the session was taken as it was asked for
                if e["type"] == "session.updated" {
                    self.failed = 0;
                }
                return;
            }
        }
        self.failed = 0;
        if let (Some(i), Some(id)) = (turn, id) {
            self.turns[i].item = Some(id.into());
        }
        if !std::mem::replace(&mut self.works, true) {
            self.by.went_along(true);
        }
        let Some(t) = turn.map(|i| &mut self.turns[i]) else { return };
        // only ever is something added
        let new = push_to_talk::rest(&t.words, &t.given).unwrap_or_default().to_string();
        if t.closed.is_some() && push_to_talk::rest(&t.words, &t.given).is_none() {
            self.log.ev("written_otherwise", json!({"was": self.log.private(&t.given), "is": self.log.private(&t.words)}));
        }
        if !new.contains(char::is_alphanumeric) {
            return;
        }
        t.first.get_or_insert(now);
        t.last = Some(now);
        t.given = t.words.clone();
        let (began, ended) = (t.began, t.ended);
        self.warned = false;
        self.more(true);
        (self.on)(ListenEv::Words { text: new, began, ended, more: true });
    }

    /// The service has said no. Too many names may be a reason for that, and nobody needs them.
    fn refused(&mut self, why: &str) {
        let names = self.writer.more.as_object_mut().and_then(|m| m.remove("keywords")).filter(|_| !self.works);
        if let Some(n) = names {
            self.log.ev("names_refused", json!({"names": n.as_array().map(Vec::len), "why": self.writer.key.redact(why)}));
            (self.line, self.lost) = (None, None);
            return;
        }
        self.gone(why);
    }

    fn gone(&mut self, why: &str) {
        self.log.ev("ear_line", json!({"gone": self.writer.key.redact(why)}));
        let now = Instant::now();
        // what has been written down is not passed on a second time, but it still has to be closed
        let (over, turns): (VecDeque<Turn>, _) = std::mem::take(&mut self.turns).into_iter().partition(|t| t.closed.is_none() && t.lines >= LINES);
        self.turns = turns;
        for t in over {
            if t.given.is_empty() {
                (self.on)(ListenEv::Warn(ui::t("这句话没能转成文字", "Could not write that down").into()));
            }
            self.through(&t, now);
        }
        self.line = None;
        // one that has only been open for a moment was refused
        if self.lost.take().is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
            self.failed += 1;
            self.trouble(why);
        }
        self.lost = Some(now);
    }

    /// It has failed. Once is enough until it works again.
    fn trouble(&mut self, why: &str) {
        self.by.went_along(false);
        let why = self.writer.key.redact(why);
        self.log.ev("ear_line", json!({"error": why, "times": self.failed}));
        if self.failed > 1 && !std::mem::replace(&mut self.warned, true) {
            (self.on)(ListenEv::Warn(ui::t(format!("听写连接失败：{why}"), format!("No connection to the transcription service: {why}"))));
        }
    }

    /// This one is over and has to be paid.
    fn through(&self, t: &Turn, now: Instant) {
        let ms = |to: Option<Instant>, from: Instant| to.map(|t| t.saturating_duration_since(from).as_millis() as u64);
        let seconds = t.sound.len() as f64 / audio::RATE as f64;
        self.writer.charge(seconds);
        self.log.ev("written_along", json!({"seconds": seconds, "first_ms": ms(t.first, t.began), "after": ms(t.last, t.ended), "closed_ms": ms(t.closed.or(Some(now)), t.ended), "closed": t.closed.is_some(), "text": self.log.private(&t.words)}));
    }

    fn more(&mut self, more: bool) {
        if std::mem::replace(&mut self.told.0, more) == more {
            return;
        }
        self.told.1 &= !more;
        (self.on)(ListenEv::Coming(more));
        if let Some(t) = self.turns.iter().rfind(|t| !more && !t.given.is_empty()) {
            (self.on)(ListenEv::Pause(t.ended));
        }
    }

    /// Whether more is coming, and what is through.
    fn pass_on(&mut self) {
        let now = Instant::now();
        let more = self.turns.iter().any(|t| t.settles(self.respond).is_none_or(|s| s > now));
        self.more(more);
        if self.line.is_some() && self.turns.iter().any(|t| t.closed.is_none() && t.committed && t.cut.is_some_and(|c| now - c > CLOSED)) {
            self.gone("最后几个字没有等到");
        }
        // one that is written down stays until the user has been waited for, or nobody would be told of the pause
        while let Some(t) = self.turns.pop_front_if(|t| t.closed.is_some() && t.settles(self.respond).is_some_and(|s| s <= now)) {
            self.through(&t, now);
        }
        if self.turns.is_empty() && !self.told.0 && !std::mem::replace(&mut self.told.1, true) {
            (self.on)(ListenEv::Closed);
        }
    }
}

impl Agent {
    /// The microphone is open, no model listens, and the words come while they are being said.
    pub(super) fn word_by_word(&self) -> bool {
        self.letters && self.open_mic()
    }

    /// Something was written down, and more may follow. It counts as said to us until the model at work has seen it.
    pub(super) fn on_letters(&mut self) {
        self.written = false;
        self.task.open = true;
        if self.among_others() {
            self.task.for_us = true;
        } else {
            self.said_to_us(false);
        }
    }

    /// Nobody has spoken since `ended`, and these are most likely all the words.
    pub(super) fn on_pause(&mut self, ended: Instant) {
        self.task.last_heard = self.task.last_heard.max(ended);
        let t = &self.task;
        if t.heard.trim().is_empty() || t.unseen.is_none() {
            return;
        }
        let others = self.among_others();
        self.log.ev("pause", json!({"after_last_word": ended.elapsed().as_millis() as u64, "among_others": others}));
        // whoever is not talking to us says a lot. The look after a longer pause is enough for that
        if !others {
            self.said_to_us(true);
        }
    }
}
