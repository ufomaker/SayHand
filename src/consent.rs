//! The user has the last word: the question for a yes and what comes of it, the keys that stop or confirm, and the user's own hand on the mouse.
use super::*;

/// So long after something short that is no yes, it is no beginning of one either.
const NO_YES: Duration = Duration::from_millis(900);
/// Whoever is answering when the time is over is heard out, but not for longer than this.
const HEARD_OUT: Duration = Duration::from_secs(30);
/// After so many questions that nobody has answered in one go, there is nobody there.
const LAPSES: usize = 3;
/// The question before a risky step, on the screen.
const QUESTION: &str = "confirm";

/// What the question for a yes was decided on.
#[derive(Clone)]
pub(super) struct Asked {
    pub t0: Instant,
    pub task: u64,
    pub heard: usize,
    pub steps: usize,
    pub basis: Basis,
    pub size: (u32, u32),
}

impl Agent {
    pub(super) fn marks_there(&self) -> Vec<String> {
        self.ink.watch.seen().marks.into_iter().map(|m| m.id).filter(|id| id != QUESTION).collect()
    }

    /// The rest of the answer that asks for a yes: what is to be done then.
    pub(super) fn is_ready(&mut self, flight: u64, then: Vec<Action>) {
        if let Some(c) = self.confirm.as_mut().filter(|c| c.flight == flight && !then.is_empty()) {
            self.log.ev("ready_for_a_yes", json!({"id": flight, "steps": then.len(), "counts": c.asked.is_some()}));
            c.then = then;
        }
    }

    pub(super) fn start_confirm(&mut self, id: u64, call: String, what: String, asked: Option<(Asked, Vec<String>)>) {
        self.interrupt();
        self.counter += 1;
        let step = self.counter as usize;
        let (say, or) = self.how_to_answer();
        say!("需要确认：{what}\n  {say}“确认”{or}或按 {} 执行，{say}“不要”{or}取消", keys::pretty(&self.cfg.hotkeys.confirm));
        self.log.ev("confirm_asked", json!({"what": self.log.private(&what)}));
        self.task.steps.push(Step { flight: id, call, private: true, ..Step::plain(step, &format!("ask_confirm({what:?})"), "", Came::Other, "waiting for the user") });
        self.confirm = Some(Confirm { what: what.clone(), step, since: Instant::now(), heard: self.task.heard.len(), flight: id, asked, then: vec![] });
        self.task.utterance.clear();
        self.task.phrase_checked = true;
        // beside the ball there are buttons for it
        if let Some(f) = self.store.latest().filter(|_| !ui::has_front()) {
            let scale = self.view.scale(f.display);
            let (x, y, look) = (f.x as f32, f.y as f32, Look::default());
            let text = format!("需要确认：{what}\n{say}“确认”执行，{say}“不要”取消");
            let place = Place { bounds: [x, y, x + f.w as f32, y + f.h as f32], scale };
            let shape = Shape::Text(self.free_place(&f, &look, scale));
            self.ink.post(Cmd::Put { id: QUESTION.into(), shape, text, more: false, look, stay: Stay::Keep, answer: true, with: None, place });
        }
        if self.opts.execute {
            #[cfg(windows)]
            let _ = unsafe { windows::Win32::System::Diagnostics::Debug::MessageBeep(windows::Win32::UI::WindowsAndMessaging::MB_ICONASTERISK) };
        }
    }

    /// They were asked for this before and let the time go by, and have not said anything since.
    pub(super) fn has_lapsed(&self, what: &str) -> bool {
        let (heard, all) = &self.task.lapsed;
        *heard == self.task.heard.len() && (all.len() >= LAPSES || all.iter().any(|w| w == what))
    }

    pub(super) fn asks_no_more(&mut self, id: u64, call: String, what: &str) {
        self.interrupt();
        self.counter += 1;
        let step = self.counter as usize;
        self.log.ev("confirm_not_again", json!({"what": self.log.private(what)}));
        self.task.steps.push(Step { flight: id, call, private: true, ..Step::plain(step, &format!("ask_confirm({what:?})"), "", Came::Other, NOT_AGAIN) });
        self.rest();
    }

    /// Nobody has said yes in time, and that is a no. The model hears of it and says how to go on.
    pub(super) fn waits_no_longer_for_a_yes(&mut self, quiet: Duration) {
        let Some(c) = &self.confirm else { return };
        let (waited, what) = (c.since.elapsed(), c.what.clone());
        let answers = quiet < NO_YES || self.listening() || crate::type_box::has_keys();
        if waited < ui::TO_CONFIRM || answers && waited < HEARD_OUT {
            return;
        }
        let heard = self.task.heard.len();
        if self.task.lapsed.0 != heard {
            self.task.lapsed = (heard, vec![]);
        }
        self.task.lapsed.1.push(what);
        self.answer(false, NOT_IN_TIME);
        self.ask(Reason::NextStep);
    }

    /// The question is answered or dropped, so it goes from the screen too.
    pub(super) fn take_question(&mut self) -> Option<Confirm> {
        let c = self.confirm.take()?;
        self.ink.run(Cmd::Discard { id: QUESTION.into() });
        Some(c)
    }

    pub(super) fn answer(&mut self, yes: bool, words: &str) {
        let Some(c) = self.take_question() else { return };
        // nothing but the yes has come since, and what is marked on the screen is what was marked there then
        let only_yes = self.task.heard.get(c.heard..).is_some_and(|n| !n.contains(char::is_alphanumeric) || phrases::is_confirm(n));
        let then = c.then;
        let ready = c.asked.filter(|r| yes && only_yes && !then.is_empty() && r.0.task == self.task.id && r.1 == self.marks_there());
        if let Some(s) = self.task.steps.iter_mut().find(|s| s.id == c.step) {
            s.result = if ready.is_some() { BEGUN } else { words }.into();
        }
        self.log.ev("confirm_answer", json!({"yes": yes, "ms": c.since.elapsed().as_millis() as u64}));
        say!("{}", if yes { "已确认" } else { "已取消" });
        self.task.touched = Instant::now();
        if let Some((mut a, _)) = ready {
            // the question itself was one more mark that came and went
            (a.heard, a.steps, a.basis.marks) = (self.task.heard.len(), self.task.steps.len(), self.ink.watch.rev());
            self.as_an_answer(&a, then);
        } else if yes {
            self.ask(Reason::Agreed);
        }
    }

    /// What was written down for a yes is done now, as if the model had just answered with it.
    fn as_an_answer(&mut self, a: &Asked, steps: Vec<Action>) {
        let id = self.next_id();
        let t = &self.task;
        let known = Known { task: t.id, heard: a.heard, steps: a.steps, frame: a.basis.frame.clone(), sharp: true, page: 0, back: vec![], open: t.open, whole: t.whole, awaits: false, rested: self.task.resting, clearing: false, base: None, preferences: self.preferences(), asked: a.t0 };
        let mut f = Flight::new(Reason::Agreed, a.basis.clone(), known, None);
        f.t0 = a.t0;
        self.task.knew.insert(id, a.heard);
        self.flights.insert(id, f);
        for s in steps {
            self.on_model(id, a.size, ModelEv::Call { action: s, call: String::new(), target: None });
        }
        if self.flights.remove(&id).is_some() {
            self.flight_over(id, Reason::Agreed, None, None);
        }
    }

    /// Somebody has said something while the question is on the screen, and has fallen silent. Only a clear yes is an answer to it: all else is for the
    /// model to understand, and until then nothing is done. False: that is not settled yet.
    pub(super) fn answers_it(&mut self, quiet: Duration) -> bool {
        // "确认" may still become "确认一下再发", and what is done now cannot be taken back
        let all = !self.word_by_word() || self.written;
        if phrases::is_confirm(&self.task.utterance) {
            if all {
                self.task.phrase_checked = true;
                self.answer(true, CONFIRMED);
            }
            return all;
        }
        // whoever begins with 嗯 may be about to say yes
        if !all || quiet < NO_YES || !self.task.utterance.contains(char::is_alphanumeric) {
            return false;
        }
        self.task.phrase_checked = true;
        self.answer(false, SOMETHING_ELSE);
        self.ask(Reason::Speech);
        true
    }

    pub(super) fn on_guard(&mut self, g: GuardEv) {
        match g {
            GuardEv::Toggle if self.quiet => self.on_guard(GuardEv::Session(true)),
            GuardEv::Toggle => match self.session {
                Some(_) => {
                    self.off = true;
                    self.close_session(HOTKEY)
                }
                None if self.reopen.take().is_some() => {
                    self.off = true;
                    self.stop_task(HOTKEY);
                    say!("○ 停止重连");
                }
                None => self.open_session(),
            },
            GuardEv::Miss { missing, extra } => {
                self.log.ev("hotkey_miss", json!({"missing": keys::modifier_names(missing), "extra": keys::modifier_names(extra)}));
                let n = keys::modifier_names(if missing != 0 { missing } else { extra });
                let what = if missing != 0 { "未按下" } else { "多余" };
                say!("快捷键不完整：{n} {what}，应为 {}", keys::pretty(&self.cfg.hotkeys.toggle));
            }
            GuardEv::Talk(down) => self.on_talk(down),
            GuardEv::NoTalk => self.on_no_talk(),
            GuardEv::Confirm => self.answer(true, CONFIRMED),
            GuardEv::Refuse => {
                self.answer(false, "the user refused");
                self.is_over();
            }
            GuardEv::Session(true) => {
                // what was typed goes on
                if std::mem::take(&mut self.quiet) {
                    self.session = None;
                }
                self.task.whole = self.whole();
                if self.session.is_none() {
                    self.reopen = None;
                    self.open_session();
                }
            }
            GuardEv::Session(false) => {
                self.off = true;
                if self.reopen.take().is_some() {
                    self.stop_task(HOTKEY);
                }
                self.close_session(HOTKEY);
            }
            // whoever types needs the keyboard for that, so the work waits
            GuardEv::Front(Press::Ball) => self.takes_over(None),
            GuardEv::Front(Press::Mic) => self.open_by_hand(),
            GuardEv::Front(_) => {}
            GuardEv::Again => self.try_again(),
            GuardEv::Stop => {
                self.talks.clear();
                self.stop_task(HOTKEY_STOP);
                self.ink.post(Cmd::Erase { which: annotate::Which::All });
                self.deaf_until = Instant::now() + DEAF;
                say!("■ 已停止");
            }
            GuardEv::Halt => {
                self.talks.clear();
                self.stop_task(PRESSED_STOP);
                // the end of a sentence that was still on its way does not start anything again
                self.deaf_until = Instant::now() + DEAF;
                say!("■ 已停止");
            }
            GuardEv::Takeover(touch, at) => self.takes_over(Some((touch, at))),
            GuardEv::Close(id) => self.on_close(id),
        }
    }

    /// The user does something themselves. `did`: what; None if they want to write to us, which needs the keyboard as well.
    fn takes_over(&mut self, did: Option<Touched>) {
        let touch = did.map_or(Touch::Key, |d| d.0);
        self.touch = Instant::now();
        // reading along with the wheel is nothing
        if did.is_some_and(|d| d.0 != Touch::Wheel) {
            (self.own_hand, self.at_rest) = (Some(self.touch), false);
        }
        let going = !self.task.steps.is_empty() && self.task.finished.is_none() && !self.task.resting;
        // before the first step there is nothing to stop: the user may click where the command is meant to go
        let busy = self.acting.is_some() && self.marking.is_none() || going;
        if busy && self.paused.is_none() && self.confirm.is_none() {
            // the executor stops; drawing and writing may go on, as they are in nobody's way
            self.generation.fetch_add(1, Ordering::Relaxed);
            self.acting.take_if(|a| a.running.is_none() && self.marking.is_none());
            self.drop_flights(|f| f.used);
            self.dirty = false;
            self.paused = Some((Instant::now(), self.task.heard.len()));
            self.task.taken += 1;
            self.counter += 1;
            let id = self.counter as usize;
            let what = if did.is_some() { "the user took over mouse and keyboard" } else { "the user opened the box to write to you" };
            self.task.steps.push(Step { theirs: Some(vec![]), ..Step::plain(id, what, "", Came::Other, "the screen may be different now") });
            self.log.ev("takeover", json!({"what": format!("{touch:?}"), "at": did.and_then(|d| d.1)}));
            let how = if matches!(self.hearing, Hearing::Held(_)) { format!("{}继续", self.how_to_talk()) } else { "说话继续".into() };
            let alone = self.goes_on_after().map_or(String::new(), |d| format!("停手 {} 秒后接着做，或", d.as_secs_f64()));
            say!("‖ 已暂停（{touch}），{alone}{how}");
        }
        if self.paused.is_some() && let Some(d) = did && let Some(s) = self.task.steps.iter_mut().rfind(|s| s.theirs.is_some()) {
            s.also(d);
        }
        self.on_user_touch(touch);
    }
}
