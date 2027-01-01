//! The user says something new while a row of steps is being done, where a model listens all the time.
//!
//! One answer often holds many steps, and the next question used to come only after the last of them. Now it is asked beside them, with a picture
//! from the middle of the row and with what is being done and what follows. The hand does not stop for that. The answer decides: `wait` means that
//! the row may go on, and nobody notices anything of the question; new steps mean that they come first, so the step being done is finished, the
//! rest is left, and the model hears that it was; `done` ends it at once. No list of words has a say in it.
use super::*;

/// For whoever asks what became of the steps that follow.
pub(super) const FOLLOWS: &str = "not done yet: it follows by itself";
/// The model may write down again what is about to be done anyway, and it would be done twice. So many of the next steps are compared.
const NEXT_STEPS: usize = 3;

/// A question asked beside a row, and its answer until it is clear what it wants.
pub(super) struct Between {
    /// The answer whose steps are being done.
    row: u64,
    /// The step that was being done and the ones after it, on the desktop.
    next: Vec<Action>,
    kept: Vec<((u32, u32), ModelEv)>,
    /// It wants something else. Its steps begin as soon as the one being done is over.
    turns: Option<Instant>,
    /// The row goes on, and what this answer writes for the user is shown as soon as the click being done is over.
    stays: bool,
}

impl Between {
    /// Nobody knows yet what it wants.
    pub(super) fn open(&self) -> bool {
        self.turns.is_none() && !self.stays
    }
}

enum Verdict {
    /// The row may go on. For the log: how that was said.
    GoesOn(&'static str),
    /// Something else comes first, or instead.
    Else,
    /// Nothing more is wanted.
    Over,
}

impl Agent {
    /// The user has said something new to us, and the row being done has more to come than a pause.
    pub(super) fn may_ask_between(&self, why: Reason) -> bool {
        let Some(a) = self.acting.as_ref().filter(|_| matches!(why, Reason::Speech | Reason::Silence | Reason::Between)) else { return false };
        // nobody says when a sentence begins or ends
        let ours = !self.whole() && self.task.for_us;
        let free = self.marking.is_none() && self.confirm.is_none() && self.paused.is_none() && self.turning().is_none();
        let more = !a.closed && self.flights.contains_key(&a.flight) || a.queue.iter().any(|q| !matches!(q.action, Action::Pause { .. } | Action::Wait { .. }));
        // one question about the same words is enough
        let asked = self.flights.values().any(|f| f.between.is_some() && !f.hedged && f.known.heard == self.task.heard.len());
        ours && free && more && !asked && !self.task.nothing_new(self.task.since(a.heard))
    }

    /// For the question: what is going on, on the picture that goes with it.
    pub(super) fn row_text(&self, frame: &Frame, size: (u32, u32)) -> String {
        let Some(a) = &self.acting else { return String::new() };
        let on = |a: &Action| a.clone().with_points(|p| frame.from_desktop(p.0 as f32, p.1 as f32, size)).describe();
        let now = a.running.and_then(|id| self.task.steps.iter().find(|s| s.id == id)).and_then(|s| s.acts.first()).map_or("nothing".into(), on);
        let then = a.queue.iter().map(|q| on(&q.action)).collect::<Vec<_>>().join(THEN);
        let then = if then.is_empty() { "what else you wrote follows".into() } else { format!("these follow by themselves: {then}") };
        format!("\nThe steps of your last answer are still being done, one after another, and this screenshot was taken in the middle of that. Being done now: {now}. After it {then}\n{}", self.vision.prompts.note("in_between", &[]))
    }

    /// The question is on its way.
    pub(super) fn asked_between(&mut self, id: u64) {
        let Some(a) = &self.acting else { return };
        let now = a.running.and_then(|id| self.task.steps.iter().find(|s| s.id == id)).and_then(|s| s.acts.first()).cloned();
        let next = now.into_iter().chain(a.queue.iter().map(|q| q.action.clone())).filter(|a| !matches!(a, Action::Pause { .. } | Action::Wait { .. })).take(NEXT_STEPS).collect();
        let row = a.flight;
        if let Some(f) = self.flights.get_mut(&id) {
            f.between = Some(Between { row, next, kept: vec![], turns: None, stays: false });
        }
    }

    /// The question whose answer comes next, once the step being done is over.
    pub(super) fn turning(&self) -> Option<u64> {
        self.flights.iter().find(|(_, f)| f.between.as_ref().is_some_and(|b| b.turns.is_some())).map(|(id, _)| *id)
    }

    /// Something of an answer to such a question.
    pub(super) fn on_between(&mut self, id: u64, size: (u32, u32), e: ModelEv) {
        let Some(f) = self.flights.get_mut(&id) else { return };
        let Some(b) = f.between.as_mut() else { return };
        f.alive = Instant::now();
        f.got |= !matches!(e, ModelEv::Failed(_) | ModelEv::Alive | ModelEv::Coming | ModelEv::Thought(_));
        if b.turns.is_some() || b.stays {
            return b.kept.push((size, e));
        }
        let verdict = match &e {
            ModelEv::Call { action, .. } => match action {
                Action::Wait { .. } => Some(Verdict::GoesOn("wait")),
                Action::Done | Action::Reply { finished: true, .. } => Some(Verdict::Over),
                a if aside(&a.name()) || a.is_mark() || matches!(a, Action::Pause { .. }) => None,
                a => {
                    let a = a.clone().with_points(|p| f.basis.frame.to_desktop(p.0, p.1, size));
                    Some(if b.next.iter().any(|n| alike(n, &a)) { Verdict::GoesOn("the same steps again") } else { Verdict::Else })
                }
            },
            // it wanted to do something, and is to hear why that did not work
            ModelEv::Misread { .. } => Some(Verdict::Else),
            ModelEv::End { .. } => Some(Verdict::GoesOn(if b.kept.iter().any(|k| matches!(&k.1, ModelEv::Call { action, .. } if action.is_mark())) { "only an answer" } else { "nothing" })),
            ModelEv::Failed(_) => Some(Verdict::GoesOn("failed")),
            _ => None,
        };
        let ended = matches!(e, ModelEv::End { .. } | ModelEv::Failed(_));
        b.kept.push((size, e));
        let (word, verdict) = match verdict {
            None => return,
            Some(Verdict::GoesOn(how)) => (how, None),
            Some(Verdict::Else) => ("something else first", Some(false)),
            Some(Verdict::Over) => ("over", Some(true)),
        };
        let (row, ms, heard) = (b.row, f.t0.elapsed().as_millis() as u64, f.known.heard);
        let going = self.acting.as_ref().filter(|a| a.flight == row);
        self.log.ev("new_words", json!({"id": id, "row": row, "verdict": word, "ms": ms, "after_last_word": self.task.last_heard.elapsed().as_millis() as u64, "newer": self.task.heard.len() > heard,
            "left": going.map(|a| a.queue.len()), "still_going": going.is_some()}));
        match verdict {
            None => {
                if let Some(a) = &mut self.acting {
                    a.heard = a.heard.max(heard);
                }
                // a click is not done if anything of ours on the screen has changed since the picture it was decided on
                let clicks = self.acting.as_ref().and_then(|a| a.running).and_then(|id| self.task.steps.iter().find(|s| s.id == id)).is_some_and(|s| s.acts.first().is_some_and(Action::presses));
                match self.flights.get_mut(&id).and_then(|f| f.between.as_mut()) {
                    Some(b) if clicks && b.kept.iter().any(|k| matches!(&k.1, ModelEv::Call { action, .. } if action.is_mark())) => b.stays = true,
                    _ => self.row_stays(id, ended),
                }
            }
            Some(over) => self.row_turns(id, over),
        }
    }

    /// The step being done is over: now the user can be shown what they wanted to know.
    pub(super) fn show_beside(&mut self) {
        while let Some((&id, f)) = self.flights.iter().find(|(_, f)| f.between.as_ref().is_some_and(|b| b.stays)) {
            let ended = f.between.iter().flat_map(|b| &b.kept).any(|k| matches!(k.1, ModelEv::End { .. } | ModelEv::Failed(_)));
            self.heed(id, ended);
        }
    }

    /// The row goes on as if nobody had asked.
    fn row_stays(&mut self, id: u64, ended: bool) {
        self.heed(id, ended);
        // it had waited for this
        if self.acting.as_ref().is_some_and(|a| a.agreed && a.running.is_none()) {
            return self.go_on_in_the_row();
        }
        // even more was said, and only one is asked at a time
        if self.dirty && self.may_ask_between(Reason::Between) {
            return self.ask(Reason::Between);
        }
        // the row was over before the answer came, and nobody has asked since
        let nobody = self.acting.is_none() && self.flights.is_empty() && self.held.is_none() && self.put_off.is_none() && self.look.is_none();
        if nobody && self.task.finished.is_none() {
            self.ask(Reason::NextStep);
        }
    }

    /// What such an answer has noted or written for the user counts all the same.
    fn heed(&mut self, id: u64, ended: bool) {
        let Some(mut f) = self.flights.remove(&id) else { return };
        let kept = f.between.take().map_or(vec![], |b| b.kept);
        let (heard, lined) = (f.known.heard, f.abort.is_none());
        // whoever knew fewer words has nothing to add
        let older: Vec<_> = self.flights.extract_if(.., |_, f| f.between.is_some() && f.known.heard <= heard).collect();
        older.iter().for_each(|(k, f)| self.see_out(*k, f, overtaken::WORDS));
        self.flights.insert(id, f);
        for (size, e) in kept {
            match e {
                ModelEv::Call { action, call, .. } if aside(&action.name()) => self.jot(id, call, action, size),
                ModelEv::Call { action, call, .. } if action.is_mark() => self.mark_beside(id, action, size, call),
                ModelEv::End { ms, usage, usd, tier, calls, tokens, place } => {
                    let names: Vec<_> = calls.iter().map(|c| c.1.as_str()).collect();
                    self.log.ev("answered", json!({"id": id, "ms": ms, "usage": usage, "usd": usd, "tier": tier, "calls": names, "tokens": tokens}));
                    let Some(f) = self.flights.remove(&id) else { continue };
                    if f.won || self.one_lane() {
                        self.adopt(id, f.known.clone(), place, calls, tokens);
                    }
                    self.account(&f, usd);
                }
                // the next question comes after the row, and tries again
                ModelEv::Failed(error) => {
                    self.log.ev("ask_failed", json!({"id": id, "error": error, "between": true}));
                    if lined {
                        self.line_failed();
                    }
                }
                _ => {}
            }
        }
        if let Some(f) = self.flights.remove(&id).filter(|_| !ended) {
            self.see_out(id, &f, Reason::Between.name());
        }
    }

    /// Drawn or written while the hand goes on with something else.
    fn mark_beside(&mut self, id: u64, action: Action, size: (u32, u32), call: String) {
        let Some(f) = self.flights.remove(&id) else { return };
        let words = f.known.heard;
        let (mut row, others) = (self.acting.take(), std::mem::take(&mut self.flights));
        let (before, adds) = (self.ink.watch.rev(), matches!(action, Action::Reply { .. } | Action::Label { .. } | Action::Draw { .. }));
        self.flights.insert(id, f);
        self.mark(id, action, size, Some(call));
        // what is under it now is still not pressed, and nothing else has changed for the steps that follow
        if let Some(a) = row.as_mut().filter(|a| adds && a.seen.marks == before) {
            a.seen.marks = self.ink.watch.rev();
        }
        self.task.led_to(words);
        self.taken_up(words);
        let f = self.flights.remove(&id);
        (self.acting, self.marking, self.flights) = (row, None, others);
        self.flights.extend(f.map(|f| (id, f)));
    }

    /// Something else comes first. `over`: nothing more is to be done at all, so not even the step being done is finished.
    fn row_turns(&mut self, id: u64, over: bool) {
        if let Some(b) = self.flights.get_mut(&id).and_then(|f| f.between.as_mut()) {
            b.turns = Some(Instant::now());
        }
        if self.acting.is_none() {
            return self.turn_now(id);
        }
        // a long text does not hold up something else for as long as it takes
        let now = self.acting.as_ref().and_then(|a| a.running).and_then(|id| self.task.steps.iter().find(|s| s.id == id)).and_then(|s| s.acts.first());
        let types = matches!(now, Some(Action::Type { .. })) && self.task.holding().is_empty();
        if types && !over {
            self.next.by_words(self.generation.load(Ordering::Relaxed) + 1);
        }
        if types || over {
            self.generation.fetch_add(1, Ordering::Relaxed);
        }
        self.cut_row(over);
        if self.acting.as_ref().is_some_and(|a| a.running.is_none()) {
            self.go_on_in_the_row();
        }
    }

    /// What is left of the row is not done any more, up to where nothing is held down: a thing that is being dragged is not dropped halfway.
    pub(super) fn cut_row(&mut self, all: bool) {
        let held = !self.task.holding().is_empty();
        let Some(a) = &mut self.acting else { return };
        let takes = a.running.and_then(|id| self.task.steps.iter().find(|s| s.id == id)).and_then(|s| s.acts.first());
        let held = !all && !matches!(takes, Some(Action::Release)) && (held || matches!(takes, Some(Action::Hold { .. })));
        let keep = match a.queue.iter().position(|q| q.action == Action::Release).filter(|_| held) {
            Some(i) => i + 1,
            // that is still to come
            None if held && !a.closed && self.flights.contains_key(&a.flight) => return,
            None => 0,
        };
        a.closed = true;
        let (flight, rest) = (a.flight, a.queue.split_off(keep));
        if !rest.is_empty() {
            self.leave_out(flight, rest, if all { SPOKE } else { ELSE_FIRST });
        }
        self.announce();
    }

    /// The step being done is over, so this answer is one like any other now.
    pub(super) fn turn_now(&mut self, id: u64) {
        let Some(b) = self.flights.get_mut(&id).and_then(|f| f.between.take()) else { return };
        self.log.ev("turns", json!({"id": id, "row": b.row, "finished_the_step_ms": b.turns.map(|t| t.elapsed().as_millis() as u64), "after_last_word": self.task.last_heard.elapsed().as_millis() as u64}));
        (self.acting, self.dirty) = (None, false);
        for (size, e) in b.kept {
            self.on_model(id, size, e);
        }
    }
}
