//! The steps of an answer are carried out one after another, and what has come of each is noted.
use super::*;

/// After "done", if so.
const DRIFTED: &str = "; the target area had changed since your screenshot";
/// So many letters tell where a text was broken off.
const LAST_TYPED: usize = 12;

impl Agent {
    /// One more call of the answer whose first steps are being done.
    pub(super) fn in_a_row(&mut self, action: Action, call: String, target: Option<Pressed>, size: (u32, u32), paused: bool) {
        let Some(a) = &mut self.acting else { return };
        let last = matches!(action, Action::Wait { .. });
        if let (Action::LookCloser { parts }, true, false) = (&action, self.vision.case.parts, a.closed || paused) {
            // enlarged on the picture that shows what the steps before it did
            let (flight, parts) = (a.flight, parts.clone());
            a.closed = true;
            self.look_closer(flight, call, parts);
        } else if matches!(action, Action::Erase { .. }) && !a.closed && !paused {
            // the hand is on its way and goes by the marks as they were; the steps that follow do not need it, and it is told that it was left
            self.log.ev("ignored", json!({"id": a.flight, "action": action.name()}));
        } else if a.closed || paused || !action.by_hand() {
            // drawing, waiting, finishing and questions to the user come after a look at what the steps have done;
            // and what follows them relies on them
            self.log.ev("ignored", json!({"id": a.flight, "action": action.name()}));
            a.closed = true;
        } else {
            let frame = &a.seen.frame;
            let (name, action) = (action.name(), action.with_points(|p| frame.to_desktop(p.0, p.1, size)));
            if a.unseen(&action) {
                self.log.ev("ignored", json!({"id": a.flight, "action": name}));
                a.closed = true;
            } else {
                a.queue.push_back(Queued { action, call, target });
                // what comes after the next picture is for the next answer
                a.closed = last;
            }
        }
        if self.turning().is_some() {
            self.cut_row(false);
        }
        if self.acting.as_ref().is_some_and(|a| a.idle.is_some()) {
            return self.go_on_in_the_row();
        }
        self.announce();
    }

    /// Let the executor know what comes after the current step.
    pub(super) fn announce(&self) {
        let Some(a) = &self.acting else { return };
        let q = a.queue.front().map(|q| &q.action);
        // the user has said something new, and all that is left of this answer is to let time go by
        let through = a.closed || !self.flights.contains_key(&a.flight);
        let idle = through && a.queue.iter().all(|q| matches!(q.action, Action::Pause { .. } | Action::Wait { .. }));
        self.next.watched(self.filmed.as_ref().is_some_and(|f| f.flight == a.flight));
        self.next.spoken(idle && !self.task.nothing_new(self.task.since(self.task.led.max(a.heard))) || self.turning().is_some());
        let again = q.and_then(Action::point).is_some_and(|p| a.pressed.iter().any(|&o| close_by(o, p)));
        if q.is_none() && (a.closed || !self.flights.contains_key(&a.flight)) {
            return self.next.none_comes();
        }
        self.next.set(q, again);
    }

    /// The next step of the same answer, or the end of it.
    pub(super) fn go_on_in_the_row(&mut self) {
        let (frame, front, marks) = (self.store.latest(), self.foreground(), self.ink.watch.rev());
        let Some(a) = &mut self.acting else { return };
        // it cannot be taken back, and the user may just have said that they do not want it any more
        if a.agreed && !a.queue.is_empty() {
            if self.flights.values().any(|f| f.between.as_ref().is_some_and(Between::open)) {
                return; // see `row_stays`
            }
            if !self.task.nothing_new(self.task.since(a.heard)) {
                self.cut_row(true); // nobody has read that yet
            }
        }
        let Some(a) = &mut self.acting else { return };
        let Some(q) = a.queue.pop_front() else {
            return if a.closed { self.row_over() };
        };
        let frame = frame.unwrap_or_else(|| a.seen.frame.clone());
        a.basis = match q.action.point() {
            // what is meant is new since the picture the model saw
            None if matches!(q.action, Action::ClickText { .. }) => Basis { foreground: ANY_WINDOW, insist: a.insist, ..a.seen.clone() },
            // the keyboard goes to whatever has the focus by now
            None => Basis { frame, foreground: ANY_WINDOW, marks, insist: a.insist, under: a.front },
            // pressing it may well have changed it, but must not have put another window there
            Some(p) if a.pressed.iter().any(|&o| close_by(o, p)) => Basis { frame, foreground: a.front, marks: a.seen.marks, insist: a.insist, under: a.front },
            // the target has to look as it did on the picture, whichever window is in front
            Some(_) => Basis { foreground: ANY_WINDOW, insist: a.insist, ..a.seen.clone() },
        };
        a.front = front;
        self.begin(q.action, q.call, q.target, true);
    }

    /// Everything the answer wanted has been done.
    pub(super) fn row_over(&mut self) {
        if self.acting.take().is_some() {
            if let Some(id) = self.turning() {
                return self.turn_now(id);
            }
            self.after_step(Reason::NextStep);
        }
    }

    /// `row`: comes right after another step of the same answer.
    pub(super) fn begin(&mut self, action: Action, call: String, target: Option<Pressed>, row: bool) {
        self.counter += 1;
        let id = self.counter as usize;
        let Some(a) = &mut self.acting else { return };
        a.running = Some(id);
        if !row {
            // for all of this answer: a click may come after a move to the same moving thing
            a.insist = std::mem::take(&mut self.task.sent_back);
            a.basis.insist = a.insist;
        }
        self.task.engaged = true;
        if let Some(f) = self.flights.get_mut(&a.flight) {
            f.used = true;
        }
        let (flight, point) = (a.flight, action.point());
        a.idle = None;
        let goes_down = action.presses() || action.grabs();
        let sure = point.or_else(|| self.tip.last()).is_some_and(|p| self.task.insists(p));
        let look = target.as_ref().filter(|_| self.cfg.provider.precise && goes_down && !sure).map(|t| t.what.clone());
        let job = Job::Do { gen_: a.generation, step: id, action: action.clone(), basis: a.basis.clone(), follows: row, look };
        if let Some(p) = point.filter(|_| action.presses()) {
            let first = a.pressed.is_empty() && self.flights.get(&flight).is_some_and(|f| f.why == Reason::Agreed);
            match self.task.agreed.iter_mut().find(|o| close_by(o.0, p)) {
                Some(o) => o.1 = Instant::now(),
                None if first => self.task.agreed.push((p, Instant::now())),
                None => {}
            }
        }
        a.pressed.extend(point);
        self.task.steps.push(Step { flight, point, call, small: target.as_ref().is_some_and(|t| t.small), what: target.map(|t| clip(&t.what, WHAT)), private: action.private(), acts: vec![action.clone()], ..Step::plain(id, &action.describe(), &action.label(), Came::Begun, STARTED) });
        self.announce();
        let _ = self.jobs.send(job);
        self.note_begun(id, flight, &action);
    }

    /// For the log, once the hand is on its way: nothing here may hold it up.
    fn note_begun(&mut self, step: usize, flight: u64, action: &Action) {
        let Some(asked) = self.flights.get(&flight).map(|f| f.t0) else { return };
        self.laps.begun(step, flight, asked);
        if let Some(b) = self.held_back.take() {
            let to = action.point().filter(|_| action.presses());
            self.log.ev("after_held_back", json!({"step": b.step, "id": flight, "ms": b.at.elapsed().as_millis() as u64, "action": action.name(), "same_place": to.map(|p| close_by(p, b.point)), "away": to.map(|p| [p.0 - b.point.0, p.1 - b.point.1])}));
        }
    }

    pub(super) fn on_executed(&mut self, o: Outcome) {
        if let (0, Kind::Failed((why, said))) = (o.step, &o.kind) {
            // something that was to stay down did not
            self.log.ev("let_go", json!({"why": why}));
            if !self.task.holding().is_empty() {
                let n = self.next_id() as usize;
                self.task.steps.push(Step::plain(n, "release", "松开", Came::Done, &format!("{DONE} by the program: {why}")));
                say!("→ {said}");
            }
            return;
        }
        let Some(mut a) = self.acting.take_if(|a| a.running == Some(o.step)) else { return };
        let moved = self.where_it_was(&o);
        let times = self.pressed_here(o.step);
        let by = if self.paused.is_some() { ", because the user took over" } else { "" };
        let front = self.foreground();
        let Some(st) = self.task.steps.iter_mut().find(|s| s.id == o.step) else { return };
        st.came = match &o.kind {
            Kind::Done { .. } if self.practice => Came::Other,
            Kind::Done { .. } => Came::Done,
            Kind::Stale(_) | Kind::Covered(_) | Kind::Aborted { .. } | Kind::Failed(_) => Came::Not,
        };
        // what was done, and nothing about whether it helped: that is for the model to see on the next picture. Only that a page has not moved is
        // not to be seen there: DeepSeek went on for half a minute trying to get further down at the end of a page
        let stuck = matches!(st.acts.first(), Some(Action::Scroll { .. })) && matches!(o.notes.waited, Some((_, Over::Nothing)));
        st.result = match &o.kind {
            Kind::Done { .. } if self.practice => "practice run, not really carried out; treat it as done".into(),
            Kind::Done { .. } if times > 1 => format!("done; you have pressed at this place {times} times now{}", if o.drifted { DRIFTED } else { "" }),
            Kind::Done { .. } if stuck => STUCK.into(),
            Kind::Done { .. } if o.drifted => format!("done{DRIFTED}"),
            // it is told what to do instead, or next time it puts a useless step after the pause, so that it takes its time
            Kind::Done { .. } if o.rested && a.queue.front().is_some_and(|q| matches!(q.action, Action::Wait { .. })) => {
                "done; with only a wait after it, it did not go by its time: the next picture was taken once the screen was at rest. If that is too early, just wait again, with no other step".into()
            }
            Kind::Done { .. } if o.rested => "done; as the last step it did not go by its time: the next picture was taken once the screen was at rest".into(),
            Kind::Done { .. } => match o.notes.shown {
                Some(Ok(_)) => WINDOW_CAME.into(),
                Some(Err(t)) => format!("done; {:.1} s {NO_WINDOW_YET}", t.as_secs_f64()),
                None => DONE.into(),
            },
            Kind::Stale((why, _)) => format!("skipped, nothing was pressed: {why}"),
            Kind::Covered(id) => format!("skipped, nothing was pressed: your own mark {id:?} lies over the target"),
            Kind::Aborted { typed: 0 } => format!("stopped before it took effect{by}"),
            Kind::Aborted { typed } => {
                let text = st.acts.first().map_or("", |a| if let Action::Type { text } = a { text.as_str() } else { "" }).replace("\r\n", "\n");
                let last: String = text.chars().skip(typed.saturating_sub(LAST_TYPED)).take(*typed.min(&LAST_TYPED)).collect();
                format!("stopped after {typed} of {} characters{by}; the last ones there are {last:?}, the rest is missing", text.chars().count())
            }
            Kind::Failed((why, _)) => format!("failed: {why}"),
        };
        st.behind = matches!(o.notes.shown, Some(Err(_))).then(|| (front, Instant::now()));
        if moved && st.came == Came::Done {
            st.result += "; enlarged, it was found a little beside the place you gave, and pressed there";
        }
        st.unmoved = o.kind == Kind::Done { changed: false } && (st.clicks() || st.waits());
        // that much is known without looking: the taskbar has a place of its own
        let bar = st.what.as_ref().is_some_and(|w| w.contains("任务栏") || w.to_lowercase().contains("taskbar"));
        if let Some(side) = st.point.filter(|_| bar && st.came == Came::Done).and_then(|p| displays::beside((self.taskbar)(p)?, p)) {
            st.result += &format!("; this place is not on the taskbar but {side} it");
        }
        let text = st.acts.first().map_or_else(|| st.text.clone(), Action::describe);
        let point = st.point;
        let shown = if st.private { self.log.private_step(&text) } else { json!(text) };
        let since = |t: Instant| t.saturating_duration_since(self.task.last_heard).as_millis() as u64;
        // a step that waited for the full time: where did the screen keep moving?
        let busy = (o.acted.elapsed().as_millis() as u64 + 100 >= self.cfg.screen.max_settle_ms)
            .then(|| self.store.moving(Duration::from_millis(400)))
            .flatten()
            .map(|(r, n)| json!({"area": [r.x0, r.y0, r.x1, r.y1], "squares": n}));
        self.log.ev(
            "step",
            json!({"id": a.flight, "action": shown, "result": match &o.kind { Kind::Stale(_) => "过期".into(), Kind::Covered(_) => "被标注遮挡".into(), k => format!("{k:?}") },
                "started_ago": o.started.map(|t| t.elapsed().as_millis() as u64), "acted_ago": o.acted.elapsed().as_millis() as u64,
                "after_last_word": o.started.map(since), "kept_moving": busy, "hurried": o.hurried, "rested": o.rested, "drifted": o.drifted, "times_here": times,
                "waited_ms": o.notes.waited.map(|w| w.0.as_millis() as u64), "wait_over": o.notes.waited.map(|w| w.1.name()),
                "changed_target": o.notes.recolored.map(|r| r.map(told_in_numbers)), "only_color": o.notes.recolored.map(|r| r[0].is_some_and(|r| r.only_color())),
                "window_after_ms": o.notes.shown.and_then(Result::ok).map(|t| t.as_millis() as u64), "no_window_ms": o.notes.shown.and_then(Result::err).map(|t| t.as_millis() as u64),
                "pressed": o.notes.pressed.map(|p| [p.0, p.1]), "why": match &o.kind { Kind::Stale((_, why)) => Some(*why), _ => None }}),
        );
        if let Some(v) = self.laps.done(o.step, o.started, o.acted) {
            self.log.ev("first_act", v);
        }
        if o.kind == Kind::Stale(TARGET_CHANGED) {
            self.held_back = point.map(|point| HeldBack { step: o.step, at: Instant::now(), point });
            self.snaps.keep(&self.log, a.flight, "blocked", [("asked", Some(a.seen.frame.clone())), ("now", self.store.latest())]);
        }
        self.task.sent_back |= o.kind == Kind::Stale(TARGET_CHANGED);
        let result = match &o.kind {
            Kind::Done { .. } if self.practice => "仅记录".into(),
            Kind::Done { .. } if o.drifted => "已执行，目标区域在截图后有变化".into(),
            Kind::Done { .. } if times > 1 => format!("已执行，同一位置第 {times} 次"),
            Kind::Done { .. } => "已执行".into(),
            Kind::Stale((_, why)) => format!("未执行，{why}"),
            Kind::Covered(_) => "未执行，目标被标注遮挡".into(),
            Kind::Aborted { typed: 0 } => "已取消".into(),
            Kind::Aborted { typed } => format!("已中断，已输入 {typed} 个字"),
            Kind::Failed((_, why)) => format!("失败，{why}"),
        };
        say!("→ {}（{result}）", st.label);
        // the rest is only given up if this step could not be done at all, or the user has something else in mind by now
        let going = matches!(o.kind, Kind::Done { .. }) && self.generation.load(Ordering::Relaxed) == a.generation;
        if !going && !a.queue.is_empty() {
            self.leave_out(a.flight, std::mem::take(&mut a.queue), if matches!(o.kind, Kind::Done { .. } | Kind::Aborted { .. }) { SPOKE } else { FAILED_BEFORE });
        }
        if o.kind == Kind::Failed(OUT_OF_REACH) {
            // what to do about it is for the model to say, but the user should know how it could be done
            self.log.ev("admin_window", json!({}));
            say!("  以管理员身份运行本程序才能操作此窗口");
        }
        self.task.touched = Instant::now();
        match o.kind {
            Kind::Done { .. } => {
                self.task.wait_anew();
                let more = going && (!a.queue.is_empty() || !a.closed && self.flights.contains_key(&a.flight));
                (a.running, a.idle) = (None, Some(Instant::now()));
                self.acting = Some(a);
                self.show_beside();
                if more { self.go_on_in_the_row() } else { self.row_over() }
            }
            k => {
                if let Some(id) = self.turning() {
                    return self.turn_now(id);
                }
                self.drop_flights(|_| true);
                self.after_step(if matches!(k, Kind::Stale(_) | Kind::Covered(_)) { Reason::Stale } else { Reason::NotDone });
            }
        }
    }

    /// What a look just before the press has shown about its place. Returns whether that is another one than the model had in mind.
    fn where_it_was(&mut self, o: &Outcome) -> bool {
        let Some(st) = self.task.steps.iter_mut().find(|s| s.id == o.step) else { return false };
        let Some(a) = st.acts.first().filter(|a| a.presses() || a.grabs()) else { return false };
        let named = st.point.or_else(|| self.tip.last());
        match (&o.kind, o.notes.pressed) {
            (Kind::Stale(why), _) if *why == NOT_SEEN => {
                self.task.not_there.extend(named);
                return false;
            }
            (Kind::Done { .. }, _) => self.task.not_there.clear(),
            _ => {}
        }
        let (Some(was), Some(to)) = (st.point, o.notes.pressed) else { return false };
        st.acts[0] = a.clone().moved_to(to);
        st.point = Some(to);
        (was.0 - to.0).abs().max((was.1 - to.1).abs()) > SAME_PLACE
    }

    /// How many times this task has pressed where this step did, itself included, if more than one answer did so.
    fn pressed_here(&self, step: usize) -> usize {
        let Some(st) = self.task.steps.iter().find(|s| s.id == step) else { return 0 };
        let there: Vec<&Step> = self.task.steps.iter().filter(|s| {
            s.came != Came::Not && s.clicks() && s.name() == st.name() && s.point.zip(st.point).is_some_and(|(p, q)| close_by(p, q))
        }).collect();
        if there.iter().any(|s| s.flight != st.flight) { there.len() } else { 0 }
    }

    /// Steps of an answer that are not done because of the one before them.
    pub(super) fn leave_out(&mut self, flight: u64, rest: VecDeque<Queued>, (why, said): Left) {
        self.counter += 1;
        let id = self.counter as usize;
        let list = |f: fn(&Action) -> String, by: &str| rest.iter().map(|q| f(&q.action)).collect::<Vec<_>>().join(by);
        let private = rest.iter().any(|q| q.action.private());
        self.fates.extend(rest.iter().map(|q| (flight, q.call.clone(), q.action.name().to_string(), why.to_string())));
        self.log.ev("left_out", json!({"id": flight, "steps": rest.len(), "user": why != FAILED_BEFORE.0, "why": said}));
        say!("→ {}（未执行，{}）", list(Action::label, "、"), said);
        let text = list(Action::describe, THEN);
        self.task.steps.push(Step { flight, private, acts: rest.into_iter().map(|q| q.action).collect(), ..Step::plain(id, &text, "", Came::Not, why) });
    }

    fn after_step(&mut self, why: Reason) {
        // record-only on the real screen: nothing happened, so looking again only makes sense after new words
        if self.practice {
            self.task.silence_looks = SILENCE_LOOKS;
            self.task.resting = true;
            return;
        }
        self.ask(why);
    }

    /// Cancel everything that was decided so far, keep the task.
    pub(super) fn interrupt(&mut self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.drop_flights(|_| true);
        (self.dirty, self.look, self.held, self.put_off) = (false, None, None, None);
        if let Some(id) = self.marking.take().and_then(|m| m.open) {
            self.ink.post(Cmd::Discard { id });
        }
        // the executor reports back within milliseconds if something was running; the next question is asked then
        if let Some(a) = self.acting.take_if(|a| a.running.is_none()).filter(|a| !a.queue.is_empty()) {
            self.leave_out(a.flight, a.queue, SPOKE);
        }
    }
}
