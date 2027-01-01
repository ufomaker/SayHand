//! Drawing and writing on the screen, as the model wants it, and what becomes of the marks later.
use super::*;

impl Agent {
    /// Draw, write, change or wipe something on the screen. `call`: the function call, once the model has finished saying what.
    /// False if another answer came first.
    pub(super) fn mark(&mut self, flight: u64, a: Action, size: (u32, u32), call: Option<String>) -> bool {
        let whole = call.is_some();
        if !self.claim(flight) {
            return false;
        }
        let Some(f) = self.flights.get(&flight) else { return false };
        let (asked, why, mut frame) = (f.t0, f.why, f.basis.frame.clone());
        if self.marking.as_ref().is_none_or(|m| m.flight != flight) {
            if !why.after_marks() && !matches!(a, Action::Erase { .. })
                && let Some(v) = self.laps.shown(flight, asked)
            {
                self.log.ev("first_act", v);
            }
            self.marking = Some(Marking { flight, why, open: None, reply: None, drew: false, only_replied: true, only_wiped: true });
        }
        if matches!(a, Action::Reply { near: None, .. }) {
            frame = self.store.latest().unwrap_or(frame);
        }
        let scale = self.view.scale(frame.display);
        let (x, y) = (frame.x as f32, frame.y as f32);
        let place = Place { bounds: [x, y, x + frame.w as f32, y + frame.h as f32], scale };
        let at = |p: (i32, i32)| {
            let p = frame.to_desktop(p.0, p.1, size);
            (p.0 as f32, p.1 as f32)
        };
        let cmd = match &a {
            Action::Reply { near, look, stay, text, .. } => {
                let (id, corner) = match self.marking.as_ref().and_then(|m| m.reply.clone()) {
                    Some(r) => r,
                    None => {
                        self.replies += 1;
                        (format!("r{}", self.replies), near.map_or_else(|| self.free_place(&frame, look, scale), at))
                    }
                };
                let m = self.marking.as_mut().expect("set above");
                // another answer in the same breath gets its own place
                m.reply = (!whole).then(|| (id.clone(), corner));
                let text = text.trim_end().to_string();
                Some(Cmd::Put { id, shape: Shape::Text(corner), text, more: !whole, look: *look, stay: *stay, answer: true, with: None, place })
            }
            Action::Label { id, x, y, with, look, stay, text } => {
                let (shape, text) = (Shape::Text(at((*x, *y))), text.trim_end().to_string());
                Some(Cmd::Put { id: id.clone(), shape, text, more: !whole, look: *look, stay: *stay, answer: false, with: with.clone(), place })
            }
            Action::Draw { id, pen, look, stay, text, points } => {
                let points: Vec<P> = points.iter().map(|p| at(*p)).collect();
                let put = |shape| Cmd::Put { id: id.clone(), shape, text: text.clone(), more: !whole, look: *look, stay: *stay, answer: false, with: None, place };
                shape(*pen, &points, scale).map(put)
            }
            Action::EditText { id, line, text } => Some(Cmd::Line { id: id.clone(), n: *line.max(&0) as usize, text: text.trim_end().into() }),
            Action::MoveMark { id, x, y } => Some(Cmd::Move { id: id.clone(), corner: at((*x, *y)) }),
            Action::Erase { id, .. } => Some(Cmd::Erase { which: id.as_str().into() }),
            Action::Restyle { id, look } => Some(Cmd::Restyle { which: id.as_str().into(), look: *look }),
            _ => None,
        };
        // the user may close a text while it is still being written, or while the model thinks about an older picture
        let put = match &cmd {
            Some(Cmd::Put { id, .. }) => Some(id.clone()),
            _ => None,
        };
        let shut = put.as_ref().is_some_and(|id| self.closed.iter().any(|c| c.0 == *id && c.1 > asked));
        let m = self.marking.as_mut().expect("set above");
        m.open = put.clone().filter(|_| !whole && !shut);
        if !whole {
            if let Some(c) = cmd.filter(|_| !shut) {
                self.ink.post(c);
            }
            return true;
        }
        m.only_wiped &= matches!(a, Action::Erase { .. });
        let before = self.ink.watch.seen();
        let effect = match cmd {
            _ if shut => None,
            Some(c) => Some(self.ink.run(c)),
            None => None,
        };
        if matches!(a, Action::Erase { .. })
            && let Some(act) = self.acting.as_mut()
        {
            let now = self.ink.watch.seen();
            act.wiped.extend(before.covers.iter().filter(|c| !now.covers.iter().any(|n| n.0 == c.0)).map(|c| c.1));
            // the model knows what it has wiped itself, so that is no other picture than the one it has seen
            for b in [&mut act.basis, &mut act.seen] {
                if b.marks == before.rev {
                    b.marks = now.rev;
                }
            }
        }
        let drew = put.is_some() && effect.is_some() || effect == Some(Effect::Changed) && !matches!(a, Action::Erase { .. });
        m.drew |= drew;
        m.only_replied &= !drew || matches!(a, Action::Reply { .. });
        let (came, result) = match effect {
            None if shut => (Came::Not, "skipped: the user has closed it"),
            None => (Came::Not, "failed: it needs two different points"),
            Some(Effect::Missing) => (Came::Not, "failed: there is no such mark or line"),
            Some(_) if matches!(a, Action::Reply { .. }) => (Came::Done, "shown to the user"),
            Some(Effect::Same) if put.is_none() => (Came::Done, "it was like that already"),
            Some(_) => (Came::Done, "done"),
        };
        let failed = came == Came::Not && !shut;
        let made = put.clone().filter(|_| effect.is_some());
        if why != Reason::Tidy && made.is_some() {
            self.tidy = (TIDY_AFTER.len(), Instant::now());
        }
        let moved = if let Action::MoveMark { id, .. } = &a { Some(id.clone()) } else { put };
        if let Some(id) = moved.filter(|_| matches!(effect, Some(Effect::Changed | Effect::Same))) {
            let stamp = self.next_id();
            let live = self.ink.watch.seen().marks;
            self.placed.retain(|p| p.id != id && live.iter().any(|m| m.id == p.id));
            if let Some(m) = live.into_iter().find(|m| m.id == id && m.points) {
                self.tracker.put(Target { id: m.id, stamp, group: flight, aim: m.aim, with: m.with, area: m.area, scale, frame: frame.clone() });
            }
            self.placed.push(Placed { id, stamp, frame, lost: false });
        }
        self.counter += 1;
        let id = self.counter as usize;
        let label = a.label();
        if failed { say!("→ {label}（失败）") } else if let Action::Reply { text, .. } = &a { say!("→ 回复：{}", text.trim()) } else { say!("→ {label}") }
        let words = if let Action::Reply { text, .. } = &a && !failed { Some(text.clone()) } else { None };
        self.task.steps.push(Step { flight, private: a.private(), mark: true, made, words, call: call.unwrap_or_default(), ..Step::plain(id, &a.describe(), &label, came, result) });
        (self.task.engaged, self.task.touched) = (true, Instant::now());
        if let (Action::Reply { finished: true, .. }, false) = (&a, failed) {
            self.task.replied = Some((flight, self.task.heard.len()));
        }
        true
    }

    /// This answer has only wiped marks so far, and what it wants to do now does not concern a place that was hidden by them.
    pub(super) fn in_sight(&self, flight: u64, a: &Action, size: (u32, u32)) -> bool {
        let (Some(f), Some(act)) = (self.flights.get(&flight), self.acting.as_ref().filter(|a| a.flight == flight)) else { return false };
        let wiping = self.marking.as_ref().is_some_and(|m| m.flight == flight && m.only_wiped);
        wiping && !act.unseen(&a.clone().with_points(|p| f.basis.frame.to_desktop(p.0, p.1, size)))
    }

    /// Where to write if the model does not say: a calm place where nothing of ours is yet.
    pub(super) fn free_place(&self, frame: &Frame, look: &Look, scale: f32) -> P {
        // the text is not known yet, so this is the room for two or three lines
        let k = scale * look.size.unwrap_or(1.0);
        let taken: Vec<_> = self.ink.watch.seen().marks.iter().map(|m| m.area).collect();
        let p = frame.calm_place(((440.0 * k) as i32, (92.0 * k) as i32), scale, &taken);
        (p.0 as f32, p.1 as f32)
    }

    /// An answer that drew something has arrived completely.
    pub(super) fn marks_over(&mut self, m: Marking, waits: Option<WaitFor>, seen: Option<&Arc<Frame>>) {
        self.acting = None;
        if let Some(id) = m.open {
            self.ink.post(Cmd::Discard { id });
        }
        self.task.touched = Instant::now();
        if self.dirty {
            return self.ask(Reason::NewWords);
        }
        if m.why == Reason::Tidy && self.task.meant == 0 {
            // tidying up is no new task
            self.task.engaged = false;
        }
        let over = self.task.finished.is_some() || matches!(waits, Some(WaitFor::User | WaitFor::Step));
        if matches!(m.why, Reason::Review | Reason::Tidy) || over {
            // a look at the marks alone does not change whose turn it is
            self.task.step = waits == Some(WaitFor::Step) || self.task.step && m.why.after_marks() && self.task.finished.is_none() && waits.is_none();
            self.rest();
            // whether everything can be read and is in the right place is for the model to see, also after it has corrected something
            if m.drew && self.look.is_none() && (!m.only_replied || self.cfg.checks_replies()) {
                self.look = Some((Instant::now(), Reason::Review));
            }
        } else if waits == Some(WaitFor::Screen) {
            self.wait_for_screen(m.why, seen);
        } else if m.drew {
            // the task goes on, and the picture for the next step shows the marks as well
            self.look = Some((Instant::now(), Reason::NextStep));
        } else {
            self.ask(Reason::NextStep);
        }
    }

    /// Marks that point at something on the screen show the user what to do.
    pub(super) fn teaching(&self) -> bool {
        self.ink.watch.seen().marks.iter().any(|m| m.points)
    }

    /// The user did something while marks show what to do: these may be out of place now, or the next step is due.
    pub(super) fn on_user_touch(&mut self, touch: Touch) {
        let follows = touch == Touch::Button && self.teaching() || self.task.step && matches!(touch, Touch::Button | Touch::Key);
        if !follows || self.confirm.is_some() || self.task.heard.trim().is_empty() {
            return;
        }
        // what is being checked on the old picture no longer matters
        let drawing = self.marking.as_ref().map(|m| m.flight);
        self.drop_flights(|f| f.looks() && drawing.is_none());
        if self.before_click.is_none() {
            self.before_click = self.store.latest();
        }
        self.look = Some((Instant::now() + if touch == Touch::Key { TYPED } else { Duration::ZERO }, Reason::Clicked));
    }

    /// What marks point at has moved, is gone or is back. The model decides only about what could not be found.
    pub(super) fn on_track(&mut self, n: News) {
        let known = |s: &Self, ids: Ids| -> Vec<String> { ids.into_iter().filter(|(id, t)| s.placed.iter().any(|p| p.id == *id && p.stamp == *t)).map(|i| i.0).collect() };
        match n {
            News::Moved { marks, by, frame } => {
                // a mark the model has just put somewhere else is not carried off from there
                let ids = known(self, marks);
                if ids.is_empty() || self.ink.run(Cmd::Follow { ids: ids.clone(), by }) != Effect::Changed {
                    return;
                }
                self.log.ev("marks_followed", json!({"marks": ids.len(), "by": [by.0, by.1], "after_ms": frame.at.elapsed().as_millis() as u64}));
                for p in self.placed.iter_mut().filter(|p| ids.contains(&p.id)) {
                    (p.frame, p.lost) = (frame.clone(), false);
                }
            }
            News::Back { marks } => {
                let ids = known(self, marks);
                self.placed.iter_mut().filter(|p| ids.contains(&p.id)).for_each(|p| p.lost = false);
            }
            News::Lost { marks, since } => {
                let ids = known(self, marks);
                self.placed.iter_mut().filter(|p| ids.contains(&p.id)).for_each(|p| p.lost = true);
                if ids.is_empty() || self.confirm.is_some() || self.task.heard.trim().is_empty() {
                    return;
                }
                self.log.ev("target_lost", json!({"marks": ids.len()}));
                self.lost_since = since;
                if self.look.is_none() {
                    self.look = Some((Instant::now(), Reason::Lost));
                }
            }
        }
    }

    /// Look at the screen again if that was wanted and everything is in place.
    pub(super) fn look_again(&mut self, now: Instant) {
        let Some((since, why)) = self.look else { return };
        if self.acting.is_some() || self.confirm.is_some() || !self.flights.is_empty() {
            return;
        }
        if now < since + if why == Reason::Clicked { REACTED } else { SHOWN } || self.ink.watch.seen().settled_at.is_some_and(|t| now < t + SHOWN) {
            return;
        }
        if why == Reason::Clicked && self.store.moving(Duration::from_millis(300)).is_some() && now < since + REACTED * 4 {
            return;
        }
        if why != Reason::NextStep && self.task.heard.len() > self.task.meant && !self.open() {
            // the user may be asking for something, and if not, the model does not get to read them
            if now < self.task.last_heard + Duration::from_secs(2) {
                return;
            }
            self.forget_talk();
        }
        if self.can_wait(why) && self.task.unseen.is_some() && now < self.task.last_heard + Duration::from_secs(2) {
            return; // the question about these words brings the marks along
        }
        self.look = None;
        if why == Reason::Lost {
            if self.looked > self.lost_since {
                return; // the model has seen it already
            }
        }
        if why == Reason::Clicked {
            // whoever is being shown a step has most likely done it; otherwise a click that did nothing to the screen moved no mark either
            let same = self.before_click.take().zip(self.store.latest()).is_some_and(|(b, f)| !self.store.differs(&b, &f, since));
            if same && !self.task.step {
                return self.log.ev("click_without_effect", json!({}));
            }
            self.task.only_looked = 0;
            // the user follows the marks, so the session stays open
            (self.last_voice, self.task.touched) = (now, now);
        }
        self.ask(why);
    }

    /// The user pressed the small cross of a text.
    pub(super) fn on_close(&mut self, id: String) {
        let text = self.ink.watch.seen().marks.into_iter().find(|m| m.id == id).map_or(String::new(), |m| m.text);
        self.ink.run(Cmd::Close { id: id.clone() });
        self.log.ev("mark_closed", json!({}));
        if self.task.engaged {
            self.counter += 1;
            let n = self.counter as usize;
            let what = format!("the user closed your mark {id:?}: {text:?}");
            self.task.steps.push(Step { private: true, mark: true, ..Step::plain(n, &what, "", Came::Other, "it is gone") });
        }
        self.closed.push((id, Instant::now()));
        if self.closed.len() > 20 {
            self.closed.remove(0);
        }
    }

    /// Texts that stay until they are erased are on the screen while nothing is being done, and may still be looked at.
    pub(super) fn untidy(&self) -> bool {
        let idle = self.task.finished.is_some() || self.task.resting || !self.task.engaged;
        self.tidy.0 > 0 && idle && self.paused.is_none() && self.session.as_ref().is_some_and(|s| s.up) && !self.teaching() && !self.task.step
            && self.ink.watch.seen().marks.iter().any(|m| m.stay == Stay::Keep && !m.text.is_empty())
    }
}
