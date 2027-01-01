//! An answer of the model comes in, piece by piece. Each kind of piece has a function of its own here.

use super::*;

/// What a model has written instead of answering as it should is shown to the user up to this length.
const WRITTEN_SHOWN: usize = 500;

/// One piece of an answer, and how things stood when it came.
struct Piece {
    /// The answer it belongs to.
    id: u64,
    /// The picture that was asked about, and the size in which the model saw it: its points are on that one.
    frame: Arc<Frame>,
    size: (u32, u32),
    /// So long after the question.
    ms: u64,
    /// So much of what the user has said is known to it.
    words: usize,
    /// It was only asked whether the marks are fine.
    looks: bool,
    /// The user has the mouse, or only the marks are in question.
    only_marks: bool,
    /// Nobody else is at work, or this answer has been drawing so far.
    mine: bool,
    /// See `Agent::in_sight`.
    in_sight: bool,
    /// It knows only the beginning of a sentence the user is still speaking.
    half: bool,
}

impl Piece {
    fn on_desktop(&self, p: (i32, i32)) -> (i32, i32) {
        self.frame.to_desktop(p.0, p.1, self.size)
    }
}

/// What an answer has brought, seen from its end.
struct Brought {
    /// So many steps that do something to the computer.
    steps: usize,
    /// Steps, or something for the user to read.
    got_on: bool,
    /// Something of it was carried out.
    did: bool,
    /// It has called no function at all.
    silent: bool,
    /// Names and notes, and nothing else.
    only_jots: bool,
    /// Without a single thing that could be carried out it is no better than none.
    fruitless: bool,
}

impl Agent {
    pub(super) fn on_model(&mut self, id: u64, size: (u32, u32), e: ModelEv) {
        // nobody else is at work, or this answer has been drawing so far
        let mine = self.acting.as_ref().is_none_or(|a| a.flight == id && a.running.is_none() && self.marking.is_some());
        let in_sight = matches!(&e, ModelEv::Call { action, .. } if self.in_sight(id, action, size));
        let Some(f) = self.flights.get_mut(&id) else { return self.too_late(id, e) };
        f.heard_of = Instant::now();
        // it has said that everything is done: what it still notes counts, and nothing else
        let notes = matches!(&e, ModelEv::Call { action, .. } if aside(&action.name()));
        if f.accepted_done && !notes && !matches!(e, ModelEv::End { .. } | ModelEv::Failed(_)) {
            return;
        }
        if !matches!(e, ModelEv::Failed(_) | ModelEv::Alive | ModelEv::Coming) {
            self.unheard = 0;
        }
        if f.between.is_some() {
            return self.on_between(id, size, e);
        }
        if matches!(e, ModelEv::End { .. }) && self.flights.contains_key(&id) {
            self.no_trouble();
        }
        if self.does_it_again(id, &e, size) {
            return;
        }
        let Some(f) = self.flights.get_mut(&id) else { return };
        // the user has the mouse, or only the marks are in question
        let only_marks = self.paused.is_some() || f.looks();
        let (ms, frame) = (f.t0.elapsed().as_millis() as u64, f.basis.frame.clone());
        let (words, looks) = (f.known.heard, f.looks());
        // a note or a name is nothing the user has been waiting for
        if matches!(e, ModelEv::Aim { .. } | ModelEv::Growing { .. }) || matches!(&e, ModelEv::Call { action, .. } if !aside(&action.name())) {
            f.first.get_or_insert(ms);
        }
        // They are still speaking, and it knows only the beginning of the sentence. Nobody waits for an answer to that: all of it is asked about as
        // soon as it is there. An answer that comes of a step or of the screen is about something else, and so is one that can be read already
        let half = self.task.open && matches!(f.why, Reason::Speech | Reason::NewWords | Reason::Meanwhile) && f.known.task == self.task.id
            && !self.task.nothing_new(self.task.since(f.known.heard)) && self.marking.as_ref().is_none_or(|m| m.flight != id || m.only_wiped && m.open.is_none());
        // nor does it begin what cannot be taken back: the user may have thought better of it since
        if f.why == Reason::Agreed && self.acting.is_none() && f.known.task == self.task.id && !self.task.nothing_new(self.task.since(words)) && matches!(e, ModelEv::Aim { .. } | ModelEv::Call { .. }) {
            self.drop_for(overtaken::WORDS, |f| f.why == Reason::Agreed);
            let len = self.task.heard.len();
            // somebody may be reading them already
            if !self.flights.values().any(|f| !f.used && f.known.heard == len) {
                self.ask(Reason::Speech);
            }
            return;
        }
        let p = &Piece { id, frame, size, ms, words, looks, only_marks, mine, in_sight, half };
        match e {
            ModelEv::Growing { action: Action::Reply { .. } } if half => f.got = true,
            ModelEv::Aim { x, y } => self.on_aim(p, (x, y)),
            ModelEv::Ready(then) => self.is_ready(id, then),
            ModelEv::Coming => f.alive = Instant::now(),
            ModelEv::Alive => {}
            ModelEv::Thought(t) => f.thoughts += &t,
            ModelEv::Misread { name, written, call } => self.on_misread(p, &name, &written, call),
            // after a step there is no drawing without a look
            ModelEv::Growing { .. } if f.used => {}
            ModelEv::Growing { action } => {
                f.got = true;
                self.mark(id, action, size, None);
            }
            ModelEv::Call { action, call, target } => {
                if !self.is_sent_back(p, &action, &call, target.as_ref()) {
                    self.on_call(p, action, call, target);
                }
            }
            ModelEv::Said(text) => self.on_only_text(p, &text),
            e @ ModelEv::End { .. } => self.on_end(id, e),
            ModelEv::Failed(err) => self.on_failed(p, &err),
        }
    }

    /// The pointer can set out, for the place is known before the rest is.
    fn on_aim(&mut self, p: &Piece, (x, y): (i32, i32)) {
        let &Piece { id, size, only_marks, mine, .. } = p;
        let Some(f) = self.flights.get_mut(&id) else { return };
        f.got = true;
        if !only_marks && !beside((x, y), size) && mine && self.marking.is_none() && self.claim(id) {
            let a = self.acting.as_ref().expect("claimed");
            let (x, y) = p.on_desktop((x, y));
            let _ = self.jobs.send(Job::Aim { gen_: a.generation, x, y, basis: a.basis.clone() });
        }
    }

    /// The answer counts, and something in it was wrong that the model has to be told.
    fn has_to_hear(&mut self, id: u64) {
        if let Some(f) = self.flights.get_mut(&id) {
            (f.got, f.won, f.misread) = (true, true, true);
        }
    }

    fn on_misread(&mut self, p: &Piece, name: &str, written: &str, call: String) {
        let &Piece { id, ms, .. } = p;
        if let Some(f) = self.flights.get_mut(&id) {
            f.got = true;
        }
        let fields: Vec<_> = fields(written).closed.into_iter().map(|f| f.0).collect();
        self.log.ev("misread", json!({"id": id, "ms": ms, "name": clip(name, 40), "fields": fields}));
        // only the answer that is being carried out is worth correcting
        if self.acting.as_ref().is_none_or(|a| a.flight == id) {
            self.has_to_hear(id);
            self.cannot_read(id, name, written, call);
        }
    }

    /// A step that cannot be done as it stands there, or had better not be, goes back to the model, which hears why. True: that is what happened.
    fn is_sent_back(&mut self, p: &Piece, action: &Action, call: &str, target: Option<&Pressed>) -> bool {
        let &Piece { id, size, ms, .. } = p;
        if p.only_marks {
            return false;
        }
        if let Some(q) = action.beside(size) {
            if let Some(f) = self.flights.get_mut(&id) {
                f.got = true;
            }
            self.log.ev("beside_the_picture", json!({"id": id, "ms": ms, "action": action.name(), "at": [q.0, q.1], "size": [size.0, size.1]}));
            if self.acting.as_ref().is_none_or(|a| a.flight == id) {
                self.has_to_hear(id);
                say!("→ 坐标不在画面内，已退回模型重写");
                self.send_back(id, &action.name(), format!("{BESIDE}: ({}, {}); it is {}x{}", q.0, q.1, size.0, size.1), call.into());
            }
            return true;
        }
        if self.acting.as_ref().is_some_and(|a| a.flight != id || a.closed) {
            return false;
        }
        let at = action.point().map(|q| p.on_desktop(q));
        if let (Some(t), Some((x, y))) = (target.filter(|t| t.gone), at) && !self.task.insists((x, y)) {
            self.has_to_hear(id);
            self.task.not_there.push((x, y));
            self.log.ev("not_there", json!({"id": id, "ms": ms, "action": action.name(), "on": self.log.private(&t.what), "at": [x, y]}));
            say!("→ 放大后没找到要点的目标，已退回模型重新看");
            self.send_back(id, &action.name(), format!("{NOT_THERE} “{}”. Find it on the new screenshot and press it where it is; if you are certain that it is this place, press it again", clip(&t.what, WHAT)), call.into());
            return true;
        }
        let ago = match action {
            Action::Hotkey { keys } if keys.to_lowercase().split('+').any(|k| k.trim().starts_with("enter")) => self.task.too_soon(None),
            a if a.presses() => at.and_then(|at| self.task.too_soon(Some(at))),
            _ => None,
        };
        if let Some(ago) = ago {
            self.has_to_hear(id);
            self.log.ev("too_soon_again", json!({"id": id, "ms": ms, "action": action.name(), "ago": ago.as_millis() as u64}));
            say!("→ 等待画面响应");
            self.send_back(id, &action.name(), format!("{TOO_SOON} {:.1} s ago, and nothing on the screen has changed since. It may well be on its way, and pressing once more would do it twice. Wait for the screen; only if still nothing has come of it after that, press again", ago.as_secs_f64()), call.into());
            return true;
        }
        // a service of the user's own need not keep to what is asked for
        let clicks = matches!(action, Action::Click { .. } | Action::DoubleClick { .. } | Action::RightClick { .. });
        if clicks && target.is_none() && self.cfg.provider.precise && self.task.unnamed < UNNAMED_MOST {
            self.has_to_hear(id);
            self.task.unnamed += 1;
            self.log.ev("unnamed", json!({"id": id, "ms": ms, "action": action.name()}));
            say!("→ 没写明要点的是什么，已退回模型重写");
            self.send_back(id, &action.name(), format!("{UNNAMED} — {}", self.vision.how_to_write(&action.name())), call.into());
            return true;
        }
        false
    }

    /// A function call, or one step of a list, is complete.
    fn on_call(&mut self, p: &Piece, action: Action, call: String, target: Option<Pressed>) {
        let &Piece { id, size, ms, only_marks, .. } = p;
        let Some(f) = self.flights.get_mut(&id) else { return };
        f.got = true;
        if target.is_some() {
            self.task.unnamed = 0;
        }
        let shown = if action.private() { self.log.private_step(&action.describe()) } else { json!(action.describe()) };
        self.log.ev("call", json!({"id": id, "ms": ms, "action": shown, "stay": action.stays(), "small": target.as_ref().map(|t| t.small), "on": target.as_ref().map(|t| self.log.private(&t.what))}));
        if aside(&action.name()) {
            // whoever is at work may name and note things; an answer that comes too late may not
            if self.acting.as_ref().is_none_or(|a| a.flight == id) && !f.looks() {
                f.won = true;
                self.jot(id, call, action, size);
            }
            return;
        }
        if f.used {
            return if self.acting.as_ref().is_some_and(|a| a.flight == id) {
                self.in_a_row(action, call, target, size, only_marks)
            } else {
                // too late: the next question is under way
                self.log.ev("ignored", json!({"id": id, "action": action.name()}))
            };
        }
        self.begins(p, action, call, target);
    }

    /// Nothing of this answer has been carried out so far, except what it may have drawn.
    fn begins(&mut self, p: &Piece, action: Action, call: String, target: Option<Pressed>) {
        let &Piece { id, size, ms, words, looks, only_marks, mine, in_sight, half, .. } = p;
        let (by_task, others, whole) = (self.by_task(), self.among_others(), self.whole());
        let Some(f) = self.flights.get_mut(&id) else { return };
        let newer = !self.task.nothing_new(self.task.since(f.known.heard));
        // when everybody goes on talking there are always newer words; those that are not for us do not keep a task going
        let only_talk = by_task && others && self.task.spoken <= f.known.asked;
        let stale_words = newer && !only_talk;
        match action {
            Action::Wait { on } => {
                if mine && !(f.left_out && matches!(on, WaitFor::Screen | WaitFor::Again(_))) {
                    self.task.look_in = if let WaitFor::Again(ms) = on { Some(Duration::from_millis(ms)) } else { None };
                    f.waits = Some(if self.task.look_in.is_some() { WaitFor::Screen } else { on });
                }
            }
            Action::Done => {
                let going_on = self.task.step || by_task && self.task.finished.is_none();
                if mine && (f.why == Reason::Tidy || f.why == Reason::Review && going_on) {
                    // the marks are fine, and the user goes on with what they show or with what was agreed on
                    f.won = true;
                } else if mine && !stale_words {
                    f.won = true;
                    if !only_marks {
                        // like a click, done settles the race, but there is no step to start
                        (f.used, f.accepted_done) = (true, true);
                        // the mere end of a sentence may have queued another question
                        self.dirty &= newer;
                    }
                    self.voids_the_others(id, !only_marks);
                    // new words, and nothing more to do: they have ended it, and what comes next is not to stand there under its name
                    let ended = self.task.led < words;
                    self.task.led_to(words);
                    self.finish();
                    self.task.was.take_if(|_| ended);
                    self.task.more |= by_task && newer;
                }
            }
            Action::Reply { finished: true, .. } if half => {
                f.won = true;
                self.log.ev("half_a_sentence", json!({"id": id, "ms": ms}));
                self.send_back(id, "reply", HALF.into(), call);
            }
            a if a.is_mark() => {
                // newer words may have changed the question; then the task goes on
                let last = matches!(a, Action::Reply { finished: true, .. });
                if self.mark(id, a, size, Some(call)) {
                    self.led_to(id, words, looks);
                    if last && !stale_words {
                        self.finish();
                        self.task.more |= by_task && newer;
                    }
                }
            }
            a if only_marks || self.marking.is_some() && a.point().is_some() && !in_sight => {
                // not now; or decided without seeing the marks that were just drawn, so it is decided again with them
                self.log.ev("ignored", json!({"id": id, "action": a.name()}));
                f.left_out = !only_marks;
                // and what comes after it relies on it
                if let Some(a) = self.acting.as_mut().filter(|a| a.flight == id) {
                    a.closed = true;
                }
            }
            Action::AskConfirm { what, then } => {
                // a whole sentence that has come since then is to be read first; its full stop alone brings no other question
                let overtaken = newer && whole;
                if mine && self.confirm.is_none() && !overtaken {
                    f.won = true;
                    // as long as nothing has been said or marked that it did not know about
                    let known = self.task.heard.get(f.known.heard..).is_some_and(|n| !n.contains(char::is_alphanumeric)) && f.basis.marks == self.ink.watch.rev();
                    let asked = Some(consent::Asked { t0: f.t0, task: self.task.id, heard: words, steps: 0, basis: f.basis.clone(), size }).filter(|_| known);
                    self.led_to(id, words, looks);
                    self.voids_the_others(id, false);
                    // its end is not waited for, and who is asked something has been talking to us
                    self.was_for_us(id, (self.task.id, words), false, 0.0);
                    if self.has_lapsed(&what) {
                        self.asks_no_more(id, call, &what);
                    } else {
                        self.start_confirm(id, call, what, asked.map(|a| (a, self.marks_there())));
                        self.is_ready(id, then);
                    }
                }
            }
            Action::SwitchDisplay { screen } => {
                if self.goes_to_look(p) {
                    self.switch_display(id, call, screen);
                }
            }
            Action::LookBack { pages } => {
                if self.goes_to_look(p) {
                    self.look_back(id, call, pages);
                }
            }
            Action::PastDays { from, to } => {
                if self.goes_to_look(p) {
                    self.past_days(id, call, from, to);
                }
            }
            Action::LookCloser { parts } => {
                if self.goes_to_look(p) {
                    self.look_closer(id, call, parts);
                    self.ask(Reason::LookCloser);
                }
            }
            a => {
                if self.claim(id) && self.acting.as_ref().is_some_and(|a| !a.closed) {
                    self.marking = None;
                    self.led_to(id, words, looks);
                    self.begin(a.with_points(|q| p.on_desktop(q)), call, target, false);
                }
            }
        }
    }

    /// The program itself is to show the model something: that is all this answer comes to.
    fn goes_to_look(&mut self, p: &Piece) -> bool {
        let does = self.claim(p.id);
        if does {
            (self.acting, self.marking) = (None, None);
            self.led_to(p.id, p.words, p.looks);
        }
        does
    }

    /// It has written something and called no function.
    fn on_only_text(&mut self, p: &Piece, text: &str) {
        let &Piece { id, size, ms, only_marks, .. } = p;
        self.log.ev("only_text", json!({"id": id, "ms": ms, "text": self.log.private(text)}));
        if only_marks || self.acting.as_ref().is_some_and(|a| a.flight != id) {
            return;
        }
        let (lines, by_task) = (self.vision.case.lines, self.by_task());
        let Some(f) = self.flights.get_mut(&id) else { return };
        if by_task && f.why.listens() && (f.known.rested || !lines || self.task.finished.is_some()) {
            // it only listens, and has nothing to do
            (f.spoke, f.waits) = (true, Some(WaitFor::User));
            return;
        }
        // It is told once how to answer. If it goes on like that, what it writes is what it has to say
        if self.task.wrote || lines && self.task.nudged > 0 || self.writes && !self.task.dealt_with() {
            f.spoke = true;
            (self.writes, self.task.wrote) = (true, false);
            let action = Action::Reply { near: None, look: Look::default(), stay: Stay::Long, text: clip(text.trim(), WRITTEN_SHOWN), finished: true };
            return self.on_model(id, size, ModelEv::Call { action, call: String::new(), target: None });
        }
        self.task.wrote = true;
    }

    fn on_end(&mut self, id: u64, e: ModelEv) {
        let ModelEv::End { ms, usage, usd, tier, calls, tokens, place } = e else { return };
        let names: Vec<_> = calls.iter().map(|c| c.1.as_str()).collect();
        let thoughts = self.flights.get(&id).map_or("", |f| f.thoughts.as_str());
        self.log.ev("answered", json!({"id": id, "ms": ms, "usage": usage, "usd": usd, "tier": tier, "calls": names, "tokens": tokens, "thoughts": self.log.thoughts(thoughts)}));
        let Some(b) = self.brought(id, &names) else { return };
        let Some(f) = self.flights.remove(&id) else { return };
        // after the end it was asked about these words, and there was nothing to do
        let t = &self.task;
        let read = f.known.task == t.id && t.finished.is_some_and(|t| f.known.asked > t) && f.known.heard > t.vain.1;
        // it waits for the rest of a sentence that is there by now
        let over = f.known.open && !self.task.open || self.whole() && self.task.whole && !f.known.whole;
        let half = over && f.waits == Some(WaitFor::User);
        let short = !f.looks() && self.stops_short(&f.known, f.waits);
        let waits = f.waits.filter(|_| !half);
        let all = waits == Some(WaitFor::User) && !f.known.open && f.known.heard == self.task.heard.len();
        if all && (self.open_mic() || self.presses_on()) {
            // it knew that these were all the words, so the silence after them says nothing new
            self.task.silence_looks = SILENCE_LOOKS;
        }
        if !f.known.open && f.known.task == self.task.id && !b.silent && !b.only_jots && !b.fruitless {
            self.task.read = self.task.read.max(f.known.heard);
        }
        if f.abort.is_none() {
            self.line_failures = 0;
        }
        if f.won || self.one_lane() {
            self.adopt(id, f.known.clone(), place, calls, tokens);
        }
        if !f.used && waits == Some(WaitFor::Screen) && matches!(f.why, Reason::NextStep | Reason::Screen)
            && let Some(ms) = self.laps.after_a_step(f.basis.frame.at.max(f.known.asked))
        {
            // the picture was taken too early, and the model says so
            self.log.ev("too_early", json!({"id": id, "asked": f.why.name(), "after_step_ms": ms}));
            self.snaps.keep(&self.log, id, "early", [("asked", Some(f.basis.frame.clone())), ("now", self.store.latest())]);
        }
        self.account(&f, usd);
        let acts = b.got_on || b.steps > 0 || b.did || self.acting.as_ref().is_some_and(|a| a.flight == id);
        // whoever has something done was talking to us, also if it was done before the end of the sentence
        if !f.looks() && !b.only_jots && !b.fruitless && (acts || !f.known.open && (read || f.waits == Some(WaitFor::User))) {
            self.was_for_us(id, (f.known.task, f.known.heard), !acts, usd);
        }
        self.flight_over(id, f.why, waits, Some(&f.basis.frame));
        if let Some((_, why)) = self.held.take() {
            self.ask(why);
        } else if short && self.acting.is_none() && self.flights.is_empty() {
            self.task.pressed = self.task.heard.len();
            self.log.ev("stops_short", json!({"id": id}));
            self.ask(Reason::StopsShort);
        } else if (b.only_jots || half) && self.acting.is_none() && self.flights.is_empty() {
            // the name comes first, the step with the next answer
            self.ask(Reason::NextStep);
        } else if (f.misread || b.fruitless) && !f.looks() && self.acting.is_none() && self.look.is_none() && (self.task.finished.is_none() || self.stands_by()) && self.flights.is_empty() {
            if !(self.vision.case.lines && b.silent) {
                self.once_more(Reason::NextStep, "模型多次返回无效步骤", None);
            } else if self.paused.is_none() {
                self.nudge("nothing in the answer");
            }
        }
    }

    /// What an answer that called these functions has brought, and what the task is to know of it.
    fn brought(&mut self, id: u64, names: &[&str]) -> Option<Brought> {
        let (lines, by_task) = (self.vision.case.lines, self.by_task());
        let f = self.flights.get_mut(&id)?;
        let steps = names.iter().filter(|c| !draws(c) && !ends_the_answer(c) && !aside(c) && **c != "pause").count();
        if steps > 0 {
            self.rows.push(steps);
        }
        let got_on = names.iter().any(|c| !aside(c) && !ends_the_answer(c) && *c != "pause");
        if lines && names.is_empty() && by_task && (f.known.rested || self.task.finished.is_some()) && f.why.listens() {
            // nothing is said to what it has only listened to
            (f.spoke, f.waits) = (true, Some(WaitFor::User));
        }
        // an answer without a single thing that could be carried out is no better than none
        let did = self.task.steps.iter().any(|s| s.flight == id && !s.call.is_empty());
        let fruitless = !did && (f.misread || names.is_empty() && (self.vision.lenient() || lines) && !f.spoke);
        self.task.wrote &= names.is_empty();
        // where steps are lines of text nobody makes it call a function, and it is told so after an answer with nothing in it, too
        self.task.wrote |= lines && fruitless && names.is_empty() && !f.looks();
        if got_on {
            self.task.nudged = 0;
        }
        self.task.trouble = if fruitless { self.task.trouble + 1 } else { 0 };
        let only_jots = !names.is_empty() && names.iter().all(|c| aside(c));
        // whoever listens while a task is going on has nothing to do with every word
        let listened = by_task && f.why.listens();
        if steps > 0 || !listened {
            self.task.only_looked = if steps > 0 { 0 } else { self.task.only_looked + 1 };
        }
        Some(Brought { steps, got_on, did, silent: names.is_empty(), only_jots, fruitless })
    }

    fn on_failed(&mut self, p: &Piece, err: &str) {
        let &Piece { id, ms, .. } = p;
        self.log.ev("ask_failed", json!({"id": id, "ms": ms, "error": err}));
        say!("模型请求失败：{err}");
        let Some(f) = self.flights.remove(&id) else { return };
        let (why, looks, lined, done) = (f.why, f.looks(), f.abort.is_none(), f.accepted_done);
        drop(f);
        if lined {
            self.line_failed();
        }
        if looks && self.marking.as_ref().is_none_or(|m| m.flight != id) {
            return; // marks can do without a second look
        }
        let known = Trouble::of(err, self.cfg.provider.api);
        if !done {
            self.task.trouble = if known.is_some_and(Trouble::lasts) { RETRIES } else { self.task.trouble } + 1;
            // others are still on their way, but the user has watched nothing happen for long enough to be told
            if let Some(x @ Trouble::Quiet(_)) = known && self.acting.is_none() && !self.flights.values().any(|f| f.got) {
                self.trouble(x);
            }
        }
        // done leaves no step in the log, and a lost usage report must not repeat it
        let acted = done || self.task.steps.iter().any(|s| s.flight == id);
        self.flight_over(id, why, None, None);
        if let Some((_, why)) = self.held.take() {
            self.ask(why);
        } else if !acted && !looks && self.flights.values().all(|f| f.accepted_done) {
            // an earlier answer that is only coming to its end does not take the place of the new question
            self.once_more(Reason::Retry, "无法连接模型", known);
        }
    }

    /// The first answer that wants to do something wins; answers to older questions are dropped.
    pub(super) fn claim(&mut self, id: u64) -> bool {
        if let Some(a) = &self.acting {
            return a.flight == id && a.running.is_none() && a.idle.is_none();
        }
        let Some(f) = self.flights.get_mut(&id).filter(|f| !f.used) else { return false };
        f.won = true;
        let (basis, ms, heard, agreed) = (f.basis.clone(), f.t0.elapsed().as_millis() as u64, f.known.heard, f.why == Reason::Agreed);
        let left: Vec<_> = self.flights.iter().filter(|&(&k, _)| k != id).map(|(k, f)| f.so_far(*k, &self.log)).collect();
        if !left.is_empty() {
            self.log.ev("won", json!({"id": id, "ms": ms, "left": left}));
        }
        let others: Vec<_> = self.flights.extract_if(.., |k, _| *k != id).collect();
        others.iter().for_each(|(k, f)| self.see_out(*k, f, "another came first"));
        // whatever is given up is given up with a new number, so what is held down for the next answer stays down
        let generation = self.generation.load(Ordering::Relaxed);
        self.dirty = false;
        let (seen, front) = (basis.clone(), basis.foreground);
        self.acting = Some(Acting { flight: id, generation, basis, running: None, seen, heard, agreed, front, queue: VecDeque::new(), closed: false, idle: None, pressed: vec![], insist: false, wiped: vec![] });
        true
    }

    /// A name for the user or a note for later: neither done to the computer nor drawn.
    /// `size`: of the picture its points are on.
    pub(super) fn jot(&mut self, flight: u64, call: String, a: Action, size: (u32, u32)) {
        self.counter += 1;
        let (id, label) = (self.counter as usize, a.label());
        say!("◆ {label}");
        let (came, result) = match &a {
            Action::Task { name, lasting } => {
                // out of sight for something small in between, it is still agreed on
                if let Some(n) = name {
                    if self.after_the_end(flight) {
                        self.goes_on_as(n);
                    }
                    self.task.lasting = *lasting;
                    self.task.called = name.clone();
                }
                self.name = name.as_ref().map(|n| clip(n.trim(), 16)).filter(|n| !n.is_empty());
                self.task.resting = false;
                (Came::Done, if name.is_some() { "shown at the top of the screen" } else { "taken away" })
            }
            Action::Watch { part: [x, y, a, b] } => {
                let Some(f) = self.flights.get(&flight).filter(|_| self.vision.case.film) else {
                    (self.task.engaged, self.task.touched) = (true, Instant::now());
                    return;
                };
                let on = |x, y| f.basis.frame.to_desktop(x, y, size);
                self.filmed = Some(Filmed { flight, part: [on(*x, *y), on(*a, *b)], seen: f.known.asked });
                // a pause may be under way already
                self.announce();
                // what came of it is known with the next picture, see `film_shown`
                (Came::Done, "done, it comes with the next screenshot")
            }
            Action::Remember => self.a_wish(),
            _ => (Came::Done, "kept"),
        };
        let words = if let Action::TakeNote { text } = &a { Some(text.clone()) } else { None };
        self.task.steps.push(Step { flight, call, private: true, mark: true, words, ..Step::plain(id, &a.describe(), &label, came, result) });
        (self.task.engaged, self.task.touched) = (true, Instant::now());
        if let Some(heard) = self.flights.get(&flight).map(|f| f.known.heard).filter(|_| a.name() != WATCH) {
            self.taken_up(heard);
        }
    }

    /// An answer to these words has led to something. `looks`: it was only about the marks.
    pub(super) fn led_to(&mut self, id: u64, words: usize, looks: bool) {
        self.task.led_to(words);
        if !looks {
            if self.after_the_end(id) {
                self.goes_on();
            }
            self.taken_up(words);
        }
    }

    /// Whoever writes the instructions for this model wants it to be asked again before it leaves the user without an answer.
    fn presses_on(&self) -> bool {
        !self.vision.prompts.note("stops_short", &[]).trim().is_empty()
    }

    /// An answer that knew all the words wants to wait for the user, but they have said what they want, it is not done, and nothing was said
    /// to them. They would sit before a screen on which nothing happens. So it is asked again, once for these words, and then its word counts.
    /// Not if the user has called it off; and where others may be talking as well, not about words of which nothing has come.
    fn stops_short(&self, known: &Known, waits: Option<WaitFor>) -> bool {
        let t = &self.task;
        let all = waits == Some(WaitFor::User) && known.task == t.id && t.nothing_new(t.since(known.heard)) && !known.open && !self.speaking();
        let free = t.finished.is_none() && !t.lasting && !t.step && self.paused.is_none() && self.confirm.is_none();
        all && free && !t.nothing_new(t.since(t.pressed)) && (self.whole() || t.dealt_with()) && !t.answered() && !phrases::calls_off(&t.heard) && self.presses_on()
    }

    /// A step the program cannot read. The model is told what it wrote and how that is written; what came before stays done.
    fn cannot_read(&mut self, flight: u64, name: &str, written: &str, call: String) {
        let how = self.vision.how_to_write(name);
        say!("→ 无效步骤{}，已退回模型重写", if name.is_empty() || name == ACT { String::new() } else { format!(" {name}") });
        self.send_back(flight, name, format!("{UNREAD}: {} — {how}", clip(written, UNREAD_SHOWN)), call);
    }

    /// This step cannot be done as it is written. The model hears why, and what came after it is left.
    fn send_back(&mut self, flight: u64, name: &str, result: String, call: String) {
        self.counter += 1;
        // the call is left out here, for its result comes from `fates`
        self.task.steps.push(Step { flight, private: true, mark: true, ..Step::plain(self.counter as usize, &format!("{name}(?)"), "", Came::Not, &result) });
        self.fates.push((flight, call, name.into(), result));
        // a mark that cannot be drawn stands in nobody's way, but after anything else the next step would come too early
        if draws(name) {
            return;
        }
        if let Some(a) = self.acting.as_mut() {
            a.closed = true;
            if a.idle.is_some() {
                self.go_on_in_the_row();
            } else {
                self.announce();
            }
        }
    }

    /// What this answer took, and at the end of a task what all of them did.
    pub(super) fn account(&mut self, f: &Flight, usd: f64) {
        let name = &self.cfg.provider.name;
        let first = f.first.filter(|_| f.won).map_or(String::new(), |ms| format!("首个动作 {:.1} 秒，", ms as f64 / 1000.0));
        say!("  {name}：{first}共 {:.1} 秒，${usd:.4}", f.t0.elapsed().as_secs_f64());
        let t = &mut self.task;
        if f.known.task != t.id {
            return;
        }
        t.answers += 1;
        if let (Some(end), Some((begun, spent)), false) = (t.finished, t.begun, t.told) {
            t.told = true;
            say!("  任务共 {:.1} 秒，{} 次看图请求，${:.4}", (end - begun).as_secs_f64(), t.answers, self.ledger.model() - spent);
        }
    }

    /// `seen`: the picture this answer goes by.
    pub(super) fn flight_over(&mut self, id: u64, why: Reason, waits: Option<WaitFor>, seen: Option<&Arc<Frame>>) {
        if let Some(a) = &self.acting {
            if a.flight == id && a.idle.is_some() {
                self.row_over();
            } else if a.flight == id && a.running.is_none() {
                match self.marking.take() {
                    Some(m) => self.marks_over(m, waits, seen),
                    // the pointer was already moving, but the click never came
                    None => self.interrupt(),
                }
            } else {
                // the step being done may be a pause, and it goes by the screen if nothing comes after it
                self.announce();
                if self.dirty && self.may_ask_between(Reason::Between) {
                    self.ask(Reason::Between);
                }
            }
            return;
        }
        if waits == Some(WaitFor::Screen) && self.flights.is_empty() && !self.dirty {
            self.wait_for_screen(why, seen);
        } else if self.dirty {
            self.ask(Reason::NewWords);
        } else if matches!(waits, Some(WaitFor::User | WaitFor::Step)) && self.flights.values().all(|f| f.used) {
            (self.task.resting, self.task.step) = (true, waits == Some(WaitFor::Step));
        }
    }

    /// The model wants to see earlier screens again.
    fn look_back(&mut self, flight: u64, call: String, pages: Vec<i32>) {
        self.counter += 1;
        let id = self.counter as usize;
        let text = Action::LookBack { pages: pages.clone() }.describe();
        let talk = self.flights.get(&flight).filter(|f| f.abort.is_none());
        let shown = |p: &i32| self.task.back.iter().any(|b| b.0 == *p) || talk.is_some_and(|f| f.known.back.contains(p));
        let found: Vec<_> = pages.iter().filter_map(|&p| Some((p, self.pages.get(p)?))).take(BACK_MOST).collect();
        let missing: Vec<_> = pages.iter().filter(|p| !found.iter().any(|f| f.0 == **p)).map(|p| p.to_string()).collect();
        let mut result = match () {
            _ if found.is_empty() => "failed: there is no such earlier screen".to_string(),
            _ if found.iter().all(|f| shown(&f.0)) => "it is shown already".into(),
            _ if talk.is_some() => "done, shown together with the next screenshot".into(),
            _ => format!("done, shown together with the next {BACK_FOR} screenshots"),
        };
        if !found.is_empty() && !missing.is_empty() {
            result += &format!("; not shown: {}", missing.join(", "));
        }
        self.log.ev("look_back", json!({"pages": pages, "found": found.len()}));
        say!("→ 查看之前的画面（{} 张）", found.len());
        let came = if found.is_empty() { Came::Not } else { Came::Done };
        self.task.steps.push(Step { flight, call, mark: true, ..Step::plain(id, &text, "", came, &result) });
        if !found.is_empty() {
            (self.task.back, self.task.back_for) = (found, BACK_FOR);
        }
        self.task.touched = Instant::now();
        self.ask(Reason::LookedBack);
    }

    /// The model wants to read something it cannot make out.
    pub(super) fn look_closer(&mut self, flight: u64, call: String, parts: Vec<[i32; 4]>) {
        self.counter += 1;
        let (id, a) = (self.counter as usize, Action::LookCloser { parts: parts.clone() });
        let sharp = self.flights.get(&flight).is_some_and(|f| f.known.sharp);
        let result = match () {
            _ if self.vision.case.parts => "done, what you wanted to see comes enlarged with the next screenshot",
            _ if sharp => "the last screenshot was sharp already, there is no sharper one",
            _ => "done, the next screenshot is sharp",
        };
        self.log.ev("look_closer", json!({"id": flight, "sharp_already": sharp, "parts": parts}));
        say!("→ {}", a.label());
        self.task.steps.push(Step { flight, call, mark: true, ..Step::plain(id, &a.describe(), "", Came::Done, result) });
        if self.vision.case.parts && !parts.is_empty() {
            self.closer = Some((flight, parts));
        } else {
            // the answer that has seen a sharp one is still to be counted
            self.sharp = 1 + self.cfg.model.stay_large;
        }
        (self.task.engaged, self.task.touched) = (true, Instant::now());
    }

    fn switch_display(&mut self, flight: u64, call: String, screen: i32) {
        self.counter += 1;
        let id = self.counter as usize;
        let i = (screen - 1).max(0) as usize;
        let text = format!("switch_display({screen})");
        if screen < 1 || !self.view.switch(i) {
            self.task.steps.push(Step { flight, call, ..Step::plain(id, &text, "", Came::Not, &format!("failed: there is no screen {screen}")) });
            return self.ask(Reason::NoSuchScreen);
        }
        self.task.resting = false;
        self.task.steps.push(Step { flight, call, ..Step::plain(id, &text, "", Came::Done, "done, the screenshot shows it now") });
        self.log.ev("display_wanted", json!({"screen": screen}));
        if self.display == i {
            return self.ask(Reason::Switched);
        }
        self.switching = Some(i);
        if let Some(s) = &self.opts.sim {
            s.refresh();
        }
    }
}
