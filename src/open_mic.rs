//! The microphone is always open, but no model listens to it: this computer notices when somebody speaks, and only then anything leaves it.
//! What was said is cut at the pauses and written down piece by piece. As long as no task is going on, somebody has to say whether it was
//! meant for us; the first step is thought about at the same time, and waits for that word. While a task is going on all of it goes to
//! whoever is at work, as it does with Live. Only DeepSeek is asked for that word. With any other model at work what was said counts as said
//! to us, and that model sees for itself whether there is anything to do.
use super::*;
use crate::transcriber::{self, Transcriber};
use crate::voice::{self, Cut, Gate};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

/// A line ends when nobody has spoken for this long.
pub(super) const LINE_GAP: Duration = Duration::from_millis(900);
/// The lines before the last one, and our own answers among them, tell what kind of talk it is; older ones say nothing about it any more.
const LINES: usize = 7;
const LINES_FOR: Duration = Duration::from_secs(300);
/// Of a long answer the beginning is enough to know what it was about.
const ANSWER: usize = 300;
/// Among people who talk to each other nothing is thought about ahead. That is over so long after the last line that clearly was not for us,
/// or when we have answered somebody.
const CHATTER: Duration = Duration::from_secs(60);
/// After such a pause the connections may be gone. They are made anew while the first words are still being spoken.
const COLD: Duration = Duration::from_secs(240);
/// Something that was said near the microphone, or what we have answered.
pub(super) struct Line {
    /// When it ended.
    pub(super) at: Instant,
    pub(super) ours: bool,
    pub(super) text: String,
}

/// What was said between two pauses, on its way to becoming words.
struct Piece {
    number: u64,
    began: Instant,
    ended: Instant,
    /// The pause after it was one.
    stands: bool,
    words: Option<Result<String, String>>,
}

/// Until the microphone is closed. Words are passed on in the order in which they were said. `gate`: with one for a held key all that was
/// said is written down to its end, otherwise nobody waits for the rest.
pub(super) async fn listen(by: Arc<Transcriber>, mut sound: mpsc::UnboundedReceiver<Vec<i16>>, mut gate: Gate, ledger: Ledger, log: Log, on: impl Fn(ListenEv)) {
    let (done, mut written) = mpsc::unbounded_channel();
    let (mut pieces, mut number, mut open) = (VecDeque::<Piece>::new(), 0, true);
    let (mut speaking, mut began) = (false, Instant::now());
    // what the others know about it
    let (mut told, mut failing) = (false, false);
    // sound that turned out to be no words is no reason to wait for any
    let mut trusted = true;
    on(ListenEv::Up { ms: 0, sees: false });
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
                                    Err(why) => e["error"] = json!(why),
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
                Some(Err(e)) => {
                    // once is enough until it works again
                    if !std::mem::replace(&mut failing, true) {
                        on(ListenEv::Warn(crate::ui::t(format!("这句话没能转成文字：{e}"), format!("Could not write that down: {e}"))));
                    }
                }
                _ => trusted = false,
            }
        }
        if !open && pieces.is_empty() {
            return;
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

/// What is said while a key is held, until it is let go. `so_far` gets all the words up to here after every pause, as long as more may come,
/// and `coming` whether somebody speaks. None: part of it could not be written down.
pub(super) async fn along(by: Arc<Transcriber>, sound: mpsc::UnboundedReceiver<Vec<i16>>, over: Arc<AtomicBool>, ledger: Ledger, log: Log, (so_far, coming): (impl Fn(SoFar) + Sync, impl Fn(bool) + Sync)) -> Option<String> {
    let all = Mutex::new((vec![], true));
    listen(by, sound, Gate::held(), ledger, log, |e| match e {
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
    went.then(|| transcriber::join(&all))
}

/// Everything else goes by what Live says and its `gate`. So what is at the line here is at that one there, and nothing and certainty stay what
/// they are.
fn as_live_says(p: f64, line: f64, gate: f64) -> f64 {
    match p >= line {
        true if line < 1.0 => gate + (p - line) / (1.0 - line) * (1.0 - gate),
        true => 1.0,
        false => p / line * gate,
    }
}

/// Whether what was said is meant for us, and whether it is enough to begin with.
pub struct Meant {
    pub(super) task: u64,
    /// So much had been heard by then.
    pub(super) heard: usize,
    pub(super) again: bool,
    /// The model at work has seen them already and found nothing to do, see `judge_afterwards`.
    pub(super) aside: bool,
    pub(super) ms: u64,
    pub(super) meant: Result<f64, String>,
    pub(super) clear: bool,
}

impl Agent {
    /// The microphone is open, and no model listens to it.
    pub(super) fn open_mic(&self) -> bool {
        !self.quiet && matches!(self.hearing, Hearing::Open(_))
    }

    /// There is nobody to connect to, only something to get ready.
    pub(super) fn open_ears(&mut self, id: u64, sound: mpsc::UnboundedReceiver<Vec<i16>>) {
        let Hearing::Open(by) = &self.hearing else { return };
        self.fresh = self.opts.sim.is_none().then(Instant::now);
        (self.coming, self.chatter, self.warmed) = (false, None, Instant::now());
        self.lines.clear();
        let (by, ledger, log, tx) = (by.clone(), self.ledger.clone(), self.log.clone(), self.tx.clone());
        tokio::spawn({
            let by = by.clone();
            async move { by.warm().await }
        });
        tokio::spawn(listen(by, sound, Gate::default(), ledger, log, move |e| drop(tx.send(Ev::Listen(id, e)))));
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
        if let Hearing::Open(by) = &self.hearing
            && now - self.warmed > COLD
        {
            let (by, vision) = (by.clone(), self.vision.clone());
            tokio::spawn(async move { tokio::join!(by.warm(), vision.warm()) });
        }
        self.warmed = now;
    }

    /// This was said a moment ago: writing it down takes longer than saying it. `more`: more is on its way.
    pub(super) fn on_words(&mut self, text: &str, began: Instant, ended: Instant, more: bool) {
        self.coming = more;
        // whoever has stopped everything did not mean what they had said before that; what they say from then on counts
        if began + DEAF < self.deaf_until {
            return;
        }
        let gap = began.saturating_duration_since(self.task.last_heard) > LINE_GAP;
        let letters = |c: Option<char>| c.is_some_and(|c| c.is_ascii() && !c.is_whitespace());
        let between = match self.task.heard.chars().last() {
            None => "",
            Some(_) if gap => "\n",
            last => if letters(last) && letters(text.chars().next()) { " " } else { "" },
        };
        self.log_line(text, began, ended);
        let since_audio = self.log.since_audio().unwrap_or_default().saturating_sub(ended.elapsed());
        self.monitor.heard(&format!("{}{text}", between.trim_matches('\n')), Instant::now());
        self.take_down(&format!("{between}{text}"), began, ended, since_audio.as_millis() as u64);
        self.task.open = more;
        // it is in the hands of whoever is at work, who sees it at the next look: the pause is long enough by the time the words are here
        if self.open() && self.confirm.is_none() && self.paused.is_none() {
            self.monitor.for_us = Some(true);
            self.announce();
            return;
        }
        self.judge(false);
    }

    fn log_line(&mut self, text: &str, began: Instant, ended: Instant) {
        match self.lines.back_mut().filter(|l| !l.ours && began.saturating_duration_since(l.at) <= LINE_GAP) {
            Some(l) => {
                l.at = ended;
                l.text += text;
            }
            None => self.add_line(Line { at: ended, ours: false, text: text.into() }),
        }
    }

    /// What is said right after an answer is mostly about it, and does not make sense to anybody who does not know it.
    pub(super) fn we_said(&mut self, text: &str) {
        if self.open_mic() {
            let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(ANSWER).collect();
            self.add_line(Line { at: Instant::now(), ours: true, text });
            self.chatter = None;
        }
    }

    fn add_line(&mut self, line: Line) {
        self.lines.retain(|l| l.at.elapsed() < LINES_FOR);
        self.lines.push_back(line);
        while self.lines.len() > LINES {
            self.lines.pop_front();
        }
    }

    /// The last line that was said to us or to others, and what came before it.
    pub(super) fn last_line(&self) -> Option<(String, String)> {
        let last = self.lines.iter().rposition(|l| !l.ours)?;
        let before = self.lines.iter().take(last).map(|l| format!("{}：{}\n", if l.ours { "助手" } else { "听到" }, l.text)).collect();
        Some((before, self.lines[last].text.clone()))
    }

    /// Only DeepSeek is asked that on the side: it costs next to nothing there and is known within half a second.
    pub(super) fn asks_who_is_meant(&self) -> bool {
        self.cfg.provider.api == crate::config::Api::DeepSeek
    }

    /// Ask whether the last line is meant for us. `again`: the first answer did not come.
    fn judge(&mut self, again: bool) {
        if !self.asks_who_is_meant() {
            // Of who has spoken nothing is known but the words, so they count as the user's. Whether there is anything to do is for the
            // model at work to say, which may as well wait for the rest.
            return self.on_decision(1.0, 1.0);
        }
        let Some((before, last)) = self.last_line() else { return };
        let hold = || self.ledger.hold(&self.cfg.provider.model, &self.cfg.provider.tier, 0);
        let Some(meant) = hold() else { return };
        // whoever has stopped speaking has said all of it
        let still = if self.coming { hold() } else { None };
        let (vision, tx, task, heard) = (self.vision.clone(), self.tx.clone(), self.task.id, self.task.heard.len());
        tokio::spawn(async move {
            let t0 = Instant::now();
            let clear = async {
                match still {
                    Some(h) => vision.clear(&last, h).await.unwrap_or(false),
                    None => true,
                }
            };
            let (meant, clear) = tokio::join!(vision.meant(&before, &last, meant), clear);
            let _ = tx.send(Ev::Meant(Meant { task, heard, again, aside: false, ms: t0.elapsed().as_millis() as u64, meant, clear }));
        });
        if !again {
            self.ask_ahead();
        }
    }

    /// While a task stands by, what is said goes to whoever is at work without such a question. If there was nothing to do, it is asked after all:
    /// only this tells half a sentence from talk with somebody else. Nobody waits for it.
    pub(super) fn judge_afterwards(&mut self) {
        // whoever is still speaking has the next question to come
        if !self.open_mic() || !self.asks_who_is_meant() || self.coming || !self.stands_by() {
            return;
        }
        let Some((before, last)) = self.last_line() else { return };
        let Some(hold) = self.ledger.hold(&self.cfg.provider.model, &self.cfg.provider.tier, 0) else { return };
        let (vision, tx, task, heard) = (self.vision.clone(), self.tx.clone(), self.task.id, self.task.heard.len());
        tokio::spawn(async move {
            let t0 = Instant::now();
            let meant = vision.meant(&before, &last, hold).await;
            let _ = tx.send(Ev::Meant(Meant { task, heard, again: true, aside: true, ms: t0.elapsed().as_millis() as u64, meant, clear: true }));
        });
    }

    /// What to do takes longer to find out than whether it is wanted at all, so both are asked at once. Nothing comes of it before that is
    /// known.
    fn ask_ahead(&mut self) {
        // those do not know all of the words
        self.drop_flights(|f| f.ahead.is_some());
        let busy = self.acting.is_some() || self.marking.is_some() || self.paused.is_some() || self.confirm.is_some() || self.flights.values().any(|f| !f.quick);
        if !self.cfg.provider.ahead || busy || self.chatter.is_some_and(|t| t.elapsed() < CHATTER) || self.picture().is_none() {
            return;
        }
        let before = self.counter;
        self.ask_quick(false);
        self.ask(AHEAD);
        self.flights.iter_mut().filter(|(id, _)| **id > before).for_each(|(_, f)| f.ahead = Some(vec![]));
    }

    pub(super) fn on_meant(&mut self, m: Meant) {
        let current = m.task == self.task.id && m.heard == self.task.heard.len();
        self.log.ev("meant", json!({"ms": m.ms, "meant": m.meant.as_ref().ok(), "error": m.meant.as_ref().err(), "clear": m.clear, "aside": m.aside, "current": current, "after": self.task.last_heard.elapsed().as_millis() as u64}));
        if !current {
            return; // about these words and those that have come since, somebody else has been asked
        }
        if m.aside {
            let no = m.meant.is_ok_and(|p| p < self.cfg.live.deepseek_gate);
            if let Some((_, read)) = self.task.idle.filter(|i| no && self.stands_by() && i.1 > self.task.vain.1) {
                self.in_vain(read);
            }
            return;
        }
        let p = match m.meant {
            Ok(p) => p,
            Err(_) if !m.again => return self.judge(true),
            Err(e) => {
                say!("！无法判断这句话是不是对助手说的：{e}");
                0.0
            }
        };
        let line = self.cfg.live.deepseek_gate;
        let ours = p >= line;
        // whoever was nearly understood says it again, and that should not take longer
        self.chatter = (p < line / 2.0).then(Instant::now);
        if !ours {
            self.drop_flights(|f| f.ahead.is_some());
        }
        self.on_decision(as_live_says(p, line, self.cfg.live.gate), if m.clear || !self.coming { 1.0 } else { 0.0 });
    }

    /// The words were for us, so the program they name can be opened.
    pub(super) fn let_quick_ones_go(&mut self) {
        let ids: Vec<u64> = self.flights.iter().filter(|(_, f)| f.quick && f.ahead.is_some()).map(|(id, _)| *id).collect();
        for id in ids {
            let kept = self.flights.get_mut(&id).and_then(|f| f.ahead.take());
            for (size, e) in kept.into_iter().flatten() {
                self.on_model(id, size, e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_line_is_lives_gate() {
        for (line, gate) in [(0.5, 0.6), (0.9, 0.6), (0.2, 0.8), (0.0, 0.6), (1.0, 0.6)] {
            let says = |p| as_live_says(p, line, gate);
            assert!(says(line) >= gate && says(1.0) == 1.0, "{line} {gate}");
            for n in 0..=100 {
                let p = n as f64 / 100.0;
                assert_eq!(says(p) >= gate, p >= line, "{p} {line} {gate}: {}", says(p));
                assert!((0.0..=1.0).contains(&says(p)) && (n == 0 || says(p) >= says(p - 0.01)), "{p}");
            }
        }
    }
}
