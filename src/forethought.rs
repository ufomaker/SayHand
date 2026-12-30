//! Some of what the user wants is better thought through before the first step. With Live at the door that is for Live to say. In every other
//! case a small question of its own is asked about it, without a picture and at the same time as the one about the first step: where there is
//! nothing to think about, nobody has waited for it.
use super::*;
use crate::vision::Before;

/// What is shorter needs no plan: so many Chinese characters, or half as many words.
const LONG: usize = 12;
/// After so many steps it is too late for one.
const UNDER_WAY: usize = 3;
/// So much of what was said earlier goes along when more is said about the same thing.
const EARLIER: usize = 400;

pub struct Weighed {
    pub(super) task: u64,
    /// So many steps had been taken by then.
    pub(super) steps: usize,
    pub(super) ms: u64,
    pub(super) hard: Result<bool, String>,
}

fn length(words: &str) -> usize {
    let others = words.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).count();
    words.chars().filter(|c| !c.is_ascii() && c.is_alphanumeric()).count() + 2 * others
}

impl Task {
    /// The request turns around: a plan that has not been made yet may no longer be wanted, so that is asked anew, about all of it.
    pub(super) fn thinks_anew(&mut self) {
        if std::mem::take(&mut self.think) {
            self.weighed = 0;
        }
    }

    /// What was said since the last time it was asked, and what was said about the same thing before.
    fn to_weigh(&self) -> (&str, &str) {
        let (from, at) = (self.over.0.min(self.heard.len()), self.weighed.min(self.heard.len()));
        (self.heard[from..].get(..at.saturating_sub(from)).unwrap_or("").trim(), self.since(at.max(from)).trim())
    }
}

impl Agent {
    /// Ask whether what was said since the last time needs a plan, once all of it is there. A few words more can make a plan necessary for
    /// what was simple before, so they are asked about even if they are short.
    pub(super) fn weigh(&mut self) {
        // what is typed does not come to Live
        let by_live = matches!(self.hearing, Hearing::Always { .. }) && !self.quiet && !self.task.whole;
        let (before, words) = self.task.to_weigh();
        let says_little = if before.is_empty() { length(words) < LONG } else { length(words) == 0 || phrases::is_confirm(words) || phrases::is_tail(words) || phrases::calls_off(words) };
        if by_live || self.task.open || self.task.think || self.cfg.provider.think == "none" || self.vision.ponders() || says_little {
            return;
        }
        let words = words.to_string();
        let skip = before.chars().count().saturating_sub(EARLIER);
        let before = (!before.is_empty()).then(|| Before { name: self.name.clone(), words: before.chars().skip(skip).collect() });
        let Some(hold) = self.ledger.hold(crate::afterwards::writer(&self.vision.provider, &self.vision.auth), "", 0) else { return };
        self.task.weighed = self.task.heard.len();
        let (vision, tx, task, steps) = (self.vision.clone(), self.tx.clone(), self.task.id, self.task.steps.len());
        tokio::spawn(async move {
            let t0 = Instant::now();
            let hard = vision.hard(before, &words, hold).await;
            let _ = tx.send(Ev::Weighed(Weighed { task, steps, ms: t0.elapsed().as_millis() as u64, hard }));
        });
    }

    /// It needs one: whoever has not begun yet begins by thinking, and otherwise the next step is thought about.
    pub(super) fn on_weighed(&mut self, w: Weighed) {
        self.log.ev("weighed", json!({"ms": w.ms, "hard": w.hard.as_ref().ok(), "error": w.hard.as_ref().err()}));
        let t = &mut self.task;
        if w.hard != Ok(true) || w.task != t.id || t.finished.is_some() || t.steps.len().saturating_sub(w.steps) > UNDER_WAY {
            return;
        }
        t.think = true;
        if self.acting.is_some() || self.marking.is_some() || self.flights.values().any(|f| !f.quick && (f.got || f.used)) {
            return;
        }
        // whether it is wanted at all may still be open: see `open_mic`
        let Some(waits) = self.flights.values().find(|f| !f.quick && !f.looks()).map(|f| f.ahead.is_some()) else { return };
        self.drop_flights(|f| !f.quick && !f.looks());
        let before = self.counter;
        self.ask(if waits { AHEAD } else { "speech" });
        if waits {
            self.flights.iter_mut().filter(|(id, f)| **id > before && !f.quick).for_each(|(_, f)| f.ahead = Some(vec![]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_asked_about() {
        let mut t = Task::new(1, true);
        t.heard = "打开记事本。\n查一下高铁。".into();
        assert_eq!(t.to_weigh(), ("", "打开记事本。\n查一下高铁。"), "short ones add up");
        t.weighed = t.heard.len();
        t.heard += "\n要便宜的。";
        assert_eq!(t.to_weigh(), ("打开记事本。\n查一下高铁。", "要便宜的。"));
        // the first is over, and has nothing to do with what comes after it
        t.over = ("打开记事本。".len(), 1);
        assert_eq!(t.to_weigh(), ("查一下高铁。", "要便宜的。"));
        t.over = (t.heard.len(), 1);
        t.heard += "\n打开画图。";
        assert_eq!(t.to_weigh(), ("", "打开画图。"));
        // only a plan that is still to be made is asked about once more
        let at = t.heard.len();
        t.weighed = at;
        t.thinks_anew();
        assert_eq!((t.think, t.weighed), (false, at));
        t.think = true;
        t.thinks_anew();
        assert_eq!((t.think, t.weighed), (false, 0));
    }

    #[test]
    fn how_long_a_request_is() {
        assert_eq!((length("打开记事本。"), length("open the notepad"), length("用 Excel 做一张表")), (5, 6, 7));
        assert!(length("查一下明天去上海的高铁，挑最便宜的那班") >= LONG && length("compare these two laptops and write it down") >= LONG);
    }
}
