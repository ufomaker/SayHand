//! The microphone is always open: this computer notices when somebody speaks, and only then anything leaves it. (Only GPT Live gets every sound,
//! see `listener`.) What was said is cut at the pauses and written down piece by piece, or while it is being said, see `word_by_word`. All of it counts
//! as said to us: of who has spoken nothing is known but the words, and the model at work sees for itself whether there is anything to do. If
//! there was nothing several times in a row, people are talking to each other, and it is asked less often.
use super::*;
use crate::latency;
use crate::transcriber::{self, Transcriber};
use crate::voice::{self, Cut, Gate};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

/// What comes from whoever hears the user.
pub enum ListenEv {
    /// They are ready; it took so long.
    Up { ms: u64 },
    /// Something that was said: some letters of a sentence, or all that was said between two pauses. `more`: somebody is speaking already, or
    /// more is on its way.
    Words { text: String, began: Instant, ended: Instant, more: bool },
    /// Somebody speaks, or what they said is not written down yet.
    Coming(bool),
    /// Whether words come while they are being said, and not only at the pauses.
    Letters(bool),
    /// Nobody has spoken since then, and these are most likely all the words.
    Pause(Instant),
    /// It is certain that they are.
    Closed,
    /// Something went wrong, but they go on listening.
    Warn(String),
    Down { error: Option<String> },
}

/// A line ends when nobody has spoken for this long.
pub(super) const LINE_GAP: Duration = Duration::from_millis(900);
/// So many answers in a row had nothing to do with what was said. One alone is also the answer to half a sentence.
const TALK: u32 = 3;
/// After that it is over, whatever was said last.
const TALK_FOR: Duration = Duration::from_secs(60);
/// After such a pause the connections may be gone. They are made anew while the first words are still being spoken.
const COLD: Duration = Duration::from_secs(240);

/// What was said between two pauses, on its way to becoming words.
struct Piece {
    number: u64,
    began: Instant,
    ended: Instant,
    /// The pause after it was one.
    stands: bool,
    words: Option<Result<String, (String, bool)>>,
}

/// Until the microphone is closed. Words are passed on in the order in which they were said. `gate`: with one for a held key all that was
/// said is written down to its end, otherwise nobody waits for the rest. Returns what is left to do if some of it could not be written down.
pub(super) async fn listen(by: Arc<Transcriber>, mut sound: mpsc::UnboundedReceiver<Vec<i16>>, mut gate: Gate, ledger: Ledger, log: Log, on: impl Fn(ListenEv)) -> Option<Transcript> {
    let mut fallback = None;
    let (done, mut written) = mpsc::unbounded_channel();
    let (mut pieces, mut number, mut open) = (VecDeque::<Piece>::new(), 0, true);
    let (mut speaking, mut began) = (false, Instant::now());
    // what the others know about it
    let (mut told, mut failing) = (false, false);
    // sound that turned out to be no words is no reason to wait for any
    let mut trusted = true;
    on(ListenEv::Up { ms: 0 });
    loop {
        tokio::select! {
            c = sound.recv(), if open => {
                let now = Instant::now();
                open = c.is_some();
                let cuts = match c {
                    Some(c) => gate.hear(&c),
                    None => gate.end(),
                };
                for cut in cuts {
                    match cut {
                        Cut::Begun => (speaking, began) = (true, now - voice::LENGTH * voice::WORD as u32),
                        Cut::Try(sound, ago) => {
                            number += 1;
                            // after a hitch the sound of a while comes all at once
                            let ended = (now - voice::LENGTH * ago as u32).max(began);
                            pieces.push_back(Piece { number, began, ended, stands: false, words: None });
                            let (by, ledger, log, done) = (by.clone(), ledger.clone(), log.clone(), done.clone());
                            // one that is taken back is read to its end too, for it has to be paid
                            tokio::spawn(async move {
                                let words = by.piece(&sound, &ledger).await;
                                let mut e = json!({"piece": number, "ms": now.elapsed().as_millis() as u64, "after": ended.elapsed().as_millis() as u64, "seconds": sound.len() as f64 / audio::RATE as f64, "by": by.name()});
                                match &words {
                                    Ok(t) => e["text"] = log.private(t),
                                    Err((why, _)) => e["error"] = json!(why),
                                }
                                log.ev("written_down", e);
                                let _ = done.send((number, words));
                            });
                        }
                        Cut::On => drop(pieces.pop_back()),
                        Cut::Stands => {
                            speaking = false;
                            pieces.back_mut().expect("it was tried before").stands = true;
                        }
                    }
                }
            }
            Some((n, words)) = written.recv() => {
                if let Some(p) = pieces.iter_mut().find(|p| p.number == n) {
                    p.words = Some(words);
                }
            }
        }
        while let Some(p) = pieces.pop_front_if(|p| p.stands && p.words.is_some()) {
            match p.words {
                Some(Ok(text)) if text.chars().any(char::is_alphanumeric) => {
                    (trusted, failing) = (true, false);
                    told = speaking || !pieces.is_empty();
                    on(ListenEv::Words { text, began: p.began, ended: p.ended, more: told });
                }
                Some(Err((e, timed_out))) => {
                    // Only the HTTP status from the transcriber counts, not numbers in the reply.
                    if e.starts_with("HTTP 401 ") || e.starts_with("HTTP 402 ") {
                        fallback = Some(Transcript::Refused(e.clone()));
                    } else if timed_out && fallback.is_none() {
                        fallback = Some(Transcript::TryWhole { retry: false });
                    }
                    // once is enough until it works again
                    if !std::mem::replace(&mut failing, true) {
                        on(ListenEv::Warn(crate::ui::t(format!("这句话没能转成文字：{e}"), format!("Could not write that down: {e}"))));
                    }
                }
                _ => trusted = false,
            }
        }
        if !open && pieces.is_empty() {
            return fallback;
        }
        let more = trusted && (speaking || !pieces.is_empty());
        if more != std::mem::replace(&mut told, more) {
            on(ListenEv::Coming(more));
        }
    }
}

/// What is written down of a sentence while the key is held.
pub struct SoFar {
    /// All of it up to here.
    pub(super) words: String,
    /// When the last of them was spoken.
    pub(super) ended: Instant,
    /// Somebody goes on speaking, or more is on its way.
    pub(super) more: bool,
}

/// What has become of what was said while the key was held.
pub(super) enum Transcript {
    Words(String),
    /// Not all of it is known, so the whole recording is to be written down. `retry`: more than once if need be.
    TryWhole { retry: bool },
    /// The key or the money is not accepted, and would not be for the whole recording either.
    Refused(String),
}

/// What is said while a key is held, until it is let go. `so_far` gets all the words up to here after every pause, as long as more may come,
/// and `coming` whether somebody speaks.
pub(super) async fn along(by: Arc<Transcriber>, sound: mpsc::UnboundedReceiver<Vec<i16>>, gate: Gate, over: Arc<AtomicBool>, ledger: Ledger, log: Log, (so_far, coming): (impl Fn(SoFar) + Sync, impl Fn(bool) + Sync)) -> Transcript {
    let all = Mutex::new((vec![], true));
    let fallback = listen(by, sound, gate, ledger, log, |e| match e {
        ListenEv::Words { text, ended, more, .. } => {
            let words = {
                let mut all = all.lock().unwrap();
                all.0.push(text);
                transcriber::join(&all.0)
            };
            if more || !over.load(Ordering::Relaxed) {
                so_far(SoFar { words, ended, more });
            }
        }
        ListenEv::Coming(more) => coming(more),
        ListenEv::Warn(_) => all.lock().unwrap().1 = false,
        _ => {}
    })
    .await;
    let (all, went) = all.into_inner().unwrap();
    match fallback {
        Some(action) => action,
        None if went && !all.is_empty() => Transcript::Words(transcriber::join(&all)),
        None => Transcript::TryWhole { retry: true },
    }
}

impl Ears {
    /// Write down everything that is said, until the microphone is closed. True: the words come while they are being said, and not only at the
    /// pauses. `respond`: so long after a voice what was said counts as all of it.
    pub fn listen(self, sound: mpsc::UnboundedReceiver<Vec<i16>>, respond: Duration, ledger: Ledger, log: Log, on: impl Fn(ListenEv) + Send + Sync + 'static) -> bool {
        let by = match self {
            Self::Live(l) => {
                tokio::spawn(l.listen(sound, respond, ledger, log, on));
                return true;
            }
            Self::Writer(by) => by,
        };
        if let Some(w) = by.word_by_word(&ledger) {
            tokio::spawn(word_by_word::listen(by, w, sound, respond, ledger, log, on));
            return true;
        }
        tokio::spawn({
            let by = by.clone();
            async move { by.warm().await }
        });
        tokio::spawn(listen(by, sound, Gate::open(respond), ledger, log, on));
        false
    }
}

impl Agent {
    /// The microphone is open all the time.
    pub(super) fn open_mic(&self) -> bool {
        !self.quiet && matches!(self.hearing, Hearing::Open(_))
    }

    pub(super) fn open_ears(&mut self, id: u64, sound: mpsc::UnboundedReceiver<Vec<i16>>) {
        let Hearing::Open(ears) = &self.hearing else { return };
        let ears = ears.clone();
        self.fresh = self.opts.sim.is_none().then(Instant::now);
        (self.coming, self.warmed) = (false, Instant::now());
        let tx = self.tx.clone();
        (self.written, self.talk) = (true, Talked::new());
        self.letters = ears.listen(sound, self.cfg.live.respond(), self.ledger.clone(), self.log.clone(), move |e| drop(tx.send(Ev::Listen(id, e))));
    }

    /// Somebody speaks, or what they said is on its way; or that is over.
    pub(super) fn on_coming(&mut self, more: bool) {
        self.coming = more;
        self.task.open = more && !self.task.heard.is_empty();
        if !more {
            return;
        }
        let now = Instant::now();
        self.last_voice = now;
        if let Hearing::Open(ears) = &self.hearing
            && now - self.warmed > COLD
        {
            let (ears, vision) = (ears.clone(), self.vision.clone());
            tokio::spawn(async move {
                let writer = async {
                    if let Ears::Writer(by) = &ears {
                        by.warm().await
                    }
                };
                tokio::join!(writer, vision.warm())
            });
        }
        self.warmed = now;
    }

    /// This was said a moment ago: writing it down takes longer than saying it. `more`: more is on its way.
    pub(super) fn on_words(&mut self, text: &str, began: Instant, ended: Instant, more: bool) {
        self.coming = more;
        if latency::was_aside(began) {
            return;
        }
        // whoever has stopped everything did not mean what they had said before that; what they say from then on counts
        if began + DEAF < self.deaf_until {
            return;
        }
        let gap = began.saturating_duration_since(self.task.last_heard) > LINE_GAP;
        let goes_on = self.word_by_word() && self.sentence.replace(began) == Some(began);
        let letters = |c: Option<char>| c.is_some_and(|c| c.is_ascii() && !c.is_whitespace());
        let between = match self.task.heard.chars().last() {
            None => "",
            Some(_) if gap => "\n",
            _ if goes_on => "",
            // GPT Live writes one text all the time, with everything that belongs between the sentences
            _ if matches!(self.hearing, Hearing::Open(Ears::Live(_))) => "",
            // whoever else writes along has not said yet how the one before ends
            Some(c) if self.word_by_word() && c.is_alphanumeric() && !c.is_ascii() => "，",
            last => if letters(last) && letters(text.chars().next()) { " " } else { "" },
        };
        // a sentence that begins on a line of its own needs no gap before it
        let text = if between == "\n" || self.task.heard.is_empty() { text.trim_start() } else { text };
        let since_audio = self.log.since_audio().unwrap_or_default().saturating_sub(ended.elapsed());
        self.monitor.heard(&format!("{}{text}", between.trim_matches('\n')), Instant::now());
        // what was said earlier in the same sentence is not counted once more
        let began = if goes_on { began.max(self.task.last_heard).min(ended) } else { began };
        self.take_down(&format!("{between}{text}"), began, ended, since_audio.as_millis() as u64);
        if self.word_by_word() {
            return self.on_letters();
        }
        self.task.open = more;
        // it is in the hands of whoever is at work, who sees it at the next look: the pause is long enough by the time the words are here
        if self.open() && self.confirm.is_none() && self.paused.is_none() {
            return self.announce();
        }
        // whoever is not talking to us says a lot. The look after a longer pause is enough for that
        if self.among_others() {
            self.task.for_us = true;
        } else {
            self.said_to_us(true);
        }
    }

    /// The model at work had nothing to do with what was said lately, and that several times.
    pub(super) fn among_others(&self) -> bool {
        self.open_mic() && self.talk.times >= TALK && self.talk.at.elapsed() < TALK_FOR
    }

    /// The model has answered to all the words up to `heard`. `vain`: there was nothing to do for us.
    pub(super) fn was_for_us(&mut self, id: u64, heard: (u64, usize), vain: bool, usd: f64) {
        self.keeps_still = vain && self.task.lasting;
        let new = heard.0 != self.talk.heard.0 || heard.1 > self.talk.heard.1;
        // there may well be something to do with the whole sentence, if not with its beginning
        let half = heard.0 == self.task.id && heard.1 < self.task.heard.len();
        if !self.open_mic() || vain && (!new || half) {
            return;
        }
        // while somebody tells what is to be drawn or written, there is nothing to do with many a sentence
        let agreed = self.name.is_some() || self.task.lasting;
        self.talk = Talked { times: if vain && !agreed { self.talk.times + 1 } else { 0 }, at: Instant::now(), heard };
        if !vain {
            return;
        }
        self.log.ev("nothing_to_do", json!({"id": id, "usd": usd, "times": self.talk.times}));
        if self.task.finished.is_some() {
            self.in_vain(heard.1);
        }
        // nothing has come of it, so it is no task, and is forgotten after a while
        if self.among_others() && self.task.steps.is_empty() {
            self.task.engaged = false;
        }
    }
}

/// How often in a row there was nothing to do with what was said.
pub(super) struct Talked {
    times: u32,
    at: Instant,
    /// The task then, and how much of it had been heard.
    heard: (u64, usize),
}

impl Talked {
    pub(super) fn new() -> Self {
        Self { times: 0, at: Instant::now(), heard: (0, 0) }
    }
}
