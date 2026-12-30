//! Answers that nobody waits for any more. One that comes over the open connection cannot be called off: it is given to its end, and the
//! conversation may go on from it.
use super::*;

/// Why an answer is given up: it was only a look at our own marks.
const CHECK: &str = "check";
/// Another window has come to the front since.
pub(super) const WINDOW: &str = "window";
/// The user has said something else.
pub(super) const WORDS: &str = "words";

/// An answer nobody waits for any more, and that is still being given.
pub(super) struct Tail {
    pub(super) known: Known,
    /// Something had come of it by then.
    won: bool,
}

impl Agent {
    /// Every answer takes the place of the one before, so the conversation can only go on from the last one, whatever came of it.
    pub(super) fn one_lane(&self) -> bool {
        self.vision.line.as_ref().is_some_and(|l| l.one_lane())
    }

    /// There is only one lane, and somebody is still being answered on it.
    pub(super) fn lane_taken(&self) -> bool {
        self.one_lane() && (!self.tails.is_empty() || self.flights.values().any(|f| !f.quick && f.abort.is_none()))
    }

    /// Nobody waits for this answer any more, but the conversation may go on from it. `why`: for the log.
    pub(super) fn see_out(&mut self, id: u64, f: &Flight, why: &'static str) {
        // nothing has come of it, and the next one is to be the only one that is paid for
        if let Some(c) = f.cancel.as_ref().filter(|_| !f.won) {
            c.abort();
            self.log.ev("called_off", json!({"id": id, "for": why, "ms": f.t0.elapsed().as_millis() as u64}));
            return;
        }
        if f.abort.is_some() || f.quick {
            return;
        }
        self.gone.insert(id, why);
        if f.won || self.one_lane() {
            self.tails.insert(id, Tail { known: f.known.clone(), won: f.won });
        }
    }

    /// The answers that are waited for can still be given up: nothing has come of any of them yet.
    fn nothing_yet(&self) -> bool {
        let mut open = self.flights.values().filter(|f| !f.quick).peekable();
        open.peek().is_some() && open.all(|f| !(f.got || f.used || f.won || f.ahead.is_some() || f.unsure.is_some()))
    }

    /// A look at our own marks is nothing the user is waiting for. The next question brings the marks along, so it takes the place of the look.
    /// Where several questions are asked at a time nobody has to wait for it.
    pub(super) fn can_wait(&self, why: &str) -> bool {
        self.cfg.model.max_parallel == 1 && matches!(why, REVIEW | TIDY)
    }

    /// Something is to be asked while the answer to another question is still on its way. True: that one was only about our marks, and it was
    /// given up.
    pub(super) fn give_way(&mut self, why: &'static str) -> bool {
        let only_looks = self.nothing_yet() && self.flights.values().all(|f| f.quick || self.can_wait(f.why));
        if !only_looks || self.acting.is_some() || after_marks(why) || self.picture().is_none() {
            return false;
        }
        if self.flights.values().any(|f| f.why == TIDY) {
            // nobody has looked, so there is one look more left
            self.tidy.0 = (self.tidy.0 + 1).min(TIDY_AFTER.len());
        }
        self.drop_for(CHECK, |f| !f.quick);
        true
    }

    /// Something of such an answer.
    pub(super) fn too_late(&mut self, id: u64, e: ModelEv) {
        match e {
            ModelEv::End { ms, usage, usd, tier, calls, tokens, place } => {
                if let Some(why) = self.gone.remove(&id) {
                    let names: Vec<_> = calls.iter().map(|c| c.1.as_str()).collect();
                    self.log.ev("given_up_over", json!({"id": id, "for": why, "ms": ms, "usage": usage, "usd": usd, "tier": tier, "calls": names}));
                }
                // the conversation can go on from it
                if let Some(t) = self.tails.remove(&id) {
                    self.adopt(id, t.known, place, calls, tokens);
                    if let Some(h) = self.head.as_mut().filter(|h| h.flight == id) {
                        h.void = !t.won;
                    }
                }
            }
            ModelEv::Failed(error) => {
                if let Some(why) = self.gone.remove(&id) {
                    self.log.ev("given_up_over", json!({"id": id, "for": why, "error": error}));
                }
                // with it goes the picture it was about, which is large
                if self.tails.remove(&id).is_some() && self.one_lane() {
                    // the answer before it is gone as well
                    self.line_failed();
                }
            }
            _ => {}
        }
    }
}
