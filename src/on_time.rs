//! What happens because time goes by. Forty milliseconds after the last look everything is looked at again.
use super::*;

/// Where the model has said how soon it wants to look again, that counts. But nothing has been done meanwhile, so the longer it has been waiting the
/// further apart the looks are: never closer than this part of the time that has passed. That makes about 35 in the first minute at the very
/// most, and as many again in the nine after it, however long a film or a wallpaper goes on.
const LOOKS_APART: u32 = 15;
/// Whether it stands still is looked up this often.
const PEEK: Duration = Duration::from_millis(200);
/// A question that follows from an answer waits so long for the last bytes of it, to go on from there.
const TAIL_WAIT: Duration = Duration::from_millis(200);
/// When nothing is going on, the conversation is shortened earlier than it has to be: from this share of its limit.
const REST_SHARE: f64 = 0.7;
const REST_FOR: Duration = Duration::from_secs(5);

/// Whether nothing is going on, as it was found when the task might have ended.
#[derive(Clone, Copy)]
struct Lull {
    /// The model waits for the screen.
    waiting: bool,
    /// Nobody is at work, nothing is being asked, and the user is not speaking.
    calm: bool,
    /// Nor does a question wait for the user's yes.
    free: bool,
}

impl Agent {
    /// The newest picture shows another display than before.
    fn on_display(&mut self, to: usize) {
        let from = std::mem::replace(&mut self.display, to);
        let chosen = self.switching.take() == Some(to);
        let name = displays::name_zh(&self.view.displays(), to);
        self.log.ev("display", json!({"from": from + 1, "to": to + 1, "by": if chosen { "model" } else { "front window" }}));
        say!("↔ {name}{}", if chosen { "" } else { "（跟随前台窗口）" });
        // what was decided on a picture of the other display no longer fits
        self.drop_flights(|f| f.basis.frame.display != to);
        if self.acting.as_ref().is_some_and(|a| a.running.is_none()) {
            self.interrupt();
        }
        if !chosen && !self.task.steps.is_empty() {
            self.counter += 1;
            let id = self.counter as usize;
            self.task.steps.push(Step::plain(id, &format!("the view moved to screen {}", to + 1), "", Came::Other, "the window in front is there"));
        }
        let going = self.task.engaged && self.task.finished.is_none() && !self.task.resting;
        if self.acting.is_none() && (going || chosen) {
            self.ask(Reason::Display);
        }
    }

    fn on_capture(&mut self, n: capture::News) {
        match n {
            capture::News::Slow => self.log.ev("capture", json!({"way": "gdi"})),
            capture::News::Nothing(why) => {
                self.log.ev("capture", json!({"way": null, "why": why}));
                ui::note(ui::t("截不到屏幕，暂时没法操作", "The screen can’t be captured, so nothing can be done"));
            }
        }
    }

    /// It has turned out whether the fast tier can be had. The settings show it.
    fn on_fast(&mut self, why: Option<fast::Why>, said: &str) {
        let (plan, p, said) = (self.vision.auth.plan().is_some(), &self.cfg.provider, self.vision.auth.redact(said));
        self.log.ev("fast", json!({"off": why, "said": said}));
        match why {
            Some(fast::Why::Refused) => say!("{}拒绝了“快速”，改用普通速度：{said}", if plan { " ChatGPT 订阅" } else { " OpenAI " }),
            Some(fast::Why::Slower) => say!("要的是“快速”，OpenAI 现在给的是普通速度"),
            Some(fast::Why::Missing) | None => {}
        }
        let before = fast::kept(plan, &p.url, &p.model);
        match fast::keep(plan, &p.url, &p.model, why) {
            Ok(()) if before != why => settings_window::refresh(),
            Ok(()) => {}
            Err(e) => say!("{e:#}"),
        }
    }

    /// Every 40 ms. The order counts: what comes first may change what the next one finds.
    pub(super) fn on_tick(&mut self) {
        let now = Instant::now();
        self.show(now);
        self.hears_the_news();
        self.work_in();
        self.keeps_to_the_display();
        self.plays_a_touch();
        // whoever is speaking has not paused, although the words are not here yet
        let quiet = if self.speaking() { Duration::ZERO } else { now - self.task.last_heard };
        if self.confirm.is_some() && !self.task.phrase_checked && quiet >= PHRASE_SETTLED && self.answers_it(quiet) {
            return;
        }
        self.waits_no_longer_for_a_yes(quiet);
        self.alone(now);
        self.closes_by_itself(now);
        self.asks_what_was_put_off(now);
        self.look_again(now);
        self.hands_off(quiet);
        self.waits_no_longer_for_the_row();
        self.finds_it_at_rest(now);
        self.has_waited_long_enough(now);
        self.tries_again(now);
        let lull = self.ends_what_is_over(quiet);
        self.plays_a_line(now, lull);
        self.tidies_up(now, quiet, lull);
        self.looks_after_a_silence(quiet);
        self.ask_meanwhile();
        if self.another_window_came(now) {
            return;
        }
        self.asks_a_twin();
        self.ask_afresh(now);
        self.gets_going_again(now);
        self.looks_after_the_session(lull);
        self.show_bar();
    }

    /// From the account and from the screen capture.
    fn hears_the_news(&mut self) {
        if let Some((why, said)) = self.vision.fast().news() {
            self.on_fast(why, &said);
        }
        for n in self.session.as_ref().and_then(|s| s._screen.as_ref()).map(|c| c.news()).unwrap_or_default() {
            self.on_capture(n);
        }
    }

    /// The picture shows another display than the one that was worked on.
    fn keeps_to_the_display(&mut self) {
        if let Some(d) = self.store.latest().map(|f| f.display).filter(|&d| d != self.display) {
            self.on_display(d);
        }
    }

    /// Only for tests with a recording: the user's hand comes in at a certain time.
    fn plays_a_touch(&mut self) {
        if let Some((_, at)) = self.opts.touch.pop_front_if(|(t, _)| self.log.since_audio().is_some_and(|a| a > *t)) {
            self.on_guard(GuardEv::Takeover(Touch::Button, at));
            if let (Some((x, y)), Some(s)) = (at, &self.opts.sim) {
                s.apply(&Action::Click { x, y });
            }
        }
    }

    /// A question that waited for the end of a sentence, or for the first picture.
    fn asks_what_was_put_off(&mut self, now: Instant) {
        if self.held.is_some_and(|(t, _)| now > t + TAIL_WAIT) && let Some((_, why)) = self.held {
            self.ask(why);
        }
        if let Some(why) = self.put_off.filter(|_| self.picture().is_some()) {
            self.ask(why);
        }
    }

    /// The steps there were are done, and the rest of the answer does not come.
    fn waits_no_longer_for_the_row(&mut self) {
        let patience = if self.cfg.model.max_parallel == 1 { ROW_WAIT_ALONE } else { ROW_WAIT };
        if self.acting.as_ref().is_some_and(|a| a.idle.is_some_and(|t| t.elapsed() > ROW_WAIT) && (a.agreed && !a.queue.is_empty() || self.flights.get(&a.flight).is_none_or(|f| f.alive.elapsed() > patience))) {
            // what cannot be taken back waits for the answer about newer words, and for nothing else
            if self.acting.as_ref().is_some_and(|a| !a.queue.is_empty()) { self.go_on_in_the_row() } else { self.row_over() }
        }
    }

    /// What the model waits for has come to rest.
    fn finds_it_at_rest(&mut self, now: Instant) {
        if let Some((_, f)) = self.task.waiting.clone().filter(|_| self.paused.is_none() && now >= self.task.peeked + PEEK) {
            self.task.peeked = now;
            let still = STILL * (1 << self.task.stills.min(8));
            if still <= STILL_MOST && self.store.came_to_rest(&f, still, now) {
                (self.task.stills, self.task.still) = (self.task.stills + 1, true);
                self.log.ev("still", json!({"ms": still.as_millis() as u64}));
                self.screen_ready();
            }
        }
    }

    /// It waits for the screen, and that has taken so long that it had better look, or something has changed since.
    fn has_waited_long_enough(&mut self, now: Instant) {
        if let Some((looked, f)) = &self.task.waiting {
            // counted from when the looks one after another were over
            let pause = self.task.look_in.map_or(WAIT_NET * (1 << self.task.screen_waits.saturating_sub(WAIT_LOOKS + 1).min(4)), |t| t.max(self.task.waiting_since.elapsed() / LOOKS_APART));
            // whoever watches something that moves all the time wants to see just that
            let changed = || self.store.latest().is_some_and(|l| if self.task.look_in.is_some() { !self.store.same(f, &l) } else { self.store.differs(f, &l, now) });
            // even if nothing changes at all it is for the model to say how long that is worth waiting for
            if looked.elapsed() > Duration::from_secs(self.cfg.session.wait_screen_s) || looked.elapsed() > pause && changed() {
                self.screen_ready();
            }
        }
    }

    /// After a failure: the question to the model, or the session.
    fn tries_again(&mut self, now: Instant) {
        if self.task.again.is_some_and(|t| now >= t) && self.paused.is_none() && self.flights.is_empty() && self.acting.is_none() {
            self.ask(Reason::Retry);
        }
        if self.reopen.is_some_and(|t| now >= t) {
            self.reopen = None;
            self.open_session();
        }
    }

    /// So many seconds a task may go on without anybody doing or saying anything.
    fn lasts_without_a_word(&self) -> u64 {
        // one with a name waits longer for the next word
        match self.cfg.live.task_quiet_s {
            // it was agreed that it goes on, or the model has said that it is the user's turn: neither ends because nobody says anything
            _ if self.open() && (self.task.lasting || self.name.is_some() && self.task.resting) => u64::MAX,
            _ if self.name.is_none() || !self.open() => self.cfg.session.task_clear_s,
            0 => u64::MAX,
            s => s,
        }
    }

    /// The task ends when it is over, or when nothing has come of it for long enough.
    fn ends_what_is_over(&mut self, quiet: Duration) -> Lull {
        let waiting = self.task.waiting.is_some();
        let clear = self.lasts_without_a_word();
        let talked_enough = self.by_task() && self.begun() && self.task.talked != SHUT && self.talked_enough() && quiet > DONE_CLEAR;
        // so long nothing has been going on since the end. Marks may keep the task even then, but what is said is no part of it any more
        let since = self.task.finished.map_or(Duration::ZERO, |t| t.elapsed().min(quiet));
        if self.stands_by() && since.min(self.touch.elapsed()) > self.standby() {
            self.task.vain.0 = IN_VAIN;
        }
        let gone = !self.stands_by() && since > DONE_CLEAR;
        let calm = self.acting.is_none() && self.flights.is_empty() && self.look.is_none() && self.held.is_none() && self.put_off.is_none() && !self.listening();
        let free = calm && self.confirm.is_none();
        self.lets_old_pictures_go(quiet, free);
        self.tries_the_fast_tier(free);
        if self.confirm.is_some() {
            // the question stays until it is answered; only talk that has nothing to do with it goes
            if quiet > CHATTER_CLEAR && self.task.heard.len() > self.task.meant {
                self.forget_talk();
            }
        } else if gone && free {
            self.end_task(WAS_OVER);
        } else if !self.task.engaged && !self.task.heard.is_empty() && quiet > CHATTER_CLEAR && free {
            // nothing has come of it several times, so it was not meant for us
            self.stop_task(NOT_FOR_US);
        } else if self.task.engaged && free && !waiting && self.task.again.is_none() && self.reopen.is_none() && (talked_enough || self.task.finished.is_none() && self.task.touched.elapsed() > Duration::from_secs(clear)) {
            self.end_task(if talked_enough { "听到的话与任务无关" } else { "长时间无活动" });
        }
        Lull { waiting, calm, free }
    }

    fn lets_old_pictures_go(&mut self, quiet: Duration, free: bool) {
        let long = |h: &Head| ((self.room(h) as f64 * REST_SHARE) as u64).max(h.base + (self.cfg.provider.keep_tokens as f64 * ROOM_SHARE / 2.0) as u64);
        if free && quiet > REST_FOR && self.task.touched.elapsed() > REST_FOR && self.head.as_ref().is_some_and(|h| h.tokens > long(h)) {
            self.begin_anew("at rest");
        }
    }

    /// The account may have got it meanwhile. The next question finds that out; it goes on from nothing, so that a refusal costs nothing.
    fn tries_the_fast_tier(&mut self, free: bool) {
        if free && (self.task.begun.is_none() || self.task.finished.is_some()) {
            if self.vision.fast().due() {
                self.begin_anew("fast is tried again");
                self.vision.try_fast_again();
            } else if self.vision.fast().list_due() {
                self.vision.list_again();
            }
        }
    }

    /// Only for tests: the next line the user is to say.
    fn plays_a_line(&mut self, now: Instant, Lull { free, .. }: Lull) {
        if free && self.session.is_some() && (self.task.heard.is_empty() || self.task.finished.is_some())
            && let Some(words) = self.opts.say.pop_front()
        {
            self.on_typed(crate::console_input::Typed::Line(words));
            if self.opts.say.is_empty() {
                self.wav_ended = Some(now);
            }
        }
    }

    /// Marks are left on the screen, and it is time to ask whether they are still needed.
    fn tidies_up(&mut self, now: Instant, quiet: Duration, Lull { free, .. }: Lull) {
        if self.untidy() && free && quiet > CHATTER_CLEAR && self.tidy.1.elapsed() > TIDY_AFTER[self.tidy.0 - 1] {
            self.tidy = (self.tidy.0 - 1, now);
            if self.task.heard.len() > self.task.meant && !self.open() {
                self.forget_talk();
            }
            self.ask(Reason::Tidy);
        }
    }

    /// The user has paused, and nobody has been asked about these words as the last ones.
    fn looks_after_a_silence(&mut self, quiet: Duration) {
        let looks = self.task.silence_looks;
        // it was known that these were all the words when they were asked about
        let asked = self.flights.values().any(|f| !f.used && f.known.heard == self.task.heard.len());
        if !self.all_there() && !asked && looks < SILENCE_LOOKS && quiet >= self.pause_after_words() {
            self.task.silence_looks += 1;
            // among people who talk to each other nothing has been decided about these words yet, and this look is what they were left for
            if self.among_others() && self.task.for_us {
                self.take_up_again();
            }
            let idle = (self.acting.is_none() || self.may_ask_between(Reason::Silence)) && self.confirm.is_none() && !self.settled();
            // the second look is for a request that sounded unfinished
            let wanted = self.task.for_us || self.open() && (looks == 0 || self.task.unseen.is_some());
            if idle && wanted && self.task.trouble <= 4 {
                self.task.engaged = true;
                self.ask(Reason::Silence);
            }
        }
    }

    /// The window in front changed while the model is still thinking about the old picture: it is asked again with a new one. True: only the
    /// marks were in question.
    fn another_window_came(&mut self, now: Instant) -> bool {
        let front = self.foreground();
        if self.acting.is_none() && self.flights.values().any(|f| !f.got && f.basis.foreground != front) {
            self.log.ev("picture_outdated", json!({}));
            let old = self.flights.values().map(|f| &f.basis.frame).max_by_key(|f| f.at).cloned();
            let looks = self.flights.values().find(|f| f.looks()).map(|f| f.why);
            self.drop_for(overtaken::WINDOW, |_| true);
            if let Some(why) = looks {
                self.look = Some((now, why));
                return true;
            }
            let (store, tx, task) = (self.store.clone(), self.tx.clone(), self.task.id);
            let [q, late] = [self.cfg.screen.quiet_ms, self.cfg.screen.first_change_ms].map(Duration::from_millis);
            // the window is often known to be there before there is a picture of it, and in one that is just starting nothing is painted yet
            let starting = self.task.steps.iter().any(|s| s.behind.is_some());
            let new = old.zip(self.store.latest()).is_some_and(|(o, l)| self.store.differs(&o, &l, now));
            let first = if new && !starting { q } else { q + late };
            std::thread::spawn(move || {
                store.settle(Instant::now() - q, Settle { first, quiet: q, max: q * 6 }, || false);
                let _ = tx.send(Ev::ScreenWaited(task));
            });
        }
        false
    }

    /// A request without any output for too long gets a twin; whichever answers first counts.
    fn asks_a_twin(&mut self) {
        if self.let_hang(self.patience()) && self.acting.is_none() {
            self.unheard += 1;
            self.ask(Reason::Hedge);
        }
    }

    /// There is something to do, and nobody does it.
    fn gets_going_again(&mut self, now: Instant) {
        if !self.stands_still() {
            self.stood = None;
        } else if now.duration_since(*self.stood.get_or_insert(now)) > STALLED {
            self.stood = None;
            self.nudge("nobody at work");
        }
    }

    /// The lines are kept open while it is on, and it ends when it may not or need not go on.
    fn looks_after_the_session(&mut self, Lull { waiting, calm, .. }: Lull) {
        if self.session.as_ref().is_some_and(|s| s.up) {
            // a line that was lost or is too old is made anew before it is needed
            if let Some(l) = self.line().filter(|l| l.number().is_none()) {
                l.open();
            }
            if let Some(why) = self.vision.auth.plan().and_then(|p| p.stopped()) {
                // never on to an API key by itself: that would cost money the user has not agreed to
                self.close_session(&why);
                if let Some(x) = Trouble::of(&why, self.cfg.provider.api) {
                    self.trouble(x);
                }
            } else if self.ledger.exhausted() {
                self.close_session("达到费用上限");
                self.trouble(Trouble::Budget);
            } else if calm && !waiting && self.cfg.session.away_s > 0 && !matches!(self.hearing, Hearing::Open(Ears::Writer(_))) && self.away() > Duration::from_secs(self.cfg.session.away_s) {
                // GPT Live costs money also while nobody speaks. Silence alone says nothing: the user may be reading or working.
                // Where a key is held nobody was listening anyway
                self.off |= !matches!(self.hearing, Hearing::Held(_));
                self.close_session("长时间无活动");
            }
        }
    }

    /// How long nobody has said or touched anything, and nothing was done either.
    fn away(&self) -> Duration {
        // tests must not depend on what the user is doing meanwhile
        let untouched = if self.opts.sim.is_some() || cfg!(test) { Duration::MAX } else { crate::input::real_untouched() };
        self.last_voice.elapsed().min(self.task.touched.elapsed()).min(untouched)
    }
}
