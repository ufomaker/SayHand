//! Answers that nobody waits for any more. One that comes over the open connection cannot be called off: it is given to its end, and the
//! conversation may go on from it.
use super::*;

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

    /// Nobody waits for this answer any more, but the conversation may go on from it.
    pub(super) fn see_out(&mut self, id: u64, f: &Flight) {
        if f.abort.is_none() && !f.quick && (f.won || self.one_lane()) {
            self.tails.insert(id, Tail { known: f.known.clone(), won: f.won });
        }
    }

    /// Something of such an answer.
    pub(super) fn too_late(&mut self, id: u64, e: ModelEv) {
        match e {
            // the conversation can go on from it
            ModelEv::End { calls, tokens, place, .. } => {
                if let Some(t) = self.tails.remove(&id) {
                    self.adopt(id, t.known, place, calls, tokens);
                    if let Some(h) = self.head.as_mut().filter(|h| h.flight == id) {
                        h.void = !t.won;
                    }
                }
            }
            ModelEv::Failed(_) => {
                if self.one_lane() && self.tails.remove(&id).is_some() {
                    // the answer before it is gone as well
                    self.line_failed();
                }
            }
            _ => {}
        }
    }
}
