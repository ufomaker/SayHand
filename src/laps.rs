//! How long the user waits from their words until something happens, and what that time is made of. Only for the log.
use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// Words that come so long after the last ones are the beginning of something else.
const APART: Duration = Duration::from_secs(10);
/// So long after a step the screen may still be changing because of it.
const EFFECT: Duration = Duration::from_secs(5);

#[derive(Default)]
pub struct Laps {
    /// Words nothing has been done about yet.
    open: Option<Lap>,
    /// The first step about them has been handed over, and is on its way.
    begun: Option<(usize, Instant, Value)>,
    /// When the hand was last done with a step.
    acted: Option<Instant>,
}

struct Lap {
    first: Instant,
    last: Instant,
    /// When the last of them were known here.
    came: Instant,
    questions: u32,
    given_up: u32,
    asked: Option<Instant>,
}

/// From one moment to another in ms; negative if it was the other way round.
fn from(a: Instant, b: Instant) -> i64 {
    if b >= a { (b - a).as_millis() as i64 } else { -((a - b).as_millis() as i64) }
}

impl Laps {
    pub fn words(&mut self, began: Instant, ended: Instant) {
        let came = Instant::now();
        match self.open.as_mut().filter(|l| began.saturating_duration_since(l.last) < APART) {
            Some(l) => (l.last, l.came) = (ended, came),
            None => self.open = Some(Lap { first: began, last: ended, came, questions: 0, given_up: 0, asked: None }),
        }
    }

    /// They were not meant for us.
    pub fn forget(&mut self) {
        self.open = None;
    }

    pub fn asked(&mut self) {
        if let Some(l) = &mut self.open {
            l.questions += 1;
            l.asked.get_or_insert_with(Instant::now);
        }
    }

    pub fn given_up(&mut self) {
        if let Some(l) = &mut self.open {
            l.given_up += 1;
        }
    }

    /// The answer to the question that was asked at `asked` has come to something: what the whole way looked like up to here.
    fn decided(&mut self, id: u64, asked: Instant, now: Instant, what: &str) -> Option<Value> {
        // one more step of an answer from before these words has nothing to do with them
        let l = self.open.take_if(|l| asked >= l.first)?;
        Some(json!({"id": id, "what": what, "spoke_ms": from(l.first, l.last), "words_came_ms": from(l.last, l.came), "first_asked_ms": l.asked.map(|t| from(l.last, t)),
            "asked_ms": from(l.last, asked), "decided_ms": from(asked, now), "questions": l.questions, "given_up": l.given_up, "total_ms": from(l.last, now)}))
    }

    /// It is something to see on the screen, which is there at once.
    pub fn shown(&mut self, id: u64, asked: Instant) -> Option<Value> {
        self.decided(id, asked, Instant::now(), "mark")
    }

    /// It is a step, which has to be carried out first.
    pub fn begun(&mut self, step: usize, id: u64, asked: Instant) {
        let now = Instant::now();
        if let Some(v) = self.decided(id, asked, now, "step") {
            self.begun = Some((step, now, v));
        }
    }

    /// `started`, `acted`: the first and the last thing the hand did for this step.
    pub fn done(&mut self, step: usize, started: Option<Instant>, acted: Instant) -> Option<Value> {
        self.acted = started.and(Some(acted)).or(self.acted);
        let (_, at, mut v) = self.begun.take_if(|b| b.0 == step)?;
        let Some(started) = started else {
            v["what"] = "nothing was pressed".into();
            return Some(v);
        };
        let total = v["total_ms"].as_i64().unwrap_or(0);
        (v["hand_ms"], v["pressing_ms"], v["total_ms"]) = (from(at, started).into(), from(started, acted.max(started)).into(), (total + from(at, started)).into());
        Some(v)
    }

    /// So many ms after the last step this picture was taken, if that step may be what it was taken for.
    pub fn after_a_step(&self, picture: Instant) -> Option<u64> {
        picture.checked_duration_since(self.acted?).filter(|d| *d < EFFECT).map(|d| d.as_millis() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_way_from_the_words_to_the_hand_in_parts() {
        let (now, ms) = (Instant::now(), Duration::from_millis);
        let mut l = Laps::default();
        assert!(l.shown(1, now).is_none(), "nobody has said anything");
        l.words(now - ms(3000), now - ms(2000));
        l.asked();
        l.words(now - ms(1900), now - ms(900));
        l.given_up();
        l.asked();
        l.begun(7, 4, now - ms(700));
        assert!(l.done(8, None, now).is_none());
        // more is said while the hand is on its way
        l.words(now, now);
        let started = Instant::now() + ms(100);
        let v = l.done(7, Some(started), started + ms(30)).unwrap();
        assert_eq!((&v["id"], &v["questions"], &v["given_up"], &v["spoke_ms"], &v["asked_ms"], &v["pressing_ms"]), (&json!(4), &json!(2), &json!(1), &json!(2100), &json!(200), &json!(30)));
        let n = |k: &str| v[k].as_i64().unwrap();
        assert!((700..800).contains(&n("decided_ms")) && (n("asked_ms") + n("decided_ms") + n("hand_ms") - n("total_ms")).abs() <= 2, "{v}");
        assert!(l.shown(5, Instant::now()).is_some_and(|v| v["questions"] == 0), "what was said since then has a way of its own");
        // it may begin before the last word
        l.words(now, Instant::now() + ms(500));
        assert!(l.shown(6, now).unwrap()["total_ms"].as_i64().unwrap() < 0);
        l.words(now, now);
        assert!(l.shown(6, now - ms(1)).is_none() && l.shown(6, now).is_some(), "asked before a word was said");
        l.words(now, now);
        l.forget();
        assert!(l.shown(7, now).is_none());
        assert_eq!((l.after_a_step(started + ms(230)), l.after_a_step(started), l.after_a_step(started + EFFECT * 2)), (Some(200), None, None));
    }
}
