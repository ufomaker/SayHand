//! The safety rules of the loop, driven by synthetic events. Requests go to a dead local address, so nothing leaves the machine.
use super::*;
use crate::config::Budget;
use crate::film_pick::Form;
use crate::frame::tests::flat;
use crate::auth::Auth;
use crate::key::Key;
use crate::prompts::Case;
use crate::action::ACT;
use crate::displays::View;
use serde_json::Value;
#[path = "beside_tests.rs"]
mod beside_tests;
#[path = "word_by_word_tests.rs"]
mod word_by_word_tests;
#[path = "in_between_tests.rs"]
mod in_between_tests;
use std::sync::mpsc::{Receiver, channel};

struct Rig {
    a: Agent,
    jobs: Receiver<Job>,
    _ev: mpsc::UnboundedReceiver<Ev>,
    dir: std::path::PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The owner's layout: two 2560x1440 displays side by side, the second one a little lower.
fn two_screens() -> Vec<crate::displays::Display> {
    let d = |x, y, primary| crate::displays::Display { x, y, w: 2560, h: 1440, scale: 100, primary };
    vec![d(0, 0, true), d(2560, 249, false)]
}

fn rig(name: &str) -> Rig {
    let dir = std::env::temp_dir().join(format!("sayhand-agent-{name}-{}", std::process::id()));
    let mut cfg = Config::default();
    cfg.provider.live = crate::config::GPT_LIVE.into();
    // so that a test need not wait long for the next question
    cfg.live.ask_every_ms = 1000;
    // these were written when several questions could be on their way; the tests about one at a time say so themselves
    cfg.model.max_parallel = 3;
    let log = Log::open(&dir, true).unwrap();
    let ledger = Ledger::open(&dir.join("costs.jsonl"), Budget { daily_usd: 1.0, total_usd: 0.0, ..Default::default() }, Default::default()).unwrap();
    let key = Key::fake("test");
    let vision = Vision { http: crate::vision::client().unwrap(), auth: Auth::Key(key.clone()), provider: cfg.provider.clone(), quality: 85, prompts: Default::default(), case: Case { screens: true, ask_first: true, ..Case::default() }, line: None };
    let vision = Vision { provider: crate::config::Provider { url: "http://127.0.0.1:9/".into(), ..vision.provider.clone() }, ..vision };
    let hearing = Hearing::Open(Ears::Live(Arc::new(crate::listener::Listener { model: crate::config::GPT_LIVE.into(), url: "http://127.0.0.1:9/".into(), key })));
    let store = Arc::new(FrameStore::default());
    store.push(flat(1920, 1080, 200));
    let ((jtx, jobs), (tx, _ev)) = (channel(), mpsc::unbounded_channel());
    let opts = Opts { source: Source::Mic(String::new()), sim: None, execute: true, early_audio: false, once: None, autostart: false, mic: String::new(), touch: Default::default(), say: Default::default() };
    let generation = Arc::new(AtomicU64::new(1));
    let ours = store.clone();
    let ink = Ink::unseen(move |areas| {
        let r = |a: &annotate::Rf| crate::frame::Rect { x0: a[0] as i32, y0: a[1] as i32, x1: a[2] as i32 + 1, y1: a[3] as i32 + 1 };
        ours.set_ours(&areas.iter().map(r).collect::<Vec<_>>())
    });
    let mut a = Agent::new(Parts { cfg, view: Arc::new(View::new(two_screens(), 0)), log, ledger, vision: Arc::new(vision), store, pages: Default::default(), film: None, generation, next: Default::default(), tip: Default::default(), jobs: jtx, tx, ink, opts, hearing, memory: None });
    a.greeted -= Duration::from_secs(10);
    let (audio_tx, _) = mpsc::unbounded_channel();
    a.session = Some(Session { id: 1, audio_tx, _audio: None, _screen: None, up: true });
    Rig { a, jobs, _ev, dir }
}

impl Agent {
    /// Something is said, and nothing has come of it yet.
    fn hears(&mut self, text: &str) {
        let now = Instant::now();
        self.last_voice = now;
        self.monitor.heard(text, now);
        if now >= self.deaf_until && !text.is_empty() {
            self.take_down(text, now, now, 0);
        }
    }
}

impl Rig {
    /// This is said to us, and it is all of it.
    fn hear(&mut self, text: &str) {
        self.a.hears(text);
        self.a.said_to_us(true);
    }
    /// The same, but there may be more to come.
    fn begins(&mut self, text: &str) {
        self.a.hears(text);
        self.a.said_to_us(false);
    }
    /// Newest request that carries a screenshot.
    fn flight(&self) -> u64 {
        *self.a.flights.iter().rfind(|(_, f)| !f.used).expect("a request is in flight").0
    }
    fn reply(&mut self, id: u64, action: Action) {
        self.a.on_model(id, (1920, 1080), ModelEv::Call { action, call: String::new(), target: None });
    }
    fn done(&mut self, changed: bool) {
        // by then the answer is there completely
        let id = self.a.acting.as_ref().expect("a step is running").flight;
        self.end(id);
        self.hands_done(changed);
    }
    /// The step is done, whatever else the answer may still bring.
    fn hands_done(&mut self, changed: bool) {
        let step = self.a.acting.as_ref().and_then(|a| a.running).expect("a step is running");
        self.a.on_executed(Outcome { step, kind: Kind::Done { changed }, hurried: false, rested: false, drifted: false, notes: Default::default(), started: None, acted: Instant::now() });
    }
    /// The answer has arrived completely.
    fn end(&mut self, id: u64) {
        let executor = self.a.acting.as_ref().is_some_and(|a| a.flight == id && self.a.marking.is_none());
        let calls = if executor { vec![(String::new(), "click".to_string())] } else { vec![] };
        self.a.on_model(id, (1920, 1080), ModelEv::End { ms: 1, usage: json!({}), usd: 0.0, tier: "fast".into(), calls, tokens: 0, place: None });
    }
    /// The answers to one question, all at once.
    fn answers(&mut self, id: u64, all: Vec<Action>) {
        all.into_iter().for_each(|a| self.reply(id, a));
        self.end(id);
    }
    /// Why the newest request with a screenshot was made; None if there is none.
    fn asked(&self) -> Option<&'static str> {
        self.a.flights.values().rfind(|f| !f.used).map(|f| f.why.name())
    }
    /// Let time pass until something is asked.
    fn wait_for_question(&mut self) -> Option<&'static str> {
        for _ in 0..150 {
            std::thread::sleep(Duration::from_millis(20));
            self.a.on_tick();
            if self.asked().is_some() {
                break;
            }
        }
        self.asked()
    }
    /// Let this much time pass and hear what the marks' targets did meanwhile.
    fn follow(&mut self, ms: u64) {
        let until = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
            while let Ok(e) = self._ev.try_recv() {
                if matches!(e, Ev::Track(_)) {
                    self.a.on(e);
                }
            }
            self.a.on_tick();
        }
    }
    /// The same until something is asked.
    fn follow_until_asked(&mut self) -> Option<&'static str> {
        let until = Instant::now() + Duration::from_secs(5);
        while self.asked().is_none() && Instant::now() < until {
            self.follow(20);
        }
        self.asked()
    }
    fn area(&self, id: &str) -> [i32; 4] {
        self.a.ink.watch.seen().marks.into_iter().find(|m| m.id == id).expect("it is there").area.map(|v| v.round() as i32)
    }
    fn marks(&self) -> Vec<String> {
        self.a.ink.watch.seen().marks.into_iter().map(|m| m.id).collect()
    }
    fn log(&self) -> String {
        self.a.task.prompt("", &self.a.ink.watch.seen())
    }
    /// What a question says.
    fn full(&self) -> String {
        self.log() + &self.a.marks_text(&self.a.store.latest().unwrap(), (1920, 1080))
    }
    fn presses(&self) -> Vec<String> {
        self.jobs.try_iter().filter_map(|j| if let Job::Do { action, .. } = j { Some(action.describe()) } else { None }).collect()
    }
    /// Pretend the last word was spoken this long ago.
    fn silence(&mut self, ms: u64) {
        self.a.task.last_heard = Instant::now() - Duration::from_millis(ms);
        self.a.on_tick();
    }
}

/// `ms` later, while the user goes on speaking.
fn later_on(r: &mut Rig, ms: u64) {
    if let Some(t) = &mut r.a.task.unseen {
        *t -= Duration::from_millis(ms);
    }
    r.a.on_tick();
}

fn looking(r: &Rig) -> usize {
    r.a.flights.len()
}

#[tokio::test]
async fn a_long_request_is_looked_at_before_it_ends() {
    let mut r = rig("meanwhile");
    // it is never certain that this was all of it
    let say = |r: &mut Rig, text: &str| {
        r.a.hears(text);
        r.a.said_to_us(false);
        r.a.on_tick();
    };
    say(&mut r, "帮我去查一下");
    assert_eq!(looking(&r), 0, "a moment for the next words");
    later_on(&mut r, 1000);
    assert_eq!((r.asked(), looking(&r)), (Some("meanwhile"), 1));
    let id = r.flight();
    later_on(&mut r, 5000);
    assert_eq!(looking(&r), 1, "nothing new was said");
    r.answers(id, vec![Action::Wait { on: WaitFor::User }]);
    later_on(&mut r, 5000);
    assert_eq!(looking(&r), 0, "still nothing new");
    say(&mut r, "，就是那个，最近大家都在说的");
    later_on(&mut r, 600);
    assert_eq!(looking(&r), 0);
    later_on(&mut r, 400);
    let id = r.flight();
    say(&mut r, "，那个新出的显卡");
    r.reply(id, Action::OpenApp { name: "Google Chrome".into() });
    assert!(r.a.acting.is_some(), "it begins although the sentence goes on");
    say(&mut r, "到底值不值得买");
    later_on(&mut r, 1500);
    assert_eq!(looking(&r), 1, "whoever is at work sees the words with the next question");
    r.done(true);
    assert_eq!(r.asked(), Some("next step"));
    assert!(r.a.task.unseen.is_none());
}

#[tokio::test]
async fn questions_while_somebody_speaks_have_their_limits() {
    let ready = |name: &str| {
        let mut r = rig(name);
        r.begins("帮我去查一下");
        r
    };
    let mut r = ready("meanwhile-off");
    r.a.cfg.live.ask_every_ms = 0;
    later_on(&mut r, 60_000);
    assert_eq!(looking(&r), 0, "switched off");
    // no more at once than the settings say, and the words are not forgotten
    let mut r = ready("meanwhile-many");
    r.a.cfg.model.max_parallel = 3;
    for i in 0..5 {
        later_on(&mut r, 1500);
        assert_eq!(looking(&r), (i + 1).min(3));
        r.begins("还有显卡的价格");
    }
    assert!(!r.a.dirty);
    let oldest = *r.a.flights.keys().next().unwrap();
    r.answers(oldest, vec![Action::Wait { on: WaitFor::User }]);
    later_on(&mut r, 0);
    assert_eq!(looking(&r), 3);
    // a question before a risky step stays until it is answered
    let mut r = ready("meanwhile-confirm");
    later_on(&mut r, 1500);
    let id = r.flight();
    r.answers(id, vec![Action::AskConfirm { what: "删除".into(), then: vec![] }]);
    r.begins("嗯那个就是");
    later_on(&mut r, 60_000);
    assert!(r.a.confirm.is_some() && looking(&r) == 0);
}

#[tokio::test]
async fn whoever_is_through_with_the_marks_is_looked_at_once_more() {
    let mut r = teach("marks-through");
    r.wait_for_question();
    r.a.flights.clear();
    // a sentence of its own
    r.a.task.last_heard -= Duration::from_secs(1);
    r.begins("好了");
    r.silence(800);
    assert!(r.a.task.finished.is_none() && r.asked().is_some(), "whether that is the end is for the model to say");
}

/// A picture of the second display, as the capture thread would deliver it.
fn second() -> Frame {
    Frame { x: 2560, y: 249, display: 1, ..flat(2560, 1440, 90) }
}

#[tokio::test]
async fn the_model_can_look_at_the_other_display_and_click_there() {
    let mut r = rig("switch");
    r.hear("点一下记事本的文件菜单");
    let id = r.flight();
    r.reply(id, Action::SwitchDisplay { screen: 2 });
    assert_eq!(r.a.view.want(), 1);
    assert!(r.presses().is_empty() && r.a.acting.is_none());
    r.a.store.push(second());
    r.a.on_tick();
    let id = r.flight();
    assert_eq!(r.a.flights[&id].basis.frame.display, 1, "the new question shows the second display");
    // a point on the picture of the second display lands on the second display
    r.reply(id, Action::Click { x: 960, y: 540 });
    assert_eq!(r.presses(), ["click(3840, 969)"]);
    let p = r.a.task.prompt(&crate::displays::layout(&r.a.view.displays(), 1, None), &Default::default());
    assert!(p.starts_with("Screens: ") && p.contains("You see screen 2") && p.contains("switch_display(2) -> done"), "{p}");
    r.reply(id, Action::SwitchDisplay { screen: 7 });
}

#[tokio::test]
async fn a_window_opening_on_the_other_display_moves_the_view() {
    let mut r = rig("follow");
    r.hear("打开记事本");
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "记事本".into() });
    r.done(true);
    let old = r.flight();
    // Notepad came up on the second display
    r.a.store.push(second());
    r.a.on_tick();
    assert!(!r.a.flights.contains_key(&old), "the question about the old display is dropped");
    let new = r.flight();
    assert_eq!(r.a.flights[&new].basis.frame.display, 1);
    assert!(r.log().contains("the view moved to screen 2"));
}

#[tokio::test]
async fn the_same_place_can_be_pressed_on_and_on_and_the_model_hears_how_often() {
    let mut r = rig("repeat");
    r.hear("把记事本调出来");
    for i in 0..6 {
        let id = r.flight();
        r.reply(id, Action::Click { x: 1142, y: 1063 + i });
        assert_eq!(r.presses().len(), 1, "nobody stops it");
        r.done(false);
        let last = r.a.task.steps.last().unwrap();
        assert_eq!(last.result, if i == 0 { "done".into() } else { format!("done; you have pressed at this place {} times now", i + 1) });
        assert!(r.a.task.finished.is_none() && r.asked() == Some("next step"));
    }
    // another place is another matter
    let id = r.flight();
    r.reply(id, Action::Click { x: 200, y: 300 });
    r.done(false);
    assert_eq!(r.a.task.steps.last().unwrap().result, "done");
}

#[tokio::test]
async fn first_answer_wins_and_older_ones_are_dropped() {
    let mut r = rig("first");
    r.a.cfg.model.max_parallel = 2;
    r.hear("打开记事本");
    let one = r.flight();
    r.a.ask(Reason::Hedge);
    let other = r.flight();
    assert_ne!(one, other);
    r.reply(one, Action::OpenApp { name: "记事本".into() });
    r.reply(other, Action::Click { x: 5, y: 5 });
    assert_eq!(r.presses(), ["open_app(\"记事本\")"]);
    r.done(true);
    assert!(r.a.acting.is_none() && r.flight() > other, "looks again after the step");
}

#[tokio::test]
async fn no_word_stops_the_hand_and_the_model_says_what_becomes_of_the_rest() {
    for words in ["，哦不对，打开计算器", "，停"] {
        let mut r = rig(if words.len() > 9 { "correct" } else { "correct-stop" });
        r.hear("把这两个点开");
        let (id, g) = (r.flight(), r.a.generation.load(Ordering::Relaxed));
        r.answers(id, vec![click(5, 5), click(700, 500)]);
        assert_eq!(r.presses().len(), 1);
        r.hear(words);
        assert_eq!((r.a.generation.load(Ordering::Relaxed), r.asked()), (g, Some("in between")), "{words}: it is asked at once");
        let id = r.flight();
        let stop = words == "，停";
        r.answers(id, vec![if stop { Action::Done } else { Action::OpenApp { name: "计算器".into() } }]);
        assert_eq!(r.a.generation.load(Ordering::Relaxed) > g, stop, "{words}: the step being done is broken off only when nothing more is wanted");
        r.executor(if stop { Kind::Aborted { typed: 0 } } else { Kind::Done { changed: true } }, false);
        assert_eq!(r.presses(), if stop { vec![] } else { vec!["open_app(\"计算器\")".to_string()] }, "{words}");
        assert!(r.a.task.steps.iter().any(|s| s.result.starts_with("not done")) && r.a.task.finished.is_some() == stop, "{words}");
    }
}

#[tokio::test]
async fn takeover_pauses_until_new_speech() {
    let mut r = rig("takeover");
    r.hear("点一下确定");
    r.a.on_guard(GuardEv::Takeover(Touch::Button, None));
    assert!(r.a.paused.is_none(), "nothing was going on yet, so there is nothing to pause");
    let id = r.flight();
    r.reply(id, Action::Click { x: 5, y: 5 });
    r.a.on_guard(GuardEv::Takeover(Touch::Button, None));
    assert!(r.a.paused.is_some() && r.a.flights.is_empty());
    let step = r.a.acting.as_ref().unwrap().running.unwrap();
    r.a.on_executed(Outcome { step, kind: Kind::Aborted { typed: 0 }, hurried: false, rested: false, drifted: false, notes: Default::default(), started: None, acted: Instant::now() });
    r.hear("按钮");
    r.a.on_tick();
    assert!(r.a.flights.is_empty(), "the tail of the same sentence does not resume");
    r.a.paused.as_mut().unwrap().0 -= Duration::from_secs(2);
    r.begins("继续");
    assert!(r.a.paused.is_none());
    r.silence(800);
    assert!(r.log().contains("the user took over"));
    r.flight();
}

#[tokio::test]
async fn touching_the_mouse_while_nothing_is_going_on_is_no_takeover() {
    let mut r = rig("resting");
    r.a.practice = true;
    r.hear("打开记事本");
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "记事本".into() });
    r.done(false);
    r.a.flights.clear();
    r.a.on_guard(GuardEv::Takeover(Touch::Button, None));
    assert!(r.a.paused.is_none(), "the step is done and nothing else is planned");

    let mut r = rig("waiting");
    r.hear("打开记事本");
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "记事本".into() });
    r.done(true);
    let id = r.flight();
    r.reply(id, Action::Wait { on: WaitFor::User });
    r.a.on_model(id, (1920, 1080), ModelEv::End { ms: 1, usage: json!({}), usd: 0.0, tier: "fast".into(), calls: vec![], tokens: 0, place: None });
    r.a.flights.clear();
    r.a.on_guard(GuardEv::Takeover(Touch::Key, None));
    assert!(r.a.paused.is_none(), "the model itself waits for the user");
}

#[tokio::test]
async fn the_microphone_keeps_running_while_paused() {
    let mut r = rig("pausedmic");
    r.hear("点一下确定");
    r.reply(r.flight(), Action::Click { x: 5, y: 5 });
    r.a.on_guard(GuardEv::Takeover(Touch::Wheel, None));
    let quiet = r.a.monitor.live_line(true);
    (0..5).for_each(|_| r.a.on_audio(AudioEv::Level(0.3)));
    assert_ne!(r.a.monitor.live_line(true), quiet, "the bar still moves");
    assert_eq!(r.a.mic_stats.0, 5);
}

/// The one that hangs must not take the only place there is.
#[tokio::test]
async fn a_question_that_hangs_gets_a_twin_even_where_only_one_is_allowed() {
    let mut r = rig("twin");
    r.a.cfg.model.max_parallel = 1;
    r.hear("点一下确定");
    let id = r.flight();
    r.hear("就是右边那个");
    assert_eq!(r.a.flights.len(), 1, "one at a time");
    let ago = Instant::now() - Duration::from_millis(r.a.cfg.model.hedge_ms + 100);
    let f = r.a.flights.get_mut(&id).unwrap();
    (f.t0, f.heard_of) = (ago, ago);
    r.a.on_tick();
    assert_eq!(r.a.flights.values().filter(|f| f.why == Reason::Hedge).count(), 1);
    r.hear("快点");
    r.a.on_tick();
    assert_eq!(r.a.flights.len(), 2, "and no third one");
}

/// In the exam DeepSeek was silent for two minutes, and was asked again every two and a half seconds.
#[tokio::test]
async fn a_service_that_stays_silent_is_asked_later_and_later() {
    let mut r = rig("silent");
    r.hear("点一下确定");
    let hedges = |r: &Rig| r.a.flights.values().filter(|f| f.why == Reason::Hedge).count();
    for (ms, n) in [(2600, 1), (2600, 1), (2600, 2), (9000, 2), (1100, 3)] {
        for f in r.a.flights.values_mut() {
            (f.t0, f.heard_of) = (f.t0 - Duration::from_millis(ms), f.heard_of - Duration::from_millis(ms));
        }
        r.a.on_tick();
        assert_eq!(hedges(&r), n, "{ms} ms later");
    }
    // the first one gives up: the user hears of it, although others are still on their way
    let silent = || ModelEv::Failed("回答中断: deadline has elapsed".into());
    let first = *r.a.flights.keys().min().unwrap();
    assert!(!r.a.troubled);
    r.a.on_model(first, (1920, 1080), silent());
    assert!(r.a.troubled && !r.a.flights.is_empty());

    // new words are asked about at once, and then it counts from the start
    r.hear("，就是右边那个");
    assert_eq!((r.asked(), r.a.unheard, r.a.task.trouble), (Some("speech"), 0, 0));
    r.a.on_tick();
    assert_eq!(hedges(&r), 3, "nobody else has to ask for the old ones");

    // when nothing is under way any more, the pauses grow as well, but not without end, and only one is asked at a time
    r.a.unheard = 3;
    let mut waits = vec![];
    for _ in 0..12 {
        for id in r.a.flights.keys().copied().collect::<Vec<_>>() {
            r.a.on_model(id, (1920, 1080), silent());
        }
        if let Some(t) = r.a.task.again {
            waits.push(t.saturating_duration_since(Instant::now()).as_secs_f64().round() as u64);
            r.a.task.again = Some(Instant::now());
        }
        r.a.on_tick();
        assert_eq!((r.asked(), r.a.flights.len()), (Some("retry"), 1));
    }
    assert!(waits.is_sorted() && waits.last() == Some(&20), "{waits:?}");

    // it is back
    let id = r.flight();
    r.answers(id, vec![Action::Click { x: 300, y: 300 }]);
    assert_eq!((r.presses(), r.a.troubled, r.a.unheard), (vec!["click(300, 300)".to_string()], false, 0));
}

/// The button beside "没有回应" does something also while the old questions hang.
#[tokio::test]
async fn trying_again_does_not_wait_for_what_hangs() {
    let mut r = rig("again-now");
    r.hear("点一下确定");
    r.a.try_again();
    assert_eq!(r.a.flights.len(), 1, "that one has only just been asked");
    for f in r.a.flights.values_mut() {
        (f.t0, f.heard_of) = (f.t0 - Duration::from_secs(4), f.heard_of - Duration::from_secs(4));
    }
    r.a.unheard = 2;
    r.a.try_again();
    assert_eq!((r.asked(), r.a.flights.len(), r.a.unheard), (Some("retry"), 2, 0));
}

#[tokio::test]
async fn irreversible_step_waits_for_a_clear_yes() {
    for (words, yes) in [("确认。", true), ("不确认", false), ("算了", false)] {
        let mut r = rig(if yes { "yes" } else { "no" });
        r.begins("把这条消息发出去");
        r.silence(800);
        let id = r.flight();
        r.reply(id, Action::AskConfirm { what: "发送消息".into(), then: vec![] });
        r.reply(id, Action::Click { x: 5, y: 5 });
        r.a.on_guard(GuardEv::Takeover(Touch::Button, None));
        r.silence(3000);
        assert!(r.a.flights.is_empty() && r.presses().is_empty(), "nothing happens while waiting");
        r.hear(words);
        assert!(r.a.confirm.is_some(), "waits for the end of the phrase");
        r.silence(500);
        assert_eq!(r.a.confirm.is_none(), yes, "{words}: whoever begins like that may still say yes");
        r.silence(1000);
        assert!(r.a.confirm.is_none() && r.presses().is_empty(), "{words}");
        assert_eq!(r.asked(), Some(if yes { "confirmed" } else { "speech" }), "{words}: what else it means is for the model to say");
        assert_eq!(r.log().contains("the user confirmed"), yes, "{words}");
    }
    let mut r = rig("key");
    r.a.on_guard(GuardEv::Confirm);
    r.begins("把这条消息发出去");
    r.silence(800);
    let id = r.flight();
    r.reply(id, Action::AskConfirm { what: "发送消息".into(), then: vec![] });
    r.a.on_guard(GuardEv::Confirm);
    assert!(r.log().contains("the user confirmed") && !r.a.flights.is_empty());
}

/// The name of the task used to stay at the top of the screen, and what was said next was taken for a part of it.
#[tokio::test]
async fn a_refusal_ends_the_task_and_takes_its_name_away() {
    let mut r = rig("refused");
    r.begins("把这条消息发出去");
    r.silence(800);
    let id = r.flight();
    r.reply(id, Action::Task { name: Some("发消息".into()), lasting: true });
    r.reply(id, Action::AskConfirm { what: "发送消息".into(), then: vec![] });
    assert_eq!((r.a.name.as_deref(), r.a.task.lasting), (Some("发消息"), true));
    r.a.on_guard(GuardEv::Refuse);
    assert!(r.a.confirm.is_none() && r.a.task.finished.is_some() && r.presses().is_empty());
    assert_eq!((r.a.name.as_deref(), r.a.task.was.as_deref(), r.a.task.lasting), (None, Some("发消息"), false));
    assert!(r.log().contains("the user refused"));
}

#[tokio::test]
async fn what_was_ready_for_a_yes_is_done_at_once() {
    let asks = |r: &mut Rig, then: Vec<Action>| {
        r.begins("把这条消息发出去");
        r.silence(800);
        let id = r.flight();
        r.reply(id, Action::AskConfirm { what: "发送消息".into(), then });
        assert!(r.a.confirm.is_some() && r.presses().is_empty(), "nothing before the yes");
    };
    let send = || vec![Action::Click { x: 400, y: 300 }];
    for (words, at_once) in [("确认。", true), ("不要。", false)] {
        let mut r = rig("ready");
        asks(&mut r, send());
        r.hear(words);
        r.silence(500);
        assert_eq!((r.presses().len(), r.a.acting.is_some()), (at_once as usize, at_once), "{words}");
        assert!(r.a.flights.is_empty() && r.log().contains(BEGUN) == at_once, "nobody is asked first: {}", r.log());
    }
    // with the key as well, unless something else has been said or marked in the meantime
    let mut r = rig("ready-key");
    asks(&mut r, send());
    r.a.on_guard(GuardEv::Confirm);
    assert!(r.presses().len() == 1 && r.a.flights.is_empty());
    let mut r = rig("ready-more");
    asks(&mut r, send());
    r.a.task.heard.push_str("标题改成周报");
    r.a.on_guard(GuardEv::Confirm);
    assert!(r.presses().is_empty() && !r.a.flights.is_empty() && r.log().contains(CONFIRMED), "{}", r.log());
    // it comes after the question, when the answer has done its part already
    let mut r = rig("ready-late");
    asks(&mut r, vec![]);
    let id = r.a.confirm.as_ref().unwrap().flight;
    assert!(!r.a.flights.contains_key(&id));
    r.a.on_model(id + 100, (1920, 1080), ModelEv::Ready(vec![Action::Click { x: 1, y: 1 }]));
    r.a.on_model(id, (1920, 1080), ModelEv::Ready(send()));
    r.a.on_guard(GuardEv::Confirm);
    assert_eq!(r.presses(), ["click(400, 300)"]);
    // nothing was ready
    let mut r = rig("ready-not");
    asks(&mut r, vec![]);
    r.a.on_guard(GuardEv::Confirm);
    assert!(r.presses().is_empty() && !r.a.flights.is_empty() && r.log().contains(CONFIRMED));
}

/// 确认……等等，先别发: no program knows these words, so whoever has not read them does not do it.
#[tokio::test]
async fn nothing_that_cannot_be_taken_back_is_done_before_newer_words_are_read() {
    let asked = |name: &str, then: Vec<Action>| {
        let mut r = rig(name);
        r.hear("把这两封都删掉");
        let id = r.flight();
        r.answers(id, vec![Action::AskConfirm { what: "删除两封邮件".into(), then }]);
        assert!(r.a.confirm.is_some());
        r.a.on_guard(GuardEv::Confirm);
        r
    };
    // the steps were ready: the first is on its way, the second waits, whether anybody has been asked about the words yet or not
    for judged in [true, false] {
        let mut r = asked(if judged { "back-row" } else { "back-row-early" }, vec![click(100, 100), click(300, 100)]);
        assert_eq!(r.presses(), ["click(100, 100)"]);
        if judged { r.hear("第二封等我看一眼") } else { r.a.hears("第二封") }
        r.executor(Kind::Done { changed: true }, false);
        assert!(r.presses().is_empty(), "{judged}");
        if judged {
            assert_eq!(r.asked(), Some("in between"));
            let id = r.flight();
            r.answers(id, vec![nothing()]);
            assert_eq!(r.presses(), ["click(300, 100)"], "the model has read it and lets it go on");
        } else {
            assert!(r.a.task.steps.iter().any(|s| s.result.starts_with("not done")) && r.questions() == 1, "it is asked anew");
        }
    }
    // the steps were not ready: the answer to the yes comes after newer words
    let mut r = asked("back-late", vec![]);
    assert_eq!(r.asked(), Some("confirmed"));
    let id = r.flight();
    r.hear("第二封等我看一眼");
    r.answers(id, vec![click(100, 100)]);
    assert!(r.presses().is_empty() && r.questions() == 1, "{:?}", r.asked());
    let id = r.flight();
    r.answers(id, vec![click(100, 100)]);
    assert_eq!(r.presses(), ["click(100, 100)"], "whoever has read them may");
}

fn nothing() -> Action {
    Action::Wait { on: WaitFor::User }
}

#[tokio::test]
async fn what_was_agreed_to_is_not_done_twice_before_the_screen_answers() {
    let send = Action::Click { x: 400, y: 300 };
    let sent = |name: &str, changed: bool| {
        let mut r = rig(name);
        r.begins("把这条消息发出去");
        r.silence(800);
        let id = r.flight();
        r.reply(id, Action::AskConfirm { what: "发送消息".into(), then: vec![send.clone()] });
        r.a.on_guard(GuardEv::Confirm);
        assert_eq!(r.presses(), ["click(400, 300)"]);
        r.hands_done(changed);
        r
    };
    let mut r = sent("twice", false);
    let id = r.flight();
    r.answers(id, vec![Action::Click { x: 403, y: 298 }]);
    assert!(r.presses().is_empty() && r.log().contains(TOO_SOON), "{}", r.log());
    assert!(!r.a.flights.is_empty(), "it is asked what else to do");
    // the enter key would press the same button
    let id = r.flight();
    r.answers(id, vec![key("enter")]);
    assert!(r.presses().is_empty() && r.log().matches(TOO_SOON).count() >= 2, "{}", r.log());
    // another place, or later
    let id = r.flight();
    r.a.task.agreed[0].1 -= ANSWERED_BY;
    r.answers(id, vec![send.clone()]);
    assert_eq!(r.presses(), ["click(400, 300)"]);
    let mut r = sent("twice-beside", false);
    let id = r.flight();
    r.answers(id, vec![Action::Click { x: 600, y: 300 }]);
    assert_eq!(r.presses(), ["click(600, 300)"]);
    // the screen has answered: a login that ran out, for example
    let mut r = sent("twice-answered", true);
    let id = r.flight();
    r.answers(id, vec![send.clone()]);
    assert_eq!(r.presses(), ["click(400, 300)"]);
}

#[tokio::test]
async fn stop_and_done_clear_the_log() {
    let mut r = rig("stop");
    r.hear("打开记事本");
    let id = r.flight();
    r.a.on_guard(GuardEv::Stop);
    r.reply(id, Action::Click { x: 5, y: 5 });
    r.a.hears("然后");
    assert!(r.a.task.heard.is_empty() && r.presses().is_empty(), "leftover words of the stopped sentence are ignored");

    let mut r = rig("done");
    r.hear("打开记事本");
    let id = r.flight();
    r.reply(id, Action::Done);
    r.a.flights.clear();
    later(&mut r);
    assert!(r.a.task.heard.is_empty());

    let mut r = rig("spoken");
    r.hear("打开记事本");
    r.a.task.last_heard -= Duration::from_secs(1);
    r.hear("停。");
    r.silence(1000);
    assert!(r.a.task.heard.ends_with("停。") && !r.a.flights.is_empty(), "that is for the model to say");
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    assert!(r.a.task.finished.is_some() && r.presses().is_empty());
}

/// A task in which something has been typed, and the question that follows.
fn typed(name: &str) -> Rig {
    let mut r = rig(name);
    r.hear("在记事本里写上你好");
    let id = r.flight();
    r.answers(id, vec![Action::Type { text: "你好".into() }]);
    r.done(true);
    assert_eq!(r.asked(), Some("next step"));
    r
}

/// Let the time after which a finished task is forgotten go by.
fn later(r: &mut Rig) {
    let long = r.a.standby() + Duration::from_secs(1);
    r.a.task.finished = r.a.task.finished.map(|_| Instant::now() - long);
    r.a.touch -= long;
    r.silence(long.as_millis() as u64);
}

#[tokio::test]
async fn done_after_typing_ends_the_task() {
    let mut r = typed("typed");
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    assert!(r.a.task.finished.is_some(), "nothing was said since the question");
    r.silence(800);
    assert!(r.asked().is_none(), "and nobody looks again");
    later(&mut r);
    assert!(r.a.task.heard.is_empty() && r.a.task.steps.is_empty(), "the next task starts without the old words and steps");
    r.hear("打开计算器");
    let text = r.full();
    assert!(text.contains("打开计算器") && !text.contains("你好"), "{text}");
}

#[tokio::test]
async fn an_answer_after_typing_ends_the_task_and_can_be_shown_again() {
    let mut r = typed("typedreply");
    let id = r.flight();
    r.answers(id, vec![say_so("写好了，在第一行", true)]);
    assert!(r.a.task.finished.is_some());
    // our own look at the text does not take the task up again
    assert_eq!(r.wait_for_question(), Some("review"));
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    later(&mut r);
    assert!(r.a.task.heard.is_empty() && r.a.task.steps.is_empty() && r.marks() == ["r1"], "the answer can still be read");
    r.a.on_guard(GuardEv::Close("r1".into()));
    std::thread::sleep(Duration::from_millis(60));
    r.begins("刚才说的啥");
    let text = r.full();
    assert!(text.contains("写好了"), "{text}");
}

#[tokio::test]
async fn done_from_before_a_correction_does_not_end_the_task_but_a_later_one_does() {
    let mut r = typed("typedfix");
    let old = r.flight();
    r.hear("不对，写再见");
    r.reply(old, Action::Done);
    assert!(r.a.task.finished.is_none(), "decided before the correction");
    let id = r.flight();
    assert!(id != old && r.full().contains("不对，写再见"));
    r.answers(id, vec![Action::Type { text: "再见".into() }]);
    r.done(true);
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    assert!(r.a.task.finished.is_some());
}

#[tokio::test]
async fn words_that_may_belong_to_a_dictation_keep_the_task_going() {
    let mut r = typed("dictation");
    let id = r.flight();
    r.a.hears("吧");
    r.answers(id, vec![Action::Done]);
    assert!(r.a.task.finished.is_none(), "the model has not read that word yet");
    r.silence(800);
    let new = r.flight();
    assert!(new != id && r.a.flights[&new].known.heard == r.a.task.heard.len(), "it is asked again with it");
    r.answers(new, vec![Action::Done]);
    assert!(r.a.task.finished.is_some());
}

#[tokio::test]
async fn after_done_neither_answer_can_click() {
    for (winner, end_first) in [(0, true), (1, false)] {
        let mut r = rig(&format!("done-twice-{winner}"));
        r.hear("点一下中间");
        // the first one is silent for so long that the same is asked once more
        for f in r.a.flights.values_mut() {
            let ago = Duration::from_millis(r.a.cfg.model.hedge_ms + 100);
            (f.t0, f.heard_of) = (f.t0 - ago, f.heard_of - ago);
        }
        r.a.on_tick();
        let ids: Vec<_> = r.a.flights.keys().copied().collect();
        assert_eq!(ids.len(), 2);
        let (first, late) = (ids[winner], ids[1 - winner]);
        r.reply(first, Action::Done);
        assert!(r.a.task.finished.is_some());
        r.reply(first, Action::TakeNote { text: "已核对".into() });
        if end_first {
            r.end(first);
        }
        r.answers(late, vec![Action::Click { x: 90, y: 80 }]);
        if !end_first {
            r.reply(first, Action::Click { x: 120, y: 100 });
            r.end(first);
        }
        assert!(r.presses().is_empty(), "the task was already finished");
        assert_eq!(r.a.task.answers, 1, "only the winning answer was counted");
        assert_eq!(r.a.task.steps.iter().filter_map(|s| s.words.as_deref()).collect::<Vec<_>>(), ["已核对"]);
        assert!(r.a.flights.is_empty());
    }
}

#[tokio::test]
async fn after_done_a_sentence_tail_does_not_get_another_turn() {
    for parallel in [2, 1] {
        let mut r = rig(&format!("done-tail-{parallel}"));
        r.a.cfg.model.max_parallel = parallel;
        r.hear("点一下中间");
        let first = r.flight();
        r.hear("吧。");
        let last = r.flight();
        assert_eq!(first == last, parallel == 1);
        r.answers(first, vec![Action::Done]);
        assert!(r.a.task.finished.is_some());
        if last != first {
            r.reply(last, Action::Click { x: 90, y: 80 });
        }
        assert!(r.presses().is_empty() && r.asked().is_none(), "parallel = {parallel}");
    }
}

#[tokio::test]
async fn after_done_only_a_new_command_may_need_a_retry() {
    let disconnect = |r: &mut Rig, id| r.a.on_model(id, (1920, 1080), ModelEv::Failed("no network".into()));
    for overlap in [false, true] {
        let mut r = rig(&format!("done-retry-{overlap}"));
        r.a.cfg.model.max_parallel = 2;
        r.hear("点一下中间");
        let id = r.flight();
        r.reply(id, Action::Done);
        if !overlap {
            disconnect(&mut r, id);
            assert!(r.a.flights.is_empty() && r.a.task.again.is_none());
        }
        r.hear("再点右边");
        let next = r.flight();
        disconnect(&mut r, next);
        if overlap {
            r.end(id);
        }
        assert_eq!(r.asked(), Some("retry"));
        assert_eq!(r.a.flights.len(), 1);
    }
}

#[tokio::test]
async fn done_before_the_typing_shows_gets_another_look() {
    let mut r = rig("typing");
    r.hear("在记事本里写上你好");
    let id = r.flight();
    // both in one answer: the keys are still being pressed
    r.answers(id, vec![Action::Type { text: "你好".into() }, Action::Done]);
    assert!(r.a.task.finished.is_none() && r.a.acting.is_some());
    r.done(false);
    assert_eq!(r.asked(), Some("next step"), "the model sees what has become of it");
    assert!(r.log().contains("type_text(\"你好\") -> done") && !r.log().contains("changed"), "whether it helped is for the model to see: {}", r.log());
    let id = r.flight();
    r.answers(id, vec![Action::Type { text: "你好".into() }]);
    r.done(true);
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    assert!(r.a.task.finished.is_some());
}

#[tokio::test]
async fn what_the_model_notes_is_there_for_all_later_steps() {
    let mut r = rig("notes");
    r.hear("帮我查一下这个模型的推理强度");
    let step = |r: &mut Rig, all: Vec<Action>| {
        let id = r.flight();
        r.answers(id, all);
        r.hands_done(true);
    };
    let long = "settings page has no such entry, not in the model list either; ruled out: settings, about page. next: the config file under the user folder, then the provider's web site";
    step(&mut r, vec![Action::Click { x: 300, y: 400 }, Action::Task { name: Some("查推理强度".into()), lasting: false }]);
    step(&mut r, vec![Action::Hotkey { keys: "win+r".into() }, Action::TakeNote { text: long.into() }]);
    step(&mut r, vec![Action::Click { x: 900, y: 400 }]);
    let text = r.log();
    assert!(text.contains(&format!("take_note({long:?}) -> kept")), "whole, two steps later: {text}");
    assert!(text.contains("task(\"查推理强度\") -> ") && text.contains("hotkey(win+r) -> done"), "{text}");
    assert_eq!(r.a.task.acts(), 3, "they are no steps of the work");
}

#[tokio::test]
async fn a_task_without_any_effect_is_only_ended_by_the_model() {
    let mut r = rig("stuck");
    r.hear("点一下确定");
    for n in 0..45 {
        let id = r.flight();
        r.reply(id, Action::Click { x: 5 + 40 * n, y: 5 });
        r.done(false);
    }
    assert_eq!(r.presses().len(), 45);
    let id = r.flight();
    r.answers(id, vec![say_so("点了很多地方都没有反应", true)]);
    assert!(r.a.task.finished.is_some());
}

#[tokio::test]
async fn a_question_gets_an_answer_and_that_can_end_the_task() {
    let mut r = rig("reply");
    r.begins("这个页面里哪个模型最便宜");
    r.silence(800);
    let id = r.flight();
    r.answers(id, vec![say_so("最便宜的是 SDXL", false)]);
    assert!(r.a.task.finished.is_none());
    assert!(r.a.task.steps.last().unwrap().private, "the answer is not written to the log file");
    assert_eq!(r.wait_for_question(), Some("next step"), "the task goes on");
    let text = r.full();
    assert!(text.contains("reply \"r1\" (finished=false) -> shown to the user") && text.contains("\"r1\": white reply on dark, line 1 \"最便宜的是 SDXL\""), "{text}");
    let id = r.flight();
    r.answers(id, vec![say_so("每张图约 0.2 分钱", true)]);
    assert!(r.a.task.finished.is_some());
    assert_eq!(r.marks(), ["r1", "r2"], "both are on the screen");
    assert!(r.presses().is_empty(), "nothing was pressed for it");
}

fn say_so(text: &str, finished: bool) -> Action {
    Action::Reply { near: None, look: Look::default(), stay: Stay::Long, text: text.into(), finished }
}

fn label(id: &str, x: i32, y: i32, text: &str) -> Action {
    Action::Label { id: id.into(), x, y, with: None, look: Look::default(), stay: Stay::Keep, text: text.into() }
}

fn draw(id: &str, pen: Pen, points: &[(i32, i32)]) -> Action {
    Action::Draw { id: id.into(), pen, look: Look::default(), stay: Stay::Keep, text: String::new(), points: points.into() }
}

/// "怎么改分辨率": a circle, a label, and the user's turn.
fn teach(name: &str) -> Rig {
    let mut r = rig(name);
    r.hear("怎么改分辨率");
    let id = r.flight();
    r.answers(id, vec![draw("c1", Pen::Circle, &[(400, 300), (500, 340)]), label("t1", 520, 300, "先点这里"), Action::Wait { on: WaitFor::User }]);
    r
}

#[tokio::test]
async fn several_marks_of_one_answer_are_drawn_and_checked_once() {
    let mut r = teach("marks");
    assert_eq!(r.marks(), ["c1", "t1"]);
    assert!(r.log().contains("1. draw \"c1\", label \"t1\" -> done"), "{}", r.log());
    assert_eq!(r.a.task.acts(), 0, "drawing is no step of the task");
    assert!(r.asked().is_none(), "not before everything is written");
    assert_eq!(r.wait_for_question(), Some("review"));
    assert!(r.a.ink.watch.seen().settled_at.unwrap() < Instant::now());
    let text = r.a.marks_text(&r.a.store.latest().unwrap(), (1920, 1080));
    assert!(text.contains("\"t1\": white label on dark, line 1 \"先点这里\", from (520, 300) to ("), "{text}");
    assert!(r.a.notes(Reason::Review, false).contains("你的标注画好了"), "in the words of the user's own file");
    // it finds something to correct, and sees what has become of that
    let id = r.flight();
    r.answers(id, vec![Action::MoveMark { id: "t1".into(), x: 520, y: 380 }]);
    assert_eq!(r.wait_for_question(), Some("review"));
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    assert!(r.wait_for_question().is_none(), "until it says that all is well");
    assert_eq!(r.a.ink.watch.cover_at(530, 390).as_deref(), Some("t1"));
}

#[tokio::test]
async fn a_check_and_a_paused_task_can_draw_but_not_press() {
    let mut r = teach("onlymarks");
    r.wait_for_question();
    let id = r.flight();
    r.answers(id, vec![Action::Click { x: 450, y: 320 }]);
    assert!(r.presses().is_empty(), "a look at the marks does nothing else");
    assert!(r.wait_for_question().is_none());

    let mut r = rig("pausedmarks");
    r.hear("点一下确定然后告诉我结果");
    let id = r.flight();
    r.reply(id, Action::Click { x: 5, y: 5 });
    r.done(true);
    let id = r.flight();
    r.presses();
    r.a.on_guard(GuardEv::Takeover(Touch::Button, None));
    assert!(r.a.paused.is_some());
    r.a.on_model(id, (1920, 1080), ModelEv::Growing { action: label("t1", 300, 300, "已经") });
    r.a.on_guard(GuardEv::Takeover(Touch::Key, None));
    r.reply(id, label("t1", 300, 300, "已经好了"));
    r.reply(id, Action::Click { x: 50, y: 50 });
    r.end(id);
    assert!(r.presses().is_empty() && r.a.paused.is_some(), "the user has the mouse");
    assert_eq!(r.marks(), ["t1"], "but writing is in nobody's way");
}

#[tokio::test]
async fn after_drawing_nothing_is_pressed_without_a_new_look() {
    let mut r = rig("drawclick");
    r.hear("圈出保存按钮再点它");
    let id = r.flight();
    r.answers(id, vec![draw("c1", Pen::Circle, &[(400, 300), (500, 340)]), Action::Click { x: 450, y: 320 }]);
    assert!(r.presses().is_empty());
    assert_eq!(r.wait_for_question(), Some("next step"));
    let id = r.flight();
    assert_eq!(r.a.flights[&id].basis.marks, r.a.ink.watch.rev());
    r.reply(id, Action::Click { x: 450, y: 320 });
    assert_eq!(r.presses(), ["click(450, 320)"]);
    let step = r.a.acting.as_ref().and_then(|a| a.running).unwrap();
    r.a.on_executed(Outcome { step, kind: Kind::Covered("t1".into()), hurried: false, rested: false, drifted: false, notes: Default::default(), started: None, acted: Instant::now() });
    assert!(r.log().contains("your own mark \"t1\" lies over the target"), "{}", r.log());
    assert_eq!(r.asked(), Some("stale"));
}

#[tokio::test]
async fn marks_grow_while_the_answer_arrives_and_half_ones_do_not_stay() {
    let mut r = rig("grow");
    r.hear("这是什么");
    let id = r.flight();
    let part = |r: &mut Rig, a| r.a.on_model(id, (1920, 1080), ModelEv::Growing { action: a });
    part(&mut r, say_so("这是", false));
    part(&mut r, say_so("这是一张价", false));
    std::thread::sleep(Duration::from_millis(100));
    let first = r.a.ink.watch.seen().marks;
    assert_eq!((first.len(), first[0].text.as_str()), (1, "这是一张价"), "one text, not two");
    r.reply(id, say_so("这是一张价目表", false));
    part(&mut r, draw("u", Pen::Line, &[(1, 1), (90, 90)]));
    r.a.interrupt();
    std::thread::sleep(Duration::from_millis(100));
    let now = r.a.ink.watch.seen();
    assert_eq!(now.marks.iter().map(|m| (m.id.as_str(), m.text.as_str())).collect::<Vec<_>>(), [("r1", "这是一张价目表")], "the line was never finished");
    assert!(now.marks[0].area[..2] == first[0].area[..2], "it stays where it began");
    assert!(r.a.marking.is_none());
}

#[tokio::test]
async fn points_land_on_the_display_the_picture_shows() {
    let mut r = rig("second");
    r.a.store.push(second());
    r.a.on_tick();
    r.hear("这个怎么用");
    let id = r.flight();
    r.answers(id, vec![label("t1", 960, 540, "这里"), say_so("就是这里", true)]);
    let a = |i: usize| r.a.ink.watch.seen().marks[i].area;
    assert_eq!(a(0)[..2], [2560.0 + 1280.0, 249.0 + 720.0], "scaled up and moved over");
    assert!(a(1)[0] >= 2560.0 && a(1)[1] >= 249.0 && a(1)[2] <= 5120.0, "the free place is on it too: {:?}", a(1));
    let overlap = a(0)[0] < a(1)[2] && a(1)[0] < a(0)[2] && a(0)[1] < a(1)[3] && a(1)[1] < a(0)[3];
    assert!(!overlap, "and not on the label");
}

#[tokio::test]
async fn a_click_of_the_user_brings_the_next_step() {
    let mut r = teach("nextstep");
    r.wait_for_question();
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    // long after the task would have been forgotten
    r.a.task.ends();
    later(&mut r);
    assert_eq!(r.a.task.heard, "怎么改分辨率", "the marks still show the user what to do");
    // people talk meanwhile
    r.a.hears("晚上吃什么");
    r.a.on_guard(GuardEv::Takeover(Touch::Button, None));
    assert!(r.a.paused.is_none() && r.marks() == ["c1", "t1"], "a click pauses nothing and wipes nothing");
    let mut f = flat(1920, 1080, 200);
    crate::frame::tests::paint(&mut f, crate::frame::Rect { x0: 900, y0: 200, x1: 1500, y1: 900 }, 40);
    r.a.store.push(f);
    assert_eq!(r.wait_for_question(), Some("user clicked"));
    assert_eq!(r.a.task.heard, "怎么改分辨率", "talk that was not meant for us is not sent");
    assert!(r.a.notes(Reason::Clicked, false).contains("用户刚才自己动了手"));
    // the model is told which text a window may have opened under
    let hides = |r: &Rig, x0: i32| {
        let mut f = flat(1920, 1080, 200);
        crate::frame::tests::paint(&mut f, crate::frame::Rect { x0, y0: 200, x1: 1500, y1: 900 }, 40);
        r.a.marks_text(&f, (1920, 1080)).contains("so it may hide something now")
    };
    assert!(hides(&r, 510) && !hides(&r, 900));
    let id = r.flight();
    r.answers(id, vec![Action::Erase { id: "all".into() }, label("t2", 920, 400, "再选这一项"), Action::Wait { on: WaitFor::User }]);
    assert_eq!(r.marks(), ["t2"]);
    // a click that changes nothing on the screen costs nothing
    r.wait_for_question();
    r.a.flights.clear();
    r.a.on_guard(GuardEv::Takeover(Touch::Button, None));
    std::thread::sleep(REACTED);
    assert!(r.wait_for_question().is_none());
}

/// The user does one step after the other without a word, and is shown the next one each time.
#[tokio::test]
async fn whoever_follows_is_shown_one_step_after_the_other() {
    let mut r = rig("guided");
    r.hear("教我怎么改电脑的名字");
    let id = r.flight();
    // a short line below the button; what a line under words means is no pointing finger, so the user's turn has to be remembered
    r.answers(id, vec![label("t1", 520, 300, "点这里"), Action::Wait { on: WaitFor::Step }]);
    r.a.on_tick();
    assert_eq!(r.tag(), ("等待用户操作", true));
    assert_eq!(r.wait_for_question(), Some("review"));
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    assert!(r.a.task.finished.is_none() && r.a.task.step, "the marks are fine; that is not the end of it");
    for n in 0..8 {
        r.a.on_guard(GuardEv::Takeover(if n % 2 == 0 { Touch::Button } else { Touch::Key }, None));
        assert!(r.a.paused.is_none(), "it is the user's turn anyway");
        assert_eq!(r.wait_for_question(), Some("user clicked"), "{n}");
        let id = r.flight();
        r.answers(id, vec![label("t1", 520, 300 + 5 * n, "再点这里"), Action::Wait { on: WaitFor::Step }]);
        r.a.look = None; // it would look whether that can be read
    }
    r.a.on_guard(GuardEv::Takeover(Touch::Button, None));
    r.wait_for_question();
    let id = r.flight();
    r.answers(id, vec![Action::Erase { id: "all".into() }, Action::Done]);
    assert!(r.marks().is_empty() && r.a.task.finished.is_some() && !r.a.task.step);
    r.a.look = None;
    r.a.on_guard(GuardEv::Takeover(Touch::Button, None));
    assert!(r.a.look.is_none(), "and after that a click is just a click");
}

/// Somebody who types is asked about when they have stopped, not after every letter.
#[tokio::test]
async fn typing_is_looked_at_when_it_is_over() {
    let mut r = rig("typed-step");
    r.hear("教我怎么改电脑的名字");
    let id = r.flight();
    r.answers(id, vec![Action::Wait { on: WaitFor::Step }]);
    // long after the last word
    r.a.task.silence_looks = SILENCE_LOOKS;
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(700) {
        r.a.on_guard(GuardEv::Takeover(Touch::Key, None));
        r.a.on_tick();
        assert!(r.asked().is_none());
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(r.wait_for_question(), Some("user clicked"));
    assert!(t.elapsed() > Duration::from_millis(1500), "{:?}", t.elapsed());
}

#[tokio::test]
async fn marks_go_with_the_window_and_the_model_is_asked_only_when_that_fails() {
    use crate::track::tests::{load, window};
    let mut r = rig("follow");
    r.a.store.push(window("prices_down", (200, 100)));
    r.hear("哪个最便宜，指给我看");
    let id = r.flight();
    // the cheapest price, an arrow to it from its label, and an answer in a corner
    r.answers(id, vec![
        draw("c1", Pen::Circle, &[(848, 556), (916, 588)]),
        label("t1", 1200, 700, "就是这个"),
        draw("a1", Pen::Arrow, &[(1195, 710), (935, 580)]),
        say_so("飞白最便宜", false),
        Action::Wait { on: WaitFor::User },
    ]);
    assert_eq!(r.wait_for_question(), Some("review"));
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    let was = ["c1", "t1", "a1", "r1"].map(|m| r.area(m));
    // the user drags the window; the marks catch up without asking anybody
    let drag: Vec<Frame> = (1..6).map(|i| window("prices_down", (200 - 20 * i, 100 + 15 * i))).collect();
    for f in drag {
        r.a.store.push(Frame { at: Instant::now(), ..f });
        r.follow(40);
    }
    r.follow(1500);
    let now = ["c1", "t1", "a1", "r1"].map(|m| r.area(m));
    let by = |a: [i32; 4], x, y| [a[0] + x, a[1] + y, a[2] + x, a[3] + y];
    assert_eq!(now, [by(was[0], -100, 75), by(was[1], -100, 75), by(was[2], -100, 75), was[3]], "an answer stays where it is");
    assert!(r.asked().is_none());
    let text = r.a.marks_text(&r.a.store.latest().unwrap(), (1920, 1080));
    let line = |id: &str| text.lines().find(|l| l.contains(id)).unwrap().to_string();
    assert!(!line("\"t1\"").contains("has changed") && !text.contains("not there any more"), "it went along: {text}");
    assert!(line("\"r1\"").contains("has changed"), "the window has moved away from under it: {text}");
    // the window is closed: now somebody has to look
    let t = Instant::now();
    r.a.store.push(load("desktop"));
    assert_eq!(r.follow_until_asked(), Some("target lost"));
    assert!(t.elapsed() < Duration::from_millis(2500), "soon: {:?}", t.elapsed());
    let text = r.a.marks_text(&r.a.store.latest().unwrap(), (1920, 1080));
    assert!(text.lines().any(|l| l.contains("\"c1\"") && l.contains("What it pointed at is not there any more")), "{text}");
    let id = r.flight();
    r.reply(id, Action::Click { x: 100, y: 100 });
    assert!(r.presses().is_empty(), "it may only draw");
    r.answers(id, vec![Action::Wait { on: WaitFor::User }]);
    r.follow(1500);
    assert!(r.asked().is_none(), "asked once");
}

#[tokio::test]
async fn a_look_that_has_seen_the_loss_is_enough() {
    use crate::track::tests::{load, window};
    let mut r = rig("lostclick");
    r.a.store.push(window("prices_down", (200, 100)));
    r.hear("怎么看详情");
    let id = r.flight();
    r.answers(id, vec![draw("c1", Pen::Circle, &[(848, 556), (916, 588)]), Action::Wait { on: WaitFor::User }]);
    r.wait_for_question();
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    r.follow(200);
    // the click of the user leads to another page, and the model is shown that anyway
    r.a.on_guard(GuardEv::Takeover(Touch::Button, None));
    r.a.store.push(load("calendar"));
    assert_eq!(r.follow_until_asked(), Some("user clicked"));
    let id = r.flight();
    r.answers(id, vec![Action::Erase { id: "all".into() }, label("t2", 920, 400, "再选这一项"), Action::Wait { on: WaitFor::User }]);
    r.follow(1500);
    assert!(r.marks() == ["t2"]);
}

#[tokio::test]
async fn the_end_of_a_sentence_that_comes_late_is_no_new_request() {
    let mut r = teach("wipe");
    r.wait_for_question();
    r.a.flights.clear();
    r.hear("擦掉吧");
    let id = r.flight();
    r.answers(id, vec![Action::Erase { id: "all".into() }, Action::Done]);
    assert!(r.marks().is_empty() && r.a.task.finished.is_some() && r.a.flights.is_empty());
    r.hear("。");
    r.silence(800);
    assert!(r.a.task.finished.is_some() && r.a.flights.is_empty());
    r.a.task.steps.push(Step::plain(9, "type_text(\"走\")", "", Came::Done, "done"));
    r.hear("吧");
    assert_eq!(r.asked(), Some("speech"), "but it may belong to a dictation");
    r.a.stop_task("完成");
    r.hear("刚才说的啥");
    let text = r.full();
    assert!(text.contains("\"先点这里\""), "known although the task is over: {text}");
}

#[tokio::test]
async fn the_log_does_not_repeat_what_is_on_the_screen_but_every_change() {
    let mut r = rig("short");
    r.hear("哪个最便宜，圈出来");
    let id = r.flight();
    r.reply(id, Action::Scroll { x: 900, y: 500, down: true, notches: 3 });
    r.done(true);
    let id = r.flight();
    r.answers(id, vec![draw("c1", Pen::Circle, &[(400, 300), (500, 340)]), label("t1", 520, 300, "先看这里"), say_so("到目前为止是飞白", false)]);
    let mark = |r: &mut Rig, all: Vec<Action>| {
        let id = r.wait_for_question().map(|_| r.flight()).unwrap();
        r.answers(id, all);
    };
    let text = r.full();
    assert!(text.contains("2. draw \"c1\", label \"t1\" -> done\n3. reply \"r1\" (finished=false) -> shown to the user"), "{text}");
    assert_eq!((text.matches("先看这里").count(), text.matches("到目前为止是飞白").count()), (1, 1), "each text once: {text}");
    assert!(text.contains("line 1 \"先看这里\", from (520, 300) to ("), "{text}");
    // whatever the model or the user changes stays as it was done
    mark(&mut r, vec![Action::MoveMark { id: "t1".into(), x: 700, y: 360 }, Action::EditText { id: "r1".into(), line: 1, text: "最便宜的是飞白".into() }]);
    mark(&mut r, vec![draw("c1", Pen::Circle, &[(410, 310), (510, 350)])]);
    let text = r.full();
    for part in ["4. move_mark(\"t1\", 700, 360) -> done", "5. edit_text(\"r1\", line 1, \"最便宜的是飞白\") -> done", "6. draw(\"c1\", circle, (410, 310) (510, 350)) -> done"] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert!(text.contains("2. draw \"c1\", label \"t1\" -> done") && !text.contains("(400, 300)"), "the first try is outdated: {text}");
    // what is no longer there can only be found in the log and among the texts that are gone
    r.a.on_guard(GuardEv::Close("t1".into()));
    let text = r.full();
    assert!(text.contains("3. label(\"t1\", 520, 300, \"先看这里\") -> done"), "{text}");
    assert!(text.contains("the user closed your mark \"t1\": \"先看这里\" -> it is gone"), "{text}");
    assert!(text.contains("closed by the user: \"先看这里\""), "{text}");
    mark(&mut r, vec![Action::Erase { id: "all".into() }]);
    let text = r.full();
    assert!(text.contains("draw(\"c1\", circle, (410, 310) (510, 350)) -> done") && text.contains("erase(\"all\") -> done"), "a drawing that was wiped can be drawn again: {text}");
    assert!(text.contains("reply \"r1\" (finished=false)") && text.contains("\"最便宜的是飞白\""), "{text}");
}

#[tokio::test]
async fn a_text_the_user_closes_stays_closed() {
    let mut r = teach("close");
    let id = r.wait_for_question().map(|_| r.flight()).unwrap();
    r.a.on_guard(GuardEv::Close("t1".into()));
    assert_eq!(r.marks(), ["c1"], "only that one");
    assert!(r.a.paused.is_none() && r.a.look.is_none() && r.a.flights.contains_key(&id), "no takeover, no new look");
    assert!(r.log().contains("the user closed your mark \"t1\": \"先点这里\" -> it is gone"), "{}", r.log());
    // an answer about the picture from before
    r.answers(id, vec![label("t1", 520, 380, "先点这里")]);
    assert_eq!(r.marks(), ["c1"]);
    assert!(r.log().contains("skipped: the user has closed it"));
    assert!(r.a.marks_text(&r.a.store.latest().unwrap(), (1920, 1080)).contains("closed by the user: \"先点这里\""), "but it can be asked for");
    r.hear("刚才那句再给我看看");
    let id = r.flight();
    r.answers(id, vec![label("t1", 520, 380, "先点这里")]);
    assert_eq!(r.marks(), ["c1", "t1"], "asked for, it comes back");
}

#[tokio::test]
async fn marks_outlive_the_task_but_not_a_double_escape() {
    let mut r = rig("outlive");
    r.hear("哪个最便宜");
    let id = r.flight();
    r.answers(id, vec![say_so("飞白 Lite", true)]);
    r.wait_for_question();
    r.a.flights.clear();
    later(&mut r);
    assert!(r.a.task.heard.is_empty() && r.marks() == ["r1"], "the task is over, the answer can still be read");
    r.a.on_guard(GuardEv::Stop);
    std::thread::sleep(Duration::from_millis(60));
    assert!(r.marks().is_empty());
}

#[tokio::test]
async fn the_question_before_a_risky_step_is_on_the_screen() {
    let mut r = rig("question");
    r.hear("把这条消息发出去");
    let id = r.flight();
    r.reply(id, Action::AskConfirm { what: "发送这条消息".into(), then: vec![] });
    std::thread::sleep(Duration::from_millis(60));
    assert!(r.a.ink.watch.seen().marks[0].text.starts_with("需要确认：发送这条消息"));
    r.a.on_guard(GuardEv::Confirm);
    assert!(r.marks().is_empty() && r.a.ink.watch.seen().past.is_empty());
    let id = r.flight();
    assert_eq!(r.a.flights[&id].basis.marks, r.a.ink.watch.rev(), "its going is no reason to look again");
}

#[tokio::test]
async fn drawing_on_and_on_is_only_pointed_out() {
    let mut r = rig("onandon");
    r.hear("画点什么，再点一下保存");
    for n in 0..ONLY_LOOKING as i32 + 4 {
        assert_eq!(r.a.notes(Reason::NextStep, false).contains(&format!("你最近 {n} 次回答都没有动鼠标键盘")), n >= ONLY_LOOKING as i32, "{n}");
        let id = r.flight();
        r.answers(id, vec![label("t", 100 + n, 100, "又一笔")]);
        assert_eq!(r.area("t")[0], 100 + n, "it is drawn all the same");
        r.a.look.as_mut().unwrap().0 -= Duration::from_secs(5);
        std::thread::sleep(Duration::from_millis(30));
        r.wait_for_question();
        assert_eq!(r.asked(), Some("next step"));
        // people talking in the background do not start the count again
        r.a.hears("嗯");
    }
    let id = r.flight();
    r.reply(id, Action::Click { x: 100, y: 100 });
    r.done(true);
    assert_eq!(r.presses(), ["click(100, 100)"]);
    assert!(r.a.notes(Reason::NextStep, false).is_empty(), "a step is a new start");
}

#[tokio::test]
async fn silence_ends_no_task_that_has_a_name_or_was_taken_over() {
    let long = |r: &mut Rig| {
        r.a.drop_flights(|_| true);
        r.a.task.touched -= Duration::from_secs(3600);
        r.silence(3_600_000);
    };
    let begin = |name: &str, first: Vec<Action>| {
        let mut r = rig(name);
        r.hear("帮我查一下怎么申请");
        let id = r.flight();
        r.answers(id, first);
        r
    };
    let named = || Action::Task { name: Some("查申请方法".into()), lasting: false };
    let mut r = begin("silent-name", vec![named(), Action::Wait { on: WaitFor::User }]);
    // whom a word was for nobody knows, so it stays
    r.a.hears("你吃了吗");
    long(&mut r);
    assert_eq!((r.a.task.heard.as_str(), r.a.name.as_deref()), ("帮我查一下怎么申请你吃了吗", Some("查申请方法")));
    // the model has read it, and it is still the user's turn: the name stays, and nothing moves
    let id = r.flight();
    r.answers(id, vec![Action::Wait { on: WaitFor::User }]);
    r.a.task.silence_looks = SILENCE_LOOKS;
    long(&mut r);
    assert_eq!(r.a.bar().map(|b| (b.text, b.moves)), Some(("查申请方法".into(), false)));
    // where the model has not said whose turn it is, the strip goes after a while, and the task can still be gone on with
    r.a.task.resting = false;
    long(&mut r);
    assert!(r.a.bar().is_none() && r.a.name.is_some());
    // what is done in a moment is put away, and the model still knows of it
    let mut r = begin("silent-small", vec![Action::Click { x: 100, y: 100 }]);
    r.hands_done(true);
    let id = r.flight();
    r.answers(id, vec![Action::Wait { on: WaitFor::User }]);
    long(&mut r);
    assert!(r.a.task.heard.is_empty() && r.a.earlier().contains("怎么申请"));
    // the user has taken the mouse and reads
    let mut r = begin("silent-executor", vec![Action::Click { x: 100, y: 100 }]);
    r.hands_done(true);
    r.a.on_guard(GuardEv::Takeover(Touch::Button, None));
    r.a.hears("嗯嗯");
    long(&mut r);
    assert!(r.a.paused.is_some() && r.a.task.heard.starts_with("帮我查一下怎么申请"));
    r.a.paused.as_mut().unwrap().0 -= Duration::from_secs(2);
    r.hear("继续吧");
    assert!(r.a.paused.is_none() && r.asked().is_some(), "and it goes on where it was");
}

#[tokio::test]
async fn the_session_is_only_closed_when_nobody_is_there_and_nothing_is_going_on() {
    let mut r = rig("away");
    let away = Duration::from_secs(r.a.cfg.session.away_s + 1);
    let gone = |r: &mut Rig| {
        (r.a.last_voice, r.a.task.touched, r.a.task.last_heard) = (Instant::now() - away, Instant::now() - away, Instant::now() - away);
        r.a.on_tick();
    };
    r.hear("把这个装好");
    gone(&mut r);
    assert!(r.a.session.is_some(), "a question is on its way");
    let id = r.flight();
    r.a.task.screen_waits = WAIT_LOOKS + 1;
    r.a.flights.retain(|&i, _| i == id);
    r.answers(id, vec![Action::Wait { on: WaitFor::Screen }]);
    assert!(r.a.task.waiting.is_some());
    gone(&mut r);
    assert!(r.a.session.is_some(), "something on the screen is being waited for");
    r.a.stop_task("");
    r.a.last_voice = Instant::now();
    r.a.on_tick();
    assert!(r.a.session.is_some(), "somebody has just spoken");
    r.a.cfg.session.away_s = 0;
    gone(&mut r);
    assert!(r.a.session.is_some(), "never, if that is wanted");
    r.a.cfg.session.away_s = 1800;
    gone(&mut r);
    assert!(r.a.session.is_none());
}

/// In the exam he said this while it asked whether it may save the third contact. The 别 in it was taken for a no, and that ended the task.
/// Now no word does: whatever is no clear yes, a plain no as well, is for the model to understand.
#[tokio::test]
async fn a_remark_with_a_no_in_it_does_not_answer_the_question() {
    for (n, words) in ["第一个人的部门我自己改过了，你别动它", "不要"].into_iter().enumerate() {
        let mut r = rig(&format!("no-in-it-{n}"));
        r.hear("把五个人加到通讯录里");
        let id = r.flight();
        r.answers(id, vec![Action::AskConfirm { what: "保存何知秋到通讯录".into(), then: vec![] }]);
        r.hear(words);
        r.silence(1500);
        assert!(r.a.confirm.is_none());
        assert_eq!((r.asked(), r.a.task.finished.is_some(), r.presses().len()), (Some("speech"), false, 0), "{words}");
        assert!(r.a.task.steps.last().unwrap().result.contains(SOMETHING_ELSE));
    }
}

#[tokio::test]
async fn who_says_nothing_for_ten_seconds_has_not_said_yes() {
    let mut r = rig("no-answer");
    let asks = |r: &mut Rig, id: u64, what: &str| r.answers(id, vec![Action::AskConfirm { what: what.into(), then: vec![Action::Click { x: 400, y: 300 }] }]);
    let later = |r: &mut Rig, s: u64| {
        r.a.confirm.as_mut().unwrap().since -= Duration::from_secs(s);
        r.silence(s * 1000);
    };
    r.hear("把旧邮件删掉，再把邮件发给王明");
    let id = r.flight();
    asks(&mut r, id, "删除 3 封旧邮件");
    let q = r.a.face().question.unwrap();
    assert!(q.what == "删除 3 封旧邮件" && q.until - Instant::now() > Duration::from_secs(9));
    later(&mut r, 9);
    assert!(r.a.confirm.is_some() && r.asked().is_none());
    // whoever is just saying something is heard out
    r.a.coming = true;
    later(&mut r, 2);
    assert!(r.a.confirm.is_some());
    r.a.coming = false;
    r.silence(2000);
    // it counts as a no, nothing is done, and the model hears of it
    assert!(r.a.confirm.is_none() && r.presses().is_empty() && r.log().contains(NOT_IN_TIME));
    assert_eq!(r.asked(), Some("next step"));
    // the same is not asked again and again, but something else is
    let id = r.flight();
    asks(&mut r, id, "把邮件发给王明");
    assert!(r.a.confirm.is_some());
    later(&mut r, 11);
    let id = r.flight();
    asks(&mut r, id, "删除 3 封旧邮件");
    assert!(r.a.confirm.is_none() && r.a.task.resting && r.a.task.steps.last().unwrap().result == NOT_AGAIN);
    r.silence(20_000);
    assert!(r.presses().is_empty());
    // unless the user comes back to it
    r.hear("还是删掉吧");
    let id = r.flight();
    asks(&mut r, id, "删除 3 封旧邮件");
    assert!(r.a.confirm.is_some());
}

#[tokio::test]
async fn an_answer_to_the_question_is_weighed_when_it_is_complete() {
    let mut r = rig("patient");
    let ask = |r: &mut Rig| {
        r.hear("把邮件发给王明");
        let id = r.flight();
        r.answers(id, vec![Action::AskConfirm { what: "把邮件发给王明".into(), then: vec![] }]);
        r.a.confirm.as_mut().unwrap().since -= Duration::from_secs(8);
        r.a.task.touched -= Duration::from_secs(8);
        r.silence(8000);
        assert!(r.a.confirm.is_some() && r.asked().is_none() && r.presses().is_empty());
    };
    ask(&mut r);
    r.a.hears("确认");
    r.a.said_to_us(true);
    assert!(r.a.confirm.is_some(), "the word is weighed when it is complete");
    r.silence(500);
    assert!(r.a.confirm.is_none());
    assert_eq!(r.asked(), Some("confirmed"));
    r.a.stop_task("");
    // a short order may be the beginning of one, until nothing more comes
    ask(&mut r);
    r.hear("打开微信");
    assert!(r.a.confirm.is_some());
    r.silence(1000);
    assert!(r.a.confirm.is_none() && r.log().contains("the user did not confirm"));
    assert_eq!(r.asked(), Some("speech"));
}

#[tokio::test]
async fn what_cannot_be_reached_is_tried_again_later() {
    let mut r = rig("again");
    r.hear("点一下确定");
    r.a.task.silence_looks = SILENCE_LOOKS;
    for n in 1..=5 {
        let id = r.flight();
        r.a.on_model(id, (0, 0), ModelEv::Failed("no network".into()));
        assert_eq!((r.asked(), r.a.task.again.is_some()), if n <= 2 { (Some("retry"), false) } else { (None, true) }, "{n}");
        r.silence(700_000);
        assert_eq!(r.a.task.heard, "点一下确定");
        if n > 2 {
            r.a.task.again = Some(Instant::now());
            r.a.on_tick();
        }
        assert_eq!(r.asked(), Some("retry"));
    }
    // the line has been gone for longer than three quick tries
    r.a.reconnects = 3;
    r.a.drop_flights(|_| true);
    r.a.on_listen(ListenEv::Down { error: Some("no network".into()) });
    assert!(r.a.session.is_none() && r.a.reopen.is_some());
    r.a.task.touched -= Duration::from_secs(600);
    r.silence(600_000);
    assert_eq!(r.a.task.heard, "点一下确定", "the task is kept");
    // the user does not want it any more
    r.a.on_guard(GuardEv::Toggle);
    assert!(r.a.reopen.is_none() && r.a.session.is_none() && r.a.task.heard.is_empty());
    assert_eq!([1, 2, 5, 6, 30].map(|n| super::later(n).as_secs()), [2, 4, 32, 60, 60]);
}

#[tokio::test]
async fn texts_that_were_meant_to_stay_are_looked_at_again() {
    let begin = |name: &str, stay: Stay| {
        let mut r = rig(name);
        r.hear("哪个最便宜");
        let id = r.flight();
        r.answers(id, vec![Action::Reply { near: None, look: Look::default(), stay, text: "最便宜的是 SDXL".into(), finished: true }]);
        // the look whether it can be read
        assert_eq!(r.wait_for_question(), Some("review"));
        let id = r.flight();
        r.answers(id, vec![Action::Done]);
        later(&mut r);
        assert!(r.a.task.heard.is_empty(), "the task is over");
        r
    };
    let after = |r: &mut Rig, s: u64| {
        r.a.tidy.1 = Instant::now() - Duration::from_secs(s);
        r.silence(9000);
        r.asked()
    };
    let mut r = begin("tidy", Stay::Keep);
    assert_eq!(after(&mut r, 20), None);
    assert_eq!(after(&mut r, 31), Some("tidy up"));
    assert!(r.full().contains("stays until you erase it"), "{}", r.full());
    // the model lets it stand; pressing something is not up for debate
    let id = r.flight();
    r.answers(id, vec![Action::Click { x: 5, y: 5 }, Action::Wait { on: WaitFor::User }]);
    assert!(r.presses().is_empty());
    assert_eq!(after(&mut r, 31), None);
    assert_eq!(after(&mut r, 121), Some("tidy up"));
    let id = r.flight();
    r.answers(id, vec![Action::Erase { id: "r1".into() }]);
    assert!(r.marks().is_empty() && r.a.task.finished.is_none() && !r.a.task.engaged, "wiped, and that was no new task");
    assert!(r.a.bar().is_none());
    assert_eq!(after(&mut r, 1000), None, "twice is enough");
    // what goes by itself is left alone
    let mut r = begin("tidy-short", Stay::Long);
    assert_eq!(after(&mut r, 31), None);
}

#[tokio::test]
async fn an_administrator_window_is_a_fact_and_no_reason_to_stop() {
    let mut r = rig("admin");
    r.hear("点一下结束任务");
    let id = r.flight();
    r.answers(id, vec![Action::Click { x: 100, y: 100 }]);
    r.executor(Kind::Failed(OUT_OF_REACH), false);
    assert!(r.a.paused.is_none() && r.a.task.finished.is_none());
    assert!(r.log().contains("failed: the window there runs as administrator and this program does not"), "{}", r.log());
    assert_eq!(r.asked(), Some("not done"), "what to do about it is for the model to say");
}

// ---- something stays down ----

#[tokio::test]
async fn what_is_held_stays_down_from_one_answer_to_the_next() {
    let mut r = rig("hold");
    r.hear("按住 Ctrl 把这三个都选上");
    let g = r.a.generation.load(Ordering::Relaxed);
    for (n, a) in [Action::Hold { keys: "ctrl".into() }, Action::Click { x: 100, y: 100 }, Action::Click { x: 100, y: 200 }].into_iter().enumerate() {
        let id = r.flight();
        r.answers(id, vec![a]);
        r.executor(Kind::Done { changed: n > 0 }, false);
        assert_eq!(r.a.generation.load(Ordering::Relaxed), g, "the executor let go when this changes");
        assert_eq!(r.a.task.holding(), ["ctrl"]);
    }
    let f = r.a.store.latest().unwrap();
    assert!(r.a.state(&f, (1920, 1080)).contains("You still hold down ctrl."));
    // the program had to let go: a fact for the model and the user
    r.a.on_executed(Outcome { step: 0, kind: Kind::Failed(("everything held was let go: no further step came for 20 s", "已经松开")), hurried: false, rested: false, drifted: false, notes: Default::default(), started: None, acted: Instant::now() });
    assert!(r.a.task.holding().is_empty() && !r.a.state(&f, (1920, 1080)).contains("You still"));
    assert!(r.log().contains("release -> done by the program: everything held was let go"), "{}", r.log());
    // stopping it does change it
    r.a.stop_task(HOTKEY_STOP);
    assert!(r.a.generation.load(Ordering::Relaxed) > g);
}

#[tokio::test]
async fn after_the_stop_button_nothing_begins_before_the_user_speaks() {
    let mut r = teach("stopped");
    r.a.on_guard(GuardEv::Halt);
    assert_eq!(r.marks(), ["c1", "t1"], "what is written stays");
    r.a.deaf_until = Instant::now();
    r.a.tidy.1 = Instant::now() - Duration::from_secs(600);
    r.silence(9000);
    assert!(r.asked().is_none(), "tidying up starts nothing");
    r.hear("接着教我");
    assert_eq!(r.asked(), Some("speech"));
}

// ---- waiting for the screen ----

impl Rig {
    fn quiet_for(&mut self, d: Duration) {
        self.a.task.last_heard -= d;
        self.a.task.touched -= d;
        self.a.last_voice -= d;
        self.a.task.phrase_checked = true;
        self.a.task.silence_looks = SILENCE_LOOKS;
    }
    fn wait_answer(&mut self, on: WaitFor) {
        let id = self.flight();
        self.answers(id, vec![Action::Wait { on }]);
    }
    fn screen(&mut self, v: u8) {
        self.a.store.push(flat(1920, 1080, v));
    }
}

#[tokio::test]
async fn a_long_wait_outlasts_minutes_of_silence() {
    let mut r = rig("long-wait");
    r.hear("等它装完就打开");
    r.wait_answer(WaitFor::Screen);
    for _ in 0..WAIT_LOOKS {
        r.a.on(Ev::ScreenWaited(r.a.task.id));
        assert_eq!(r.asked(), Some("screen"));
        r.wait_answer(WaitFor::Screen);
    }
    assert!(r.a.task.waiting.is_some() && r.asked().is_none(), "from now on it is looked at now and then");
    // minutes of silence neither end the task nor the session
    r.quiet_for(Duration::from_secs(300));
    r.a.on_tick();
    assert!(r.a.session.is_some() && r.a.task.heard == "等它装完就打开" && r.asked().is_none());
    r.hear("现在打开它");
    let id = r.flight();
    r.answers(id, vec![Action::Click { x: 9, y: 9 }]);
    r.done(true);
    assert!(r.a.task.waiting.is_none() && r.a.task.screen_waits == 0);
}

#[tokio::test]
async fn a_long_wait_has_a_net_and_an_end() {
    let mut r = rig("wait-net");
    r.hear("等它装完就打开");
    r.a.task.screen_waits = WAIT_LOOKS;
    r.wait_answer(WaitFor::Screen);
    // only a screen that has changed is worth a look
    r.quiet_for(WAIT_NET * 2);
    r.a.task.waiting.as_mut().unwrap().0 -= WAIT_NET * 2;
    r.a.on_tick();
    assert_eq!(r.asked(), None);
    r.screen(90);
    r.a.on_tick();
    assert_eq!(r.asked(), Some("screen"), "also while it is still moving: a film or a game never comes to rest");
    r.wait_answer(WaitFor::Screen);
    // the next look comes later than the first
    r.screen(10);
    r.a.task.waiting.as_mut().unwrap().0 -= WAIT_NET;
    r.a.on_tick();
    assert_eq!(r.asked(), None);
    // and if nothing changes at all, the model says from time to time whether to wait on
    r.a.task.waiting.as_mut().unwrap().0 -= Duration::from_secs(r.a.cfg.session.wait_screen_s);
    r.quiet_for(Duration::from_secs(3600));
    r.a.on_tick();
    assert_eq!((r.asked(), r.a.task.heard.as_str()), (Some("screen"), "等它装完就打开"));
}

/// A game: the screen never stops moving, and the model says how soon it has to look again.
#[tokio::test]
async fn the_model_says_how_soon_it_looks_again_and_the_program_how_often() {
    let mut r = rig("looks-again");
    r.hear("帮我玩这个游戏");
    let store = r.a.store.clone();
    let on = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let going = on.clone();
    let h = std::thread::spawn(move || {
        let mut v = 0u8;
        while going.load(std::sync::atomic::Ordering::Relaxed) {
            v = v.wrapping_add(40);
            store.push(flat(1920, 1080, v));
            std::thread::sleep(Duration::from_millis(60));
        }
    });
    std::thread::sleep(Duration::from_millis(900));
    let after = |r: &mut Rig, ms: u64| {
        r.wait_answer(WaitFor::Again(ms));
        r.quiet_for(Duration::from_secs(60));
        assert_eq!(r.asked(), None);
        let t = Instant::now();
        assert_eq!(r.wait_for_question(), Some("screen"), "{ms}");
        t.elapsed().as_millis()
    };
    // many more times than it would be looked at with a mere wait, and always as soon
    for _ in 0..WAIT_LOOKS + 3 {
        let ms = after(&mut r, 400);
        assert!((390..700).contains(&ms), "{ms}");
    }
    assert!(r.a.task.screen_waits == 0 && r.a.task.waiting_since.elapsed() > Duration::from_secs(3), "all of it is one wait");
    // after half a minute without anything done the looks are two seconds apart, whatever the model says
    r.a.task.waiting_since -= Duration::from_secs(30);
    let ms = after(&mut r, 400);
    assert!((2100..2900).contains(&ms), "{ms}");
    // whatever is done makes it a new wait
    let id = r.flight();
    r.answers(id, vec![Action::Click { x: 9, y: 9 }]);
    r.done(true);
    assert_eq!(r.asked(), Some("next step"));
    let ms = after(&mut r, 400);
    assert!((390..700).contains(&ms), "{ms}");
    // new words are not kept waiting
    r.wait_answer(WaitFor::Again(60_000));
    r.hear("先停一下");
    assert!(r.asked().is_some() && r.a.task.waiting.is_none());
    // and a mere wait after it is what it always was
    r.wait_answer(WaitFor::Screen);
    assert!(r.a.task.look_in.is_none());
    on.store(false, std::sync::atomic::Ordering::Relaxed);
    h.join().unwrap();
}

#[tokio::test]
async fn nobody_looks_again_at_the_same_picture_or_after_the_stop() {
    let mut r = rig("looks-again-at-what");
    r.hear("帮我玩这个游戏");
    r.wait_answer(WaitFor::Again(200));
    std::thread::sleep(Duration::from_millis(400));
    r.a.on_tick();
    assert_eq!(r.asked(), None, "nothing at all has changed");
    r.screen(90);
    r.a.on_tick();
    assert_eq!(r.asked(), Some("screen"));
    r.wait_answer(WaitFor::Again(200));
    r.a.on_guard(GuardEv::Halt);
    r.screen(10);
    std::thread::sleep(Duration::from_millis(400));
    r.a.on_tick();
    assert_eq!(r.asked(), None);
}

#[tokio::test]
async fn a_live_that_only_listens_waits_no_longer_than_one_that_watches() {
    let mut r = rig("blind-net");
    r.hear("等它装完就打开");
    r.a.task.screen_waits = WAIT_LOOKS;
    r.wait_answer(WaitFor::Screen);
    assert!(r.a.task.waiting.is_some());
    r.quiet_for(WAIT_NET);
    r.a.task.waiting.as_mut().unwrap().0 -= WAIT_NET;
    r.screen(90);
    r.a.on_tick();
    assert_eq!(r.asked(), Some("screen"), "after five seconds, not after eighty");
}

/// In the middle of a long wait, some looks in.
fn long_wait(name: &str) -> Rig {
    let mut r = rig(name);
    r.hear("等它导完就打开");
    (r.a.task.screen_waits, r.a.task.silence_looks) = (WAIT_LOOKS + 1, SILENCE_LOOKS);
    r
}

#[tokio::test]
async fn what_happens_while_the_model_still_thinks_is_not_lost() {
    // the export ends right after the picture was taken, and the answer to that picture is to wait on
    let mut r = long_wait("over-while-thinking");
    r.screen(90);
    r.wait_answer(WaitFor::Screen);
    assert!(r.a.task.waiting.is_none(), "it is known already that the picture is out of date");
    assert!(r.next_look() < 1000);
    // the same once more: that quick look is only taken once, but then the screen stands still and is not what the model has seen
    r.screen(10);
    r.wait_answer(WaitFor::Screen);
    assert!(r.a.task.waiting.is_some());
    let t = Instant::now();
    assert_eq!(r.wait_for_question(), Some("screen"));
    assert!(t.elapsed() < Duration::from_millis(2200), "{:?}", t.elapsed());
}

#[tokio::test]
async fn a_screen_that_has_come_to_rest_is_looked_at_soon() {
    let mut r = long_wait("comes-to-rest");
    r.wait_answer(WaitFor::Screen);
    let waits = r.a.task.screen_waits;
    assert!(r.a.task.waiting.is_some());
    r.a.on_tick();
    assert_eq!(r.asked(), None, "nothing has changed");
    let look = |r: &mut Rig, v: u8| {
        r.screen(v);
        let t = Instant::now();
        while r.asked().is_none() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
            r.a.on_tick();
        }
        assert_eq!(r.asked(), Some("screen"));
        t.elapsed().as_millis()
    };
    let first = look(&mut r, 90);
    assert!((1500..2100).contains(&first), "{first}");
    r.wait_answer(WaitFor::Screen);
    let second = look(&mut r, 10);
    assert!((3000..3700).contains(&second), "it was for nothing, so it has to stand still for longer: {second}");
    r.wait_answer(WaitFor::Screen);
    assert_eq!(r.a.task.screen_waits, waits, "the net is no later for that");
    // and after a step it begins from the start
    r.a.task.stills = 9;
    r.a.ask(Reason::Screen);
    let id = r.flight();
    r.answers(id, vec![Action::Click { x: 9, y: 9 }]);
    r.done(true);
    assert_eq!((r.a.task.stills, r.a.task.screen_waits), (0, 0));
}

#[tokio::test]
async fn talk_makes_the_pauses_of_a_wait_no_longer() {
    let mut r = long_wait("talk-while-waiting");
    let waits = r.a.task.screen_waits;
    r.a.flights.clear();
    for why in [Reason::Meanwhile, Reason::Silence, Reason::Meanwhile] {
        r.a.ask(why);
        r.wait_answer(WaitFor::Screen);
        assert!(r.a.task.waiting.is_some() && r.a.task.screen_waits == waits, "{}", why.name());
    }
    r.a.ask(Reason::Screen);
    r.wait_answer(WaitFor::Screen);
    assert_eq!(r.a.task.screen_waits, waits + 1);
}

#[tokio::test]
async fn earlier_tasks_are_remembered() {
    let mut r = rig("earlier");
    for i in 0..10 {
        r.hear(&format!("打开第{i}个文件"));
        let id = r.flight();
        r.answers(id, vec![Action::Click { x: 9, y: 9 }, Action::TakeNote { text: format!("第{i}条") }]);
        r.done(true);
        let id = r.flight();
        r.answers(id, vec![Action::Done]);
        r.a.stop_task("完成");
    }
    assert_eq!(r.a.past.len(), EARLIER);
    let s = r.a.earlier();
    assert!(s.contains("打开第9个文件") && s.contains("打开第2个文件") && !s.contains("打开第1个文件"), "{s}");
    assert!(s.contains("第2条") && s.contains("第9条"), "notes stay: {s}");
    assert!(s.contains("click(9, 9) -> done") && s.contains("It was finished."), "{s}");
    // chatter is not kept
    r.a.hears("晚上吃什么");
    r.a.stop_task("闲聊");
    assert!(!r.a.earlier().contains("晚上"));
}

#[tokio::test]
async fn earlier_screens_can_be_seen_again_for_a_while() {
    let mut r = rig("look-back");
    let old = flat(1920, 1080, 20);
    let id = r.a.pages.keep(&old, "价格 - Chrome", Instant::now()).unwrap();
    r.hear("把刚才最便宜的那个记下来");
    assert!(r.a.pages.list(&r.a.store.latest().unwrap(), 0).contains("价格 - Chrome"));
    let f = r.flight();
    r.answers(f, vec![Action::LookBack { pages: vec![id, 77] }]);
    assert_eq!((r.asked(), r.a.task.back.len(), r.a.task.back_for), (Some("looked back"), 1, BACK_FOR - 1));
    // the same again brings nothing new, one that is not there fails; the pictures do not stay for ever
    let f = r.flight();
    r.answers(f, vec![Action::LookBack { pages: vec![id] }]);
    let f = r.flight();
    r.answers(f, vec![Action::LookBack { pages: vec![77] }]);
    assert!(r.log().contains("look_back(1) -> it is shown already") && r.log().contains("look_back(77) -> failed"), "{}", r.log());
    for i in 0..BACK_FOR as i32 {
        let f = r.flight();
        r.answers(f, vec![Action::Click { x: 100 * i, y: 9 }]);
        r.done(true);
    }
    assert!(r.a.task.back.is_empty());
}

// ---- several steps in one answer ----

fn click(x: i32, y: i32) -> Action {
    Action::Click { x, y }
}
fn text(t: &str) -> Action {
    Action::Type { text: t.into() }
}
fn key(k: &str) -> Action {
    Action::Hotkey { keys: k.into() }
}

impl Rig {
    /// What became of the step the executor were at.
    fn executor(&mut self, kind: Kind, hurried: bool) {
        let step = self.a.acting.as_ref().and_then(|a| a.running).expect("a step is running");
        self.a.on_executed(Outcome { step, kind, hurried, rested: false, drifted: false, notes: Default::default(), started: None, acted: Instant::now() });
    }
    fn questions(&self) -> usize {
        self.a.flights.values().filter(|f| !f.used).count()
    }
}

#[tokio::test]
async fn a_wait_at_the_end_brings_the_next_picture() {
    let mut r = rig("last-wait");
    r.hear("打开第一个结果");
    let id = r.flight();
    r.answers(id, vec![click(100, 100), Action::Wait { on: WaitFor::Screen }, click(500, 100)]);
    assert!(!r.a.next.last(), "something comes after the click");
    r.executor(Kind::Done { changed: true }, true);
    assert_eq!(r.questions(), 0, "not while it is waiting");
    r.executor(Kind::Done { changed: true }, false);
    assert_eq!(r.presses(), ["click(100, 100)", "wait(Screen)"], "what comes after the next picture is for the next answer");
    assert_eq!(r.asked(), Some("next step"));
    assert!(r.log().contains("wait(Screen) -> done"), "{}", r.log());
    // waiting for the user is no step
    let id = r.flight();
    r.answers(id, vec![click(100, 100), Action::Wait { on: WaitFor::User }]);
    r.executor(Kind::Done { changed: true }, false);
    assert_eq!((r.presses().len(), r.asked()), (1, Some("next step")));
}

impl Rig {
    /// How long it takes until the screen is looked at again, in ms.
    fn next_look(&mut self) -> u128 {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(4) {
            std::thread::sleep(Duration::from_millis(5));
            while let Ok(e) = self._ev.try_recv() {
                if matches!(e, Ev::ScreenWaited(_)) {
                    self.a.on(e);
                    assert_eq!(self.asked(), Some("screen"));
                    return t.elapsed().as_millis();
                }
            }
        }
        panic!("nobody looked again")
    }
}

/// Seen in real runs: the page was there before the model had said that it wants to wait for it. Nothing moved
/// after that, and the full 1.5 s were sat out.
#[tokio::test]
async fn what_came_while_the_model_was_thinking_is_looked_at_right_away() {
    let mut r = rig("came-meanwhile");
    r.hear("打开它");
    r.screen(90);
    std::thread::sleep(Duration::from_millis(300));
    r.wait_answer(WaitFor::Screen);
    let ms = r.next_look();
    assert!(ms < 300, "{ms} ms");
    // nothing new since that picture: as patient as before
    std::thread::sleep(Duration::from_millis(300));
    r.wait_answer(WaitFor::Screen);
    let ms = r.next_look();
    assert!((1400..2000).contains(&ms), "{ms} ms");
}

#[tokio::test]
async fn a_screen_that_is_still_changing_comes_to_rest_first() {
    let mut r = rig("changing");
    r.hear("打开它");
    r.screen(90);
    std::thread::sleep(Duration::from_millis(300));
    r.screen(120);
    r.wait_answer(WaitFor::Screen);
    std::thread::sleep(Duration::from_millis(60));
    r.screen(150);
    let ms = r.next_look();
    assert!((100..400).contains(&ms), "{ms} ms");
}

/// Something that turns while the page loads is no news.
#[tokio::test]
async fn what_moves_by_itself_does_not_end_the_wait() {
    let mut r = rig("spinner");
    let spin = |r: &Rig, n: u8| {
        let mut f = flat(1920, 1080, 200);
        crate::frame::tests::paint(&mut f, crate::frame::Rect { x0: 640, y0: 640, x1: 700, y1: 700 }, 20 + n * 20);
        r.a.store.push(f);
    };
    r.hear("打开它");
    for n in 0..10 {
        spin(&r, n);
        std::thread::sleep(Duration::from_millis(80));
    }
    r.wait_answer(WaitFor::Screen);
    let ms = r.next_look();
    assert!(ms > 1400, "{ms} ms");
}

/// The look that comes right away is one more, so that a slow page is waited for as long as before.
#[tokio::test]
async fn a_look_right_away_takes_nothing_from_the_patience() {
    let mut r = rig("patience");
    r.hear("打开它");
    r.screen(90);
    r.wait_answer(WaitFor::Screen);
    r.next_look();
    for _ in 0..WAIT_LOOKS {
        r.wait_answer(WaitFor::Screen);
        assert!(r.a.task.waiting.is_none());
        r.a.on(Ev::ScreenWaited(r.a.task.id));
    }
    r.wait_answer(WaitFor::Screen);
    assert!(r.a.task.waiting.is_some(), "from now on it is looked at now and then");
    // on a screen that is another one every time, only one look is extra
    let mut r = rig("patience-busy");
    r.hear("打开它");
    for n in 0..=WAIT_LOOKS as u8 {
        r.screen(90 + 20 * n);
        r.wait_answer(WaitFor::Screen);
        assert!(r.a.task.waiting.is_none(), "{n}");
        r.a.on(Ev::ScreenWaited(r.a.task.id));
    }
    r.screen(10);
    r.wait_answer(WaitFor::Screen);
    assert!(r.a.task.waiting.is_some());
}

/// An answer takes "ok" along, which is not meant for the program and is forgotten before the next look at the marks. The next word then grows
/// over the place up to which everything has been dealt with, which may be in the middle of a character.
#[tokio::test]
async fn words_after_forgotten_talk_are_new_whatever_their_length() {
    for new in ["这", "这个也点一下", "ab", "再点右边的那个按钮"] {
        let mut r = rig("forgotten");
        r.a.cfg.live.open_task = false;
        r.hear("点一下左边");
        let id = r.flight();
        r.answers(id, vec![click(100, 100)]);
        // it goes along with the next question, and that one leads to something
        r.a.hears("ok");
        r.hands_done(true);
        let id = r.flight();
        r.answers(id, vec![Action::Reply { near: None, look: Default::default(), stay: annotate::Stay::Keep, text: "点好了".into(), finished: true }]);
        r.a.task.silence_looks = SILENCE_LOOKS;
        r.a.task.last_heard = Instant::now() - Duration::from_secs(3);
        assert_eq!(r.wait_for_question(), Some("review"));
        assert_eq!(r.a.task.heard, "点一下左边");
        let id = r.flight();
        r.a.hears(new);
        r.a.said_to_us(true);
        assert_eq!(r.asked(), Some("speech"), "{new}: so they are asked about");
        assert_eq!(r.a.task.heard, format!("点一下左边{new}"));
        r.a.flights.remove(&id);
    }
}

/// The same for a question that is under way when the talk goes: its answer knows nothing of what is said afterwards.
#[tokio::test]
async fn a_question_that_knew_the_forgotten_talk_does_not_know_what_is_said_next() {
    for new in ["这", "ab", "再点右边"] {
        let mut r = rig("forgotten-flight");
        r.hear("点一下左边");
        r.a.flights.clear();
        r.a.hears("ok");
        r.a.ask(Reason::Silence);
        let id = r.flight();
        r.a.forget_talk();
        r.a.hears(new);
        r.a.said_to_us(true);
        assert_ne!(r.flight(), id, "{new}: nobody is looking at these words yet");
        r.reply(id, Action::Done);
        assert!(r.a.task.finished.is_none(), "{new}: they are still to be done");
    }
}

#[tokio::test]
async fn an_answer_is_sent_back_only_once_in_a_row_because_its_target_changed() {
    let mut r = rig("game");
    r.hear("点一下那个怪");
    let insists = |r: &mut Rig| -> Vec<bool> { r.jobs.try_iter().filter_map(|j| if let Job::Do { basis, .. } = j { Some(basis.insist) } else { None }).collect() };
    for _ in 0..2 {
        let id = r.flight();
        r.answers(id, vec![click(100, 100)]);
        assert_eq!(insists(&mut r), [false]);
        r.executor(Kind::Stale(crate::executor::TARGET_CHANGED), false);
        assert_eq!(r.asked(), Some("stale"));
        // a closer look in between does not use it up
        let id = r.flight();
        r.answers(id, vec![Action::LookCloser { parts: vec![] }]);
        // the next one is carried out, all of it
        let id = r.flight();
        r.answers(id, vec![Action::Move { x: 300, y: 300 }, click(310, 300), key("w")]);
        for _ in 0..3 {
            r.executor(Kind::Done { changed: true }, false);
        }
        assert_eq!(insists(&mut r), [true, true, true]);
    }
    let id = r.flight();
    r.answers(id, vec![click(500, 100)]);
    let step = r.a.acting.as_ref().unwrap().running.unwrap();
    r.a.on_executed(Outcome { step, kind: Kind::Done { changed: true }, hurried: false, rested: false, drifted: true, notes: Default::default(), started: None, acted: Instant::now() });
    assert!(r.log().contains("done; the target area had changed since your screenshot"), "{}", r.log());
    // any other reason is no reason to insist
    let id = r.flight();
    r.answers(id, vec![click(700, 100)]);
    r.executor(Kind::Stale(("another window came to the front", "换了窗口")), false);
    insists(&mut r);
    let id = r.flight();
    r.answers(id, vec![click(700, 100)]);
    assert_eq!(insists(&mut r), [false]);
}

#[tokio::test]
async fn the_hands_learn_that_a_pause_is_the_last_step() {
    let mut r = rig("last-pause");
    r.hear("打开第一个结果");
    let id = r.flight();
    r.reply(id, click(100, 100));
    r.reply(id, Action::Pause { ms: 1400 });
    r.executor(Kind::Done { changed: true }, true);
    assert!(!r.a.next.last(), "more may come");
    r.end(id);
    assert!(r.a.next.last(), "the pause is under way, and that was all");
    let step = r.a.acting.as_ref().unwrap().running.unwrap();
    r.a.on_executed(Outcome { step, kind: Kind::Done { changed: true }, hurried: false, rested: true, drifted: false, notes: Default::default(), started: None, acted: Instant::now() });
    assert!(r.log().contains("pause(1400) -> done; as the last step it did not go by its time"), "{}", r.log());
    // between two steps it is a pause like any other
    let id = r.flight();
    r.answers(id, vec![click(100, 100), Action::Pause { ms: 1400 }, click(500, 100)]);
    r.executor(Kind::Done { changed: true }, true);
    assert!(!r.a.next.last());
    r.executor(Kind::Done { changed: true }, false);
    assert!(r.a.next.last(), "the click is the last one");
}

#[tokio::test]
async fn after_a_pause_with_a_wait_it_is_enough_to_wait_again() {
    let mut r = rig("pause-wait");
    r.hear("打开第一个结果");
    let id = r.flight();
    r.answers(id, vec![click(100, 100), Action::Pause { ms: 1400 }, Action::Wait { on: WaitFor::Screen }]);
    assert!(!r.a.next.waits(), "the pause comes first");
    r.executor(Kind::Done { changed: true }, true);
    assert!(r.a.next.waits(), "the pause is under way, and only the wait is left");
    let step = r.a.acting.as_ref().unwrap().running.unwrap();
    r.a.on_executed(Outcome { step, kind: Kind::Done { changed: false }, hurried: false, rested: true, drifted: false, notes: Default::default(), started: None, acted: Instant::now() });
    assert!(r.log().contains("pause(1400) -> done; with only a wait after it, it did not go by its time"), "{}", r.log());
}

#[tokio::test]
async fn one_answer_can_press_several_targets() {
    let mut r = rig("row");
    r.hear("把这五个都点一遍");
    let id = r.flight();
    r.reply(id, click(100, 100));
    r.reply(id, click(300, 100));
    r.reply(id, Action::Task { name: Some("点数字".into()), lasting: false });
    assert_eq!(r.presses(), ["click(100, 100)"], "one after the other");
    assert_eq!(r.a.name.as_deref(), Some("点数字"), "the name is there at once");
    r.executor(Kind::Done { changed: true }, true);
    assert_eq!(r.presses(), ["click(300, 100)"], "without asking in between");
    // the executor are faster than the answer
    r.executor(Kind::Done { changed: false }, false);
    assert!(r.presses().is_empty() && r.questions() == 0, "the answer goes on");
    r.reply(id, click(500, 100));
    r.reply(id, click(700, 100));
    r.reply(id, click(900, 100));
    r.end(id);
    for x in [500, 700, 900] {
        assert_eq!((r.presses(), r.questions()), (vec![format!("click({x}, 100)")], 0));
        r.executor(Kind::Done { changed: x < 900 }, x < 900);
    }
    assert_eq!((r.asked(), r.questions()), (Some("next step"), 1), "one look for all five");
}

#[tokio::test]
async fn a_click_that_shows_nothing_does_not_cost_the_typing() {
    let mut r = rig("field");
    r.hear("在框里填收到");
    let id = r.flight();
    r.answers(id, vec![click(100, 100), text("收到"), key("enter")]);
    r.presses();
    r.executor(Kind::Done { changed: false }, true);
    assert_eq!(r.presses(), [text("收到").describe()]);
    r.executor(Kind::Done { changed: false }, false);
    assert_eq!(r.presses(), ["hotkey(enter)"]);
    r.executor(Kind::Done { changed: false }, false);
    assert_eq!(r.asked(), Some("next step"));
}

#[tokio::test]
async fn what_could_not_be_pressed_ends_the_row() {
    let mut r = rig("broken");
    r.hear("把这三个都点一遍");
    let id = r.flight();
    r.answers(id, vec![click(100, 100), click(300, 100), click(500, 100), text("好")]);
    r.executor(Kind::Done { changed: true }, true);
    r.presses();
    r.executor(Kind::Stale(("the target area changed", "变了")), false);
    assert!(r.presses().is_empty());
    assert_eq!(r.asked(), Some("stale"));
    let log = r.log();
    assert!(log.contains("click(500, 100), then type_text") && log.contains("not done: the step before could not be done"), "{log}");
}

#[tokio::test]
async fn the_users_hands_end_the_row() {
    let mut r = rig("row-hand");
    r.hear("把这三个都点一遍");
    let id = r.flight();
    r.answers(id, vec![click(100, 100), click(300, 100), click(500, 100)]);
    r.presses();
    r.a.on_guard(GuardEv::Takeover(Touch::Button, None));
    // this one was pressed already when it happened
    r.executor(Kind::Done { changed: true }, false);
    assert!(r.presses().is_empty(), "nothing more of it");
    assert!(r.log().contains("not done: the user spoke or took over"));
    assert_eq!(r.questions(), 0);
}

#[tokio::test]
async fn a_row_ends_where_a_look_or_the_users_word_is_needed() {
    let mut r = rig("closed");
    r.hear("写好了就发出去");
    let id = r.flight();
    r.answers(id, vec![text("你好"), Action::AskConfirm { what: "发送".into(), then: vec![] }, click(500, 100)]);
    r.executor(Kind::Done { changed: true }, true);
    assert_eq!(r.presses(), [text("你好").describe()], "what comes after the question is not done");
    let id = r.flight();
    r.answers(id, vec![Action::OpenApp { name: "记事本".into() }, Action::Pause { ms: 300 }, text("你好"), Action::Done]);
    for _ in 0..3 {
        r.executor(Kind::Done { changed: true }, false);
    }
    assert_eq!(r.presses(), ["open_app(\"记事本\")", "pause(300)", "type_text(\"你好\")"], "what can go together is for the model to say");
    assert!(r.a.task.finished.is_none() && r.questions() == 1, "but nothing is finished without a look");
    // a click that has to wait for a look at the marks takes with it what relies on it
    let id = r.flight();
    r.answers(id, vec![label("t", 700, 700, "这里"), click(100, 100), text("你好")]);
    assert!(r.presses().is_empty() && r.a.acting.is_none());
    assert_eq!(r.marks(), ["t"]);
}

#[tokio::test]
async fn an_answer_that_never_ends_does_not_hold_the_task_up() {
    let mut r = rig("tail");
    r.hear("点一下确定");
    let id = r.flight();
    r.reply(id, click(100, 100));
    r.hands_done(true);
    r.a.on_tick();
    assert_eq!(r.questions(), 0);
    let long_ago = Instant::now() - ROW_WAIT * 2;
    r.a.acting.as_mut().unwrap().idle = Some(long_ago);
    // a long text is still coming in
    r.a.flights.get_mut(&id).unwrap().alive = long_ago;
    r.a.on_model(id, (1920, 1080), ModelEv::Coming);
    r.a.on_tick();
    assert_eq!(r.questions(), 0);
    r.a.flights.get_mut(&id).unwrap().alive = long_ago;
    r.a.on_tick();
    assert_eq!(r.asked(), Some("next step"));
    r.presses();
    r.reply(id, click(300, 100));
    r.reply(id, Action::Done);
    assert!(r.presses().is_empty() && r.a.task.finished.is_none(), "too late, the next question is out");
    let id = r.flight();
    r.reply(id, click(500, 100));
    assert_eq!(r.presses().len(), 1);
}

#[tokio::test]
async fn a_long_text_is_waited_for_where_nobody_else_can_be_asked() {
    let mut r = rig("tail-alone");
    r.a.cfg.model.max_parallel = 1;
    r.hear("写一封请假信");
    let id = r.flight();
    r.reply(id, click(100, 100));
    r.presses();
    r.hands_done(true);
    // not one letter for two seconds
    let ago = Instant::now() - Duration::from_secs(2);
    r.a.acting.as_mut().unwrap().idle = Some(ago);
    r.a.flights.get_mut(&id).unwrap().alive = ago;
    r.a.on_tick();
    assert!(r.a.acting.is_some() && !r.a.dirty);
    r.reply(id, text("尊敬的王老师：我明天要去医院"));
    assert_eq!(r.presses(), [text("尊敬的王老师：我明天要去医院").describe()], "it is not written a second time");
    r.hands_done(true);
    r.end(id);
    assert_eq!((r.asked(), r.questions()), (Some("next step"), 1));
    // one that hangs is given up all the same
    let id = r.flight();
    r.reply(id, click(300, 100));
    r.hands_done(true);
    let ago = Instant::now() - ROW_WAIT_ALONE * 2;
    r.a.acting.as_mut().unwrap().idle = Some(ago);
    r.a.flights.get_mut(&id).unwrap().alive = ago;
    r.a.on_tick();
    assert!(r.a.acting.is_none());
}

#[tokio::test]
async fn the_same_place_several_times_if_one_answer_says_so() {
    let mut r = rig("plus");
    r.hear("加号点四下");
    let id = r.flight();
    r.answers(id, vec![click(100, 100); 4]);
    for _ in 0..4 {
        assert_eq!(r.presses().len(), 1);
        r.executor(Kind::Done { changed: true }, false);
    }
    assert!(r.a.task.steps.iter().all(|s| s.result == "done"), "four times is what it wanted: {}", r.log());
    // one that was not pressed at all does not count
    let id = r.flight();
    r.reply(id, click(100, 100));
    r.executor(Kind::Stale(("the target area changed", "变了")), false);
    r.presses();
    let id = r.flight();
    r.reply(id, click(100, 100));
    assert_eq!(r.presses().len(), 1);
    r.done(true);
    assert_eq!(r.a.task.steps.last().unwrap().result, "done; you have pressed at this place 5 times now");
}

/// Function calls the way they come from OpenAI, piece by piece: (milliseconds after the one before, event).
fn stream(calls: &[(&str, Value)], first: u64) -> Vec<(u64, Value)> {
    static ANSWERS: AtomicU64 = AtomicU64::new(1);
    let n = ANSWERS.fetch_add(1, Ordering::Relaxed);
    let mut out = vec![(first, json!({"type": "response.created", "response": {"id": format!("resp_{n}")}}))];
    // what the executor do comes as one list
    let mut all: Vec<(&str, Value)> = vec![];
    for (name, args) in calls {
        // a list of steps may also be given as it is
        if *name == ACT || crate::action::draws(name) || ends_the_answer(name) {
            all.push((name, args.clone()));
            continue;
        }
        let mut step = serde_json::Map::from_iter([("do".to_string(), json!(name))]);
        step.extend(args.as_object().unwrap().clone());
        match all.last_mut() {
            Some((ACT, list)) => list["steps"].as_array_mut().unwrap().push(json!(step)),
            _ => all.push((ACT, json!({"steps": [step]}))),
        }
    }
    for (i, (name, args)) in all.iter().enumerate() {
        let took = args["steps"].as_array().map_or(200, |s| 60 * s.len() as u64);
        let (id, args) = (format!("fc_{n}_{i}"), args.to_string());
        let item = json!({"type": "function_call", "id": id, "call_id": format!("call_{n}_{i}"), "name": name, "arguments": ""});
        out.push((0, json!({"type": "response.output_item.added", "output_index": i, "item": item})));
        let pieces: Vec<String> = args.chars().collect::<Vec<_>>().chunks(3).map(|c| c.iter().collect()).collect();
        let ms = took / pieces.len() as u64;
        out.extend(pieces.iter().map(|d| (ms, json!({"type": "response.function_call_arguments.delta", "item_id": id, "output_index": i, "delta": d}))));
        out.push((0, json!({"type": "response.function_call_arguments.done", "item_id": id, "output_index": i, "arguments": args})));
        out.push((0, json!({"type": "response.output_item.done", "output_index": i, "item": item})));
    }
    let usage = json!({"input_tokens": 5800, "input_tokens_details": {"cached_tokens": 0}, "output_tokens": 28 * calls.len()});
    out.push((20, json!({"type": "response.completed", "response": {"id": format!("resp_{n}"), "service_tier": "fast", "usage": usage}})));
    out
}

type Script = Arc<std::sync::Mutex<VecDeque<Vec<(&'static str, Value)>>>>;

/// Stands in for OpenAI: every question with a picture gets the next answer of the script, any other one is told to wait.
/// Returns its address, and the questions with a picture as they come in.
async fn pretend_openai(script: Script) -> (String, mpsc::UnboundedReceiver<Value>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = server.accept().await {
            let (script, tx) = (script.clone(), tx.clone());
            tokio::spawn(async move {
                let (mut buf, mut piece) = (vec![], vec![0; 65536]);
                let body = loop {
                    let n = s.read(&mut piece).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&piece[..n]);
                    let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                    let head = String::from_utf8_lossy(&buf[..at]).to_lowercase();
                    let len: usize = head.split("content-length:").nth(1).and_then(|l| l.lines().next()?.trim().parse().ok()).unwrap_or(0);
                    if buf.len() >= at + 4 + len {
                        break serde_json::from_slice::<Value>(&buf[at + 4..]).unwrap_or_default();
                    }
                };
                let looks = body["input"].is_array();
                let next = if looks { script.lock().unwrap().pop_front() } else { None };
                if looks {
                    let _ = tx.send(body);
                }
                let answer = stream(&next.unwrap_or_else(|| vec![("wait", json!({"for": "user"}))]), 850);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n").await;
                for (ms, event) in answer {
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                    if s.write_all(format!("data: {event}\n\n").as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (url, rx)
}

/// The real hand on a pretend desktop with a keypad.
fn with_a_hand(r: &mut Rig, closer: Option<crate::executor::Closer>) -> Arc<Sim> {
    with_a_hand_on(r, "keypad", closer)
}

/// The same on this desktop.
fn with_a_hand_on(r: &mut Rig, desktop: &str, closer: Option<crate::executor::Closer>) -> Arc<Sim> {
    let ms = Duration::from_millis;
    let sim = Sim::load(&std::path::Path::new("testdata/sim").join(format!("{desktop}.json")), None, r.a.store.clone(), r.a.log.clone()).unwrap();
    r.a.opts.sim = Some(sim.clone());
    let jobs = std::mem::replace(&mut r.jobs, channel().1);
    let executor = crate::executor::Executor {
        body: Box::new(crate::input::DryInput { sim: Some(sim.clone()) }),
        tip: Default::default(),
        marks: r.a.ink.watch.clone(),
        lease: Default::default(),
        still: ms(50),
        patience: ms(2000),
        store: r.a.store.clone(),
        speed: crate::config::Speed::Fast,
        paces: (&crate::config::Mouse::default()).into(),
        letter: 3,
        elsewhere: {
            let (view, sim) = (r.a.view.clone(), sim.clone());
            Box::new(move || view.keys_elsewhere(sim.in_front()).is_some())
        },
        half: false,
        settle: Settle { first: ms(350), quiet: ms(150), max: ms(1500) },
        stroke: ms(60),
        generation: r.a.generation.clone(),
        reserved: vec![],
        aimed: None,
        practice: false,
        last_press: Instant::now(),
        hurried: false,
        rested: false,
        drifted: false,
        notes: Default::default(),
        next: r.a.next.clone(),
        follows: false,
        behind: 0,
        grip: Default::default(),
        search: false,
        short: false,
        closer,
        look: None,
    };
    let tx = r.a.tx.clone();
    std::thread::spawn(move || executor.run(jobs, move |o| drop(tx.send(Ev::Executed(o)))));
    sim
}

/// The whole way but for the microphone: real executor on the pretend desktop, and answers that come over the wire the way OpenAI sends
/// them, as slowly as measured: 850 ms for the first step, and about 13 tokens of 5 ms each for every further one.
/// Seconds to the goal and the number of questions needed for the steps.
/// Multi-step tests account for the final result report separately.
async fn keypad(name: &str, per_answer: usize, session: bool) -> (f64, usize) {
    keypad_with(name, per_answer, session, &[], None).await
}

/// `last`: what the model writes after the steps of each answer.
/// `gaps`: how long the hand waits before asking again, once it knows how the answer ends.
async fn keypad_with(name: &str, per_answer: usize, session: bool, last: &[(&'static str, Value)], mut gaps: Option<&mut Vec<Duration>>) -> (f64, usize) {
    const AT: [(i32, i32); 6] = [(740, 435), (970, 435), (1200, 435), (740, 575), (970, 575), (1200, 575)];
    let ms = Duration::from_millis;
    let mut r = rig(name);
    let sim = with_a_hand(&mut r, None);
    // the places are measured on a sharp picture
    let k = |v: i32| if session { (v * 600 + 540) / 1080 } else { v };
    let press = |(x, y): (i32, i32)| ("click", json!({"x": k(x), "y": k(y)}));
    let mut todo: Vec<(&'static str, Value)> = [3, 1, 6, 2, 5, 4].iter().map(|&n: &usize| press(AT[n - 1])).collect();
    todo.extend([press((860, 726)), ("type_text", json!({"text": "收到"})), ("hotkey", json!({"keys": "enter"}))]);
    let script: Script = Arc::new(std::sync::Mutex::new(todo.chunks(per_answer).map(|c| [c, last].concat()).collect()));
    let mut questions = if session {
        // When timing the pauses, a second request must not take the next step of the script.
        let first = if gaps.is_some() {
            r.a.cfg.model.hedge_ms = 30_000;
            30
        } else {
            850
        };
        r.on_a_line(move |_| Some(stream(&script.lock().unwrap().pop_front().unwrap_or_else(waits), first))).await
    } else {
        let (url, questions) = pretend_openai(script).await;
        r.with_model(url, None);
        questions
    };
    r.hear("按顺序点一遍");
    // one question at a time, or the answers would be handed out twice
    r.a.task.silence_looks = SILENCE_LOOKS;
    let mut ready = Instant::now();
    let (t0, mut asked, mut took) = (Instant::now(), 0, None);
    let mut checked = false;
    // a little longer, for the end of the last answer
    while took.is_none_or(|t: Duration| t0.elapsed() < t + ms(200)) && t0.elapsed() < Duration::from_secs(30) {
        while let Ok(e) = r._ev.try_recv() {
            if let Some(gaps) = &mut gaps {
                // The press and the last bytes of the answer can arrive in either order.
                // Stop at the next request, before encoding its picture or waiting for its answer.
                match &e {
                    Ev::Executed(o) => ready = ready.max(o.acted),
                    Ev::Model(_, _, ModelEv::End { .. }) => ready = Instant::now(),
                    Ev::Model(id, _, ModelEv::Call { action: Action::Click { .. } | Action::Type { .. } | Action::Hotkey { .. }, .. }) => {
                        let f = &r.a.flights[id];
                        if f.why == Reason::NextStep {
                            gaps.push(f.t0.saturating_duration_since(ready));
                        }
                    }
                    _ => {}
                }
            }
            if matches!(e, Ev::Executed(_) | Ev::Model(..)) {
                r.a.on(e);
            }
        }
        while let Ok(q) = questions.try_recv() {
            assert_eq!(q["parallel_tool_calls"], true);
            assert_eq!(q["type"] == "response.create", session);
            // The final Enter changes the simulated screen before its outcome is delivered.
            // A fast connection may already report that result during the 200 ms grace period.
            if per_answer > 1 && reports_enter(&q, session) {
                assert_eq!(sim.state(), "k_ok");
                assert_eq!(asked, 9 / per_answer);
                assert!(!checked, "duplicate post-goal request");
                checked = true;
            } else {
                asked += 1;
            }
        }
        if sim.state() == "k_ok" {
            took.get_or_insert(t0.elapsed());
        } else {
            r.a.on_tick();
        }
        tokio::time::sleep(ms(2)).await;
    }
    assert_eq!(sim.state(), "k_ok", "{}\n{}", r.log(), r.written());
    if per_answer > 1 {
        assert_eq!(r.a.rows, vec![per_answer; 9 / per_answer], "the count of steps is what the model sent");
        println!("{name}: {asked} step requests, {} result reports", checked as usize);
    }
    (took.expect("it got there").as_secs_f64(), asked)
}

fn reports_enter(q: &Value, session: bool) -> bool {
    if session {
        outputs(q).iter().any(|result| result.ends_with("hotkey -> done"))
    } else {
        texts(q).lines().any(|line| line.ends_with("hotkey(enter) -> done"))
    }
}

#[test]
fn only_the_final_successful_hotkey_is_a_keypad_follow_up() {
    let result = |s: &str| json!({"input":[{"type":"function_call_output","output":s}]});
    assert!(reports_enter(&result("click, type_text, hotkey -> done"), true));
    assert!(!reports_enter(&result("click, click, click -> done"), true));
    assert!(!reports_enter(&result("hotkey -> failed"), true));
    let prompt = |s: &str| json!({"input":[{"content":[{"text":s}]}]});
    assert!(reports_enter(&prompt("9. hotkey(enter) -> done\n"), false));
    assert!(!reports_enter(&prompt("9. hotkey(enter) -> started"), false));
}

/// Nothing waits for the end of a pause that nothing comes after, or only a wait.
#[tokio::test]
async fn a_pause_at_the_end_of_every_answer_costs_next_to_nothing() {
    async fn between_steps(name: &str, last: &[(&'static str, Value)]) -> Duration {
        let mut gaps = vec![];
        let (_, asked) = keypad_with(name, 1, true, last, Some(&mut gaps)).await;
        assert!(asked >= 9);
        assert_eq!(gaps.len(), 8, "{name}: {gaps:?}");
        gaps.iter().sum()
    }
    let plain = between_steps("keypad-plain", &[]).await;
    let (pause, wait) = (("pause", json!({"ms": 1200})), ("wait", json!({"for": "screen"})));
    for (name, last) in [("keypad-pause", vec![pause.clone()]), ("keypad-wait", vec![wait.clone()]), ("keypad-pause-wait", vec![pause, wait])] {
        let elapsed = between_steps(name, &last).await;
        println!("{name}: {elapsed:?} between steps, without it {plain:?}");
        assert!(elapsed < plain + Duration::from_secs(3), "{name}: {elapsed:?} between steps, without it {plain:?}");
    }
}

#[tokio::test]
async fn six_numbers_and_a_field_take_one_answer() {
    for session in [false, true] {
        let (s, asked) = keypad(if session { "keypad-line" } else { "keypad-row" }, 9, session).await;
        println!("nine steps in one answer: {s:.1} s");
        assert_eq!(asked, 1);
        assert!(s < 5.0, "{s}");
    }
}

/// Three steps an answer: the conversation goes on from each of them, with what became of its steps.
#[tokio::test]
async fn six_numbers_and_a_field_take_three_answers() {
    let (s, asked) = keypad("keypad-three", 3, true).await;
    println!("nine steps in three answers: {s:.1} s");
    assert_eq!(asked, 3);
    assert!(s < 9.0, "{s}");
}

/// For comparison, the same with one step an answer.
#[tokio::test]
#[ignore]
async fn six_numbers_one_by_one() {
    let (s, asked) = keypad("keypad-single", 1, true).await;
    println!("nine steps in {asked} answers: {s:.1} s");
}

// ---- one long conversation ----

fn waits() -> Vec<(&'static str, Value)> {
    vec![("wait", json!({"for": "user"}))]
}

fn texts(q: &Value) -> String {
    let all = q["input"].as_array().unwrap().iter().filter_map(|i| i["content"].as_array()).flatten();
    all.filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n")
}

fn pictures(q: &Value) -> usize {
    let all = q["input"].as_array().unwrap().iter().filter_map(|i| i["content"].as_array()).flatten();
    all.filter(|c| c["type"] == "input_image").count()
}

/// The answer says that the conversation was so long by then.
fn as_long_as(events: &mut [(u64, Value)], tokens: u64) {
    if let Some(end) = events.iter_mut().find(|e| e.1["type"] == "response.completed") {
        end.1["response"]["usage"]["input_tokens"] = json!(tokens);
    }
}

/// What became of the function calls of the answer before.
fn outputs(q: &Value) -> Vec<&str> {
    q["input"].as_array().unwrap().iter().filter(|i| i["type"] == "function_call_output").map(|i| i["output"].as_str().unwrap()).collect()
}

impl Rig {
    fn with_model(&mut self, url: String, line: Option<crate::conversation::Line>) {
        let old = self.a.vision.clone();
        // the program adds the end of the address by itself
        let provider = crate::config::Provider { url: url.trim_end_matches("responses").into(), ..self.a.cfg.provider.clone() };
        let case = Case { small: line.is_some(), ..old.case };
        self.a.vision = Arc::new(Vision { http: old.http.clone(), auth: Auth::Key(Key::fake("test")), provider, quality: 85, prompts: old.prompts.clone(), case, line });
    }

    /// Talk to a stand-in for OpenAI that answers over a line. Questions without a picture find nobody.
    async fn on_a_line(&mut self, reply: impl Fn(&Value) -> Option<Vec<(u64, Value)>> + Send + Sync + 'static) -> mpsc::UnboundedReceiver<Value> {
        let (url, questions) = crate::conversation::tests::stand_in(reply).await;
        let line = crate::conversation::Line::new(&url, Auth::Key(Key::fake("test")), self.a.log.clone());
        crate::conversation::tests::connected(&line).await;
        self.with_model("http://127.0.0.1:9/".into(), Some(line));
        questions
    }

    /// Let things happen, with executor that do every step at once, until this is the case. Returns what they did.
    async fn until(&mut self, what: &str, is: impl Fn(&Rig) -> bool) -> Vec<String> {
        self.until_with(what, is, |_| true).await
    }

    /// The same; `changes`: whether anything on the screen is seen to change after this step.
    async fn until_with(&mut self, what: &str, is: impl Fn(&Rig) -> bool, changes: impl Fn(&str) -> bool) -> Vec<String> {
        let (t0, mut did) = (Instant::now(), vec![]);
        while !is(self) {
            if t0.elapsed() > Duration::from_secs(8) {
                panic!("{what} never came\n{}\n{}", self.log(), self.written());
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
            while let Ok(e) = self._ev.try_recv() {
                if matches!(e, Ev::Model(..)) || self.a.vision.case.lines && matches!(e, Ev::ScreenWaited(_)) {
                    self.a.on(e);
                }
            }
            for action in self.presses() {
                self.hands_done(changes(&action));
                did.push(action);
            }
            self.a.on_tick();
        }
        did
    }

    /// The log file.
    fn written(&self) -> String {
        let files = std::fs::read_dir(&self.dir).unwrap().filter_map(|f| f.ok());
        let run = files.map(|f| f.path()).find(|p| p.to_string_lossy().contains("run-")).unwrap();
        std::fs::read_to_string(run).unwrap()
    }

    fn tag(&self) -> (&str, bool) {
        self.a.bar.as_ref().map_or(("", false), |t| (t.text.as_str(), t.stop))
    }
}

/// A script for the line: answers by what the question says. The first rule whose words are in it counts, each only once.
/// Like OpenAI it insists on hearing what became of every function call of the answer the question goes on from.
fn rules(all: Vec<(&'static str, Vec<(&'static str, Value)>)>) -> impl Fn(&Value) -> Option<Vec<(u64, Value)>> + Send + Sync + 'static {
    let state = std::sync::Mutex::new((all, std::collections::HashMap::<String, Vec<String>>::new(), std::collections::HashMap::<String, u64>::new()));
    move |q| {
        let (text, mut s) = (texts(q), state.lock().unwrap());
        let told: Vec<_> = q["input"].as_array().unwrap().iter().filter_map(|i| i["call_id"].as_str()).collect();
        match q["previous_response_id"].as_str() {
            Some(p) => assert_eq!(told, s.1[p], "every call of {p} needs its result"),
            None => assert!(told.is_empty() && q["previous_response_id"].is_null()),
        }
        let found = s.0.iter().position(|r| text.contains(r.0));
        let answer = found.map_or_else(waits, |i| s.0.remove(i).1);
        if answer.is_empty() {
            return None;
        }
        let mut events = stream(&answer, 60);
        let id = |v: &Value| v.as_str().unwrap().to_string();
        // every question makes a conversation longer
        let long = q["previous_response_id"].as_str().map_or(5800, |p| s.2[p] + 1500);
        as_long_as(&mut events, long);
        s.2.insert(id(&events[0].1["response"]["id"]), long);
        let calls = events.iter().filter(|e| e.1["type"] == "response.output_item.added").map(|e| id(&e.1["item"]["call_id"])).collect();
        s.1.insert(id(&events[0].1["response"]["id"]), calls);
        Some(events)
    }
}

/// Two tasks and the way back: what the model would answer.
fn daybreak() -> Vec<(&'static str, Vec<(&'static str, Value)>)> {
    let name = || ("task", json!({"name": "Daybreak 申请机制"}));
    vec![
        ("继续刚才那个", vec![name(), ("click", json!({"x": 500, "y": 300}))]),
        ("打开记事本", vec![("open_app", json!({"name": "记事本"}))]),
        ("先别查这个", vec![("done", json!({}))]),
        ("帮我查一下", vec![("click", json!({"x": 100, "y": 100})), name()]),
        ("The user has said nothing new", vec![("type_text", json!({"text": "daybreak"})), ("take_note", json!({"text": "官网没有申请入口，下一步看帮助中心"}))]),
        ("The user has said nothing new", vec![("click", json!({"x": 300, "y": 200}))]),
        ("The user has said nothing new", vec![("click", json!({"x": 700, "y": 200}))]),
        ("The user has said nothing new", vec![("done", json!({}))]),
    ]
}

/// "帮我查一下…", "先别查这个", "打开记事本", "继续刚才那个". `cut`: the connection is lost before the last one.
/// Returns the question that the last words led to.
async fn there_and_back(name: &str, cut: bool, open: bool) -> Value {
    const NAME: (&str, bool) = ("Daybreak 申请机制", true);
    let mut r = rig(name);
    let mut asked = r.on_a_line(rules(daybreak())).await;
    r.a.cfg.live.open_task = open;
    // one question for all words, or the script would be used up twice; also on a computer so busy that the answer comes after the pause
    (r.a.cfg.model.max_parallel, r.a.cfg.live.pause_ms) = (1, 60_000);
    r.a.on_tick();
    assert_eq!(r.tag(), ("", false), "nothing is going on yet");
    r.hear("帮我查一下 OpenAI 的 Daybreak 的申请机制");
    r.until("the name", |r| r.tag() == NAME).await;
    let did = r.until("the note", |r| r.a.task.steps.iter().any(|s| s.text.starts_with("take_note"))).await;
    assert_eq!(did, ["type_text(\"daybreak\")"]);
    assert_eq!(r.tag(), NAME, "it stays while the work goes on");
    r.a.hears("先别查这个");
    r.a.on_tick();
    assert_eq!(r.tag(), NAME, "whether that is the end of it the model has to say");
    r.until("nothing more", |r| r.a.flights.is_empty() && r.a.tails.is_empty() && r.a.held.is_none()).await;
    assert_eq!(r.tag(), ("", false));
    let did = {
        r.hear("打开记事本");
        r.until("a simple task", |r| r.a.task.steps.iter().any(|s| s.text.starts_with("open_app"))).await
    };
    assert_eq!((did.last().map(String::as_str), r.tag()), (Some("open_app(\"记事本\")"), ("执行中", true)), "without a name");
    r.until("its end", |r| r.a.task.finished.is_some()).await;
    r.a.on_tick();
    assert_eq!(r.tag(), ("", false));
    if cut {
        r.a.vision.line.as_ref().unwrap().cut();
    }
    while asked.try_recv().is_ok() {}
    r.hear("继续刚才那个");
    let did = r.until("the name again", |r| r.tag() == NAME).await;
    assert!(did.is_empty(), "the name comes before the first step: {did:?}");
    let did = r.until("the step", |r| r.a.task.steps.last().is_some_and(|s| s.text.starts_with("click(900"))).await;
    assert_eq!(did.len(), 1, "{did:?}");
    asked.recv().await.unwrap()
}

#[tokio::test]
async fn a_task_that_was_put_off_is_taken_up_again_with_its_name_and_notes() {
    there_and_back("back-live-decides", false, false).await;
    let q = there_and_back("back-to-it", false, true).await;
    assert!(q["previous_response_id"].is_string(), "the same conversation");
    let text = texts(&q);
    assert!(text.starts_with("The user says: 继续刚才那个") && !text.contains("Daybreak"), "only what is new: {text}");
    assert_eq!(outputs(&q), ["ok"], "the answer before was `done`");
}

#[tokio::test]
async fn even_after_the_connection_was_lost() {
    let q = there_and_back("back-cut", true, true).await;
    assert!(q["previous_response_id"].is_null() && outputs(&q).is_empty(), "a new conversation");
    let text = texts(&q);
    for part in ["帮我查一下 OpenAI 的 Daybreak 的申请机制", "task(\"Daybreak 申请机制\")", "官网没有申请入口，下一步看帮助中心", "type_text(", "先别查这个", "open_app(\"记事本\")"] {
        assert!(text.contains(part), "{part} is missing: {text}");
    }
}

/// Everything in one conversation: what is new, and nothing twice.
#[tokio::test]
async fn a_question_brings_only_what_is_new() {
    let mut r = rig("new-only");
    let nothing_new = "The user has said nothing new";
    let mut asked = r.on_a_line(rules(vec![
        ("点一下", vec![("click", json!({"x": 100, "y": 100})), ("wait", json!({"for": "screen"}))]),
        (nothing_new, vec![("look_closer", json!({}))]),
        (nothing_new, vec![("click", json!({"x": 960, "y": 540})), ("click", json!({"x": 100, "y": 100}))]),
        ("再点右边", vec![("click", json!({"x": 1000, "y": 100}))]),
    ]))
    .await;
    r.a.cfg.model.max_parallel = 1;
    // Upstream c346602 removed `ultra()`, making default `stay_large = 2` stay sharp past `third`.
    r.a.cfg.model.stay_large = 0;
    r.hear("点一下左边");
    r.until("the first step", |r| r.a.task.acts() == 1).await;
    r.a.store.push(flat(1920, 1080, 90));
    let did = r.until("the second step", |r| r.a.task.acts() == 2).await;
    assert_eq!(did, ["wait(Screen)", "click(960, 540)"], "on a sharp picture, whose measures count");
    let first = asked.recv().await.unwrap();
    assert!(first["previous_response_id"].is_null() && texts(&first).contains("Screen now, 1067x600 pixels"), "{}", texts(&first));
    assert!(first["instructions"].as_str().unwrap().contains("look_closer") && first["tools"].to_string().contains("look_closer"));
    let second = asked.recv().await.unwrap();
    assert_eq!(outputs(&second), ["done", "done"]);
    assert_eq!(pictures(&second), 1);
    assert!(!texts(&second).contains("点一下"), "{}", texts(&second));
    let third = asked.recv().await.unwrap();
    assert_eq!(outputs(&third), ["done, the next screenshot is sharp"]);
    assert!(texts(&third).contains("Screen now, 1920x1080 pixels"), "{}", texts(&third));
    for key in ["instructions", "tools", "reasoning"] {
        assert_eq!(first[key], third[key], "or it would have to be read anew");
    }
    // the user talks in between: the step that was still to come is reported as left out
    r.hear("，再点右边");
    r.until("the third step", |r| r.a.task.acts() >= 3 && r.a.flights.is_empty()).await;
    let fourth = asked.recv().await.unwrap();
    assert!(texts(&fourth).starts_with("The user says: ，再点右边"), "{}", texts(&fourth));
    assert!(texts(&fourth).contains("x600 pixels") || pictures(&fourth) == 0, "small again: {}", texts(&fourth));
}

#[tokio::test]
async fn a_broken_connection_costs_one_more_question_and_no_step() {
    let mut r = rig("broken-line");
    let mut asked = r.on_a_line(rules(vec![
        ("点一下", vec![("click", json!({"x": 100, "y": 100}))]),
        ("The user has said nothing new", vec![]),
        ("click(180, 180) -> done", vec![("click", json!({"x": 300, "y": 100})), ("done", json!({}))]),
        ("click(100, 100) -> done", vec![("click", json!({"x": 300, "y": 100})), ("done", json!({}))]),
    ]))
    .await;
    r.a.cfg.model.max_parallel = 1;
    r.hear("点一下两边");
    let did = r.until("the end", |r| r.a.task.finished.is_some() || r.a.task.acts() == 2 && r.a.flights.is_empty()).await;
    // by then there may be a new connection or not yet one: the picture is sharp without it, and so the place another one
    assert_eq!(did.len(), 2, "{did:?}\n{}", r.written());
    let (_, second) = (asked.recv().await.unwrap(), asked.recv().await.unwrap());
    assert!(second["previous_response_id"].is_string());
    assert!(r.written().contains("line_down") || r.written().contains("anew"), "{}", r.written());
}

#[tokio::test]
async fn a_long_conversation_is_begun_anew_without_its_pictures() {
    let mut r = rig("long");
    let click = |x: i32| ("click", json!({"x": x, "y": 100}));
    let more = (3..7).map(|i| ("", vec![click(100 * i)]));
    let mut asked = r.on_a_line(rules([("点一下", vec![click(100), ("take_note", json!({"text": "左边是设置"}))]), ("", vec![click(200)])].into_iter().chain(more).collect())).await;
    r.a.cfg.model.max_parallel = 1;
    // the stand-in says that it is 5800 tokens long with the first question and 1500 longer with every other one. What it begins with is more
    // than the limit, and yet there is room for a few questions
    r.a.cfg.provider.keep_tokens = 5000;
    r.hear("点一下两边");
    r.until("all the steps", |r| r.a.task.acts() == 6).await;
    let all: Vec<_> = std::iter::from_fn(|| asked.try_recv().ok()).take(6).collect();
    let begun: Vec<bool> = all.iter().map(|q| q["previous_response_id"].is_null()).collect();
    assert_eq!(begun, [true, false, false, true, false, false], "{}", r.written());
    assert!(outputs(&all[3]).is_empty());
    let text = texts(&all[3]);
    // the place as the model wrote it, on a picture of 1067x600; it was pressed at (180, 180)
    assert!(text.contains("点一下两边") && text.contains("click(100, 100) -> done") && text.contains("左边是设置"), "{text}");
    let at = |what: &str| text.find(what).unwrap_or_else(|| panic!("{what} is missing in {text}"));
    assert!(at("The user: 点一下两边") < at("click(100, 100)") && at("click(300, 100)") < at("The user has said nothing more since"));
}

/// Whoever begins to read sees which words came before which step, so that an answer is not given twice (2026-12-30: 12 times in 11 minutes).
#[test]
fn the_log_says_what_the_user_had_said_by_then() {
    let mut r = rig("story");
    let t = &mut r.a.task;
    t.heard = "128乘46是多少？那再看看天气。谢谢".into();
    let (one, two) = (t.heard.find("那再").unwrap(), t.heard.find("谢谢").unwrap());
    t.knew = [(1, one), (2, two)].into();
    let step = |id, flight, text: &str| Step { flight, mark: text.starts_with("reply"), ..Step::plain(id, text, "", Came::Done, "done") };
    t.steps = vec![step(1, 1, "reply(\"5888\")"), step(2, 2, "click(100, 100)"), step(3, 0, "release")];
    let told = |t: &Task| t.story(&t.lines(true, |_, _| false));
    let all = told(t);
    let lines: Vec<&str> = all.trim().lines().map(str::trim).collect();
    assert_eq!(lines, ["The user: 128乘46是多少？", "1. reply(\"5888\") -> done", "The user: 那再看看天气。", "2. click(100, 100) -> done", "3. release -> done", "Since then the user has said: 谢谢"]);
    t.knew.insert(2, t.heard.len());
    assert!(told(t).ends_with("The user has said nothing more since that was decided"), "{}", told(t));
    // the end of a sentence that was answered already is no new question
    t.heard += "，对吧";
    t.steps.push(step(4, 3, "reply(\"下雨\")"));
    t.knew.insert(3, t.heard.len() - "，对吧".len());
    t.replied = Some((3, t.heard.len()));
    assert!(told(t).ends_with(&format!("4. reply(\"下雨\") -> done\n{TAIL} ，对吧\n{TAIL_THEN}")), "{}", told(t));
    t.heard += "。明天呢";
    assert!(told(t).ends_with(&format!("{TAIL_THEN}\nSince then the user has said: 。明天呢")), "{}", told(t));
    // words that were not for us are taken away again, and nobody trips over it
    t.meant = one;
    t.forget_talk();
    assert!(told(t).contains("128乘46"));
}

/// What was done long ago is told in short, but nothing that was written down, typed, opened or answered is lost.
#[test]
fn a_long_log_is_told_in_short() {
    let mut r = rig("story-long");
    let t = &mut r.a.task;
    t.heard = "把这些都看一遍".into();
    t.knew = (1..=300).map(|n| (n, t.heard.len())).collect();
    let text = |n: u64| match n {
        10 => "take_note(\"第十个是图书馆\")".to_string(),
        50 => format!("type_text({:?})", "长".repeat(400)),
        n if n % 3 == 0 => "scroll(100, 100, down, 5)".into(),
        n => format!("click({n}, 100)"),
    };
    t.steps = (1..=300).map(|n| Step { flight: n, ..Step::plain(n as usize, &text(n), "", Came::Done, "done") }).collect();
    let all = t.story(&t.lines(true, |_, _| false));
    let lines: Vec<&str> = all.trim().lines().collect();
    assert!(lines.len() < 60, "{}: {all}", lines.len());
    assert!(all.contains("第十个是图书馆") && all.contains("type_text(") && all.chars().filter(|c| *c == '长').count() < 100, "{all}");
    assert!(all.contains("\n1 to 9. click x6, scroll x3\n10. take_note"), "{all}");
    assert!((261..=300).all(|n| all.contains(&format!("\n{n}. "))), "the last ones as they were: {all}");
    // one step more, and nearly all of it is the same: nobody has to read it anew
    t.steps.push(Step::plain(301, "click(1, 1)", "", Came::Done, "done"));
    let next = t.story(&t.lines(true, |_, _| false));
    let same = all.bytes().zip(next.bytes()).take_while(|(a, b)| a == b).count();
    assert!(same * 10 > all.len() * 9, "{same} of {}", all.len());
}

/// It looks back twice in a row, as it did when a meeting was moved three times: each time the screen has to come, and what was looked up
/// must not be gone with the next question.
#[tokio::test]
async fn looking_back_twice_in_a_row_shows_both_screens() {
    let mut r = rig("back-twice");
    let ids: Vec<i32> = [20, 90].map(|c| r.a.pages.keep(&flat(1920, 1080, c), "日历 - Chrome", Instant::now()).unwrap()).to_vec();
    let (one, two) = (ids[0], ids[1]);
    let mut asked = r.on_a_line(rules(vec![
        ("改会议", vec![("look_back", json!({"pages": [one]}))]),
        ("", vec![("look_back", json!({"pages": [two, 77]}))]),
        ("", vec![("look_back", json!({"pages": [one]}))]),
        ("", vec![("click", json!({"x": 100, "y": 100}))]),
    ]))
    .await;
    r.a.cfg.model.max_parallel = 1;
    // too long for a conversation, but not for one that has looked back
    r.a.cfg.provider.keep_tokens = 5000;
    r.hear("改会议");
    r.until("the click", |r| r.a.task.acts() == 1).await;
    let all: Vec<_> = std::iter::from_fn(|| asked.try_recv().ok()).collect();
    let shown: Vec<_> = all.iter().map(|q| texts(q).matches("only to look at").count()).collect();
    assert_eq!(shown[..4], [0, 1, 1, 0], "{shown:?}\n{}", r.written());
    assert!(all[2]["previous_response_id"].is_string() && all[3]["previous_response_id"].is_string(), "{}", r.written());
    let log = r.log();
    assert!(log.contains("not shown: 77") && log.contains(&format!("look_back({one}) -> it is shown already")), "{log}");
}

#[tokio::test]
async fn the_stop_button_ends_the_task_and_leaves_the_marks() {
    let mut r = rig("halt");
    let mut asked = r.on_a_line(rules(vec![
        ("比较", vec![("click", json!({"x": 100, "y": 100})), ("task", json!({"name": "比较显卡"}))]),
        ("继续", vec![("task", json!({"name": "比较显卡"})), ("click", json!({"x": 300, "y": 100}))]),
    ]))
    .await;
    r.a.cfg.model.max_parallel = 1;
    r.hear("比较三款显卡");
    r.until("the name", |r| r.tag() == ("比较显卡", true)).await;
    r.a.on(Ev::Guard(GuardEv::Halt));
    assert_eq!(r.tag(), ("", false));
    assert!(r.a.flights.is_empty() && r.a.task.heard.is_empty() && r.a.past.len() == 1);
    while asked.try_recv().is_ok() {}
    r.hear("点");
    assert!(r.a.task.heard.is_empty(), "the end of a sentence from before the click");
    r.a.deaf_until = Instant::now();
    r.hear("继续");
    r.until("the name again", |r| r.tag() == ("比较显卡", true)).await;
    let q = asked.recv().await.unwrap();
    assert!(texts(&q).contains(STOPPED), "{}", texts(&q));
}

#[tokio::test]
async fn a_name_alone_does_not_end_the_answer() {
    let mut r = rig("only-name");
    let _asked = r.on_a_line(rules(vec![
        ("比较", vec![("task", json!({"name": "比较显卡"}))]),
        ("nothing new", vec![("click", json!({"x": 100, "y": 100}))]),
    ]))
    .await;
    r.a.cfg.model.max_parallel = 1;
    r.hear("比较三款显卡");
    let did = r.until("the step", |r| r.a.task.acts() == 1).await;
    assert_eq!((did.len(), r.tag()), (1, ("比较显卡", true)));
}

/// Without a line everything is told each time, with a sharp picture, as before.
#[tokio::test]
async fn without_a_line_nothing_changes() {
    let script: Script = Arc::new(std::sync::Mutex::new(VecDeque::from([vec![("click", json!({"x": 100, "y": 100}))], vec![("done", json!({}))]])));
    let (url, mut asked) = pretend_openai(script).await;
    let mut r = rig("no-line");
    r.with_model(url, None);
    r.a.cfg.model.max_parallel = 1;
    r.hear("点一下左边");
    r.until("the end", |r| r.a.task.finished.is_some()).await;
    let (first, second) = (asked.recv().await.unwrap(), asked.recv().await.unwrap());
    for q in [&first, &second] {
        assert!(texts(q).contains("点一下左边") && texts(q).contains("Screen now, 1920x1080 pixels") && q["previous_response_id"].is_null(), "{}", texts(q));
    }
}

#[tokio::test]
async fn the_model_hears_what_became_of_each_step_of_its_list() {
    let mut r = rig("list-results");
    let at = |x: i32| ("click", json!({"x": x, "y": 100}));
    let mut asked = r.on_a_line(rules(vec![
        ("点两下", vec![at(100), at(300), ("task", json!({"name": "点来点去"}))]),
        ("nothing new", vec![at(500), at(600), at(700), at(800)]),
        ("先别", waits()),
    ]))
    .await;
    r.a.cfg.model.max_parallel = 1;
    r.hear("点两下");
    r.until("the second list", |r| r.a.task.steps.iter().any(|s| s.text.starts_with("click(900"))).await;
    r.a.hears("先别");
    r.until("the end of its answer", |r| r.a.tails.is_empty() && r.a.flights.is_empty() && r.a.held.is_none()).await;
    r.silence(2000);
    r.until("an answer", |r| r.a.flights.is_empty()).await;
    let all: Vec<_> = std::iter::from_fn(|| asked.try_recv().ok()).collect();
    assert_eq!(outputs(&all[1]), ["click, click -> done"], "the name needs no word");
    // whatever he says, the hand has gone on, and the model hears of all of it
    assert_eq!(outputs(all.last().unwrap()), ["click, click, click, click -> done"]);
}

#[path = "push_to_talk_tests.rs"]
mod push_to_talk_tests;
#[path = "open_mic_tests.rs"]
mod open_mic_tests;
#[path = "kept_tests.rs"]
mod kept_tests;
#[path = "overtaken_tests.rs"]
mod overtaken_tests;

#[test]
fn the_size_of_a_text_is_said_where_the_usual_one_is_far_off() {
    let said = |w, h, scale| super::usual_text((w, h), scale, crate::frame::Frame::new(w, h, vec![]).size_in(crate::frame::FULL));
    for (w, h, scale) in [(1920, 1080, 1.0), (1920, 1080, 1.25), (2560, 1440, 1.0), (3840, 2160, 1.5), (3840, 2160, 2.0), (3440, 1440, 1.0)] {
        assert_eq!(said(w, h, scale), "", "{w}x{h} at {scale}");
    }
    assert!(said(3840, 2160, 1.0).contains("is 20 pixels high, and a Chinese character 9 wide"), "{}", said(3840, 2160, 1.0));
    assert!(said(1080, 1920, 1.0).contains("is 40 pixels high, and a Chinese character 18 wide"));
    assert!(said(5120, 1440, 1.0).contains("is 21 pixels high"));
}

// ---- a place that is watched ----

fn with_a_box(v: u8) -> Frame {
    let mut f = flat(1920, 1080, 200);
    crate::frame::tests::paint(&mut f, crate::frame::Rect { x0: 600, y0: 300, x1: 700, y1: 360 }, v);
    f
}

fn filming(name: &str) -> Rig {
    let mut r = rig(name);
    Arc::make_mut(&mut r.a.vision).case.film = true;
    r.a.cfg.model.look_back_s = 20;
    r.a.film = Some(Arc::new(Film::new(Duration::from_secs(r.a.cfg.model.look_back_s))));
    r.films();
    r
}

impl Rig {
    /// The picture on the screen is kept, as it would be ten times a second.
    fn films(&self) {
        self.a.film.as_ref().unwrap().look(&self.a.store);
    }
}

fn film(r: &Rig) -> Option<crate::film_pick::Shown> {
    r.a.looked_back(&r.a.store.latest().unwrap(), (1920, 1080))
}

#[tokio::test]
async fn what_a_step_brought_about_comes_with_the_next_picture() {
    let mut r = filming("film-ahead");
    r.hear("点一下保存，看看它提示了什么");
    let id = r.flight();
    assert!(film(&r).is_none(), "nobody has asked for it");
    r.reply(id, Action::Watch { part: [560, 260, 760, 400] });
    r.reply(id, Action::Click { x: 50, y: 50 });
    assert_eq!(r.presses().last().map(String::as_str), Some("click(50, 50)"), "it is no step of its own");
    for v in [30, 200] {
        std::thread::sleep(Duration::from_millis(150));
        r.a.store.push(with_a_box(v));
        r.films();
    }
    let f = film(&r).unwrap();
    assert_eq!(f.looks(), 3, "before it, then the box, and then it was gone: {}", f.text);
    // where it will be need not be known
    r.a.filmed.as_mut().unwrap().part = [(0, 0), (1920, 1080)];
    assert_eq!(film(&r).unwrap().looks(), 3);
    assert!(f.text.starts_with("Where something has changed in the part you wanted to watch, (") && f.pictures(85).unwrap()[0].1.is_some(), "{}", f.text);
    // a conversation that is begun anew knows only what the list of steps tells it
    let told = |r: &Rig| r.a.task.steps.iter().filter(|s| s.name() == WATCH).map(|s| s.result.clone()).collect::<Vec<_>>();
    assert_eq!((told(&r), r.a.task.acts()), (vec!["done, it comes with the next screenshot".to_string()], 1), "nothing was done to the computer with it");
    r.done(true);
    assert_eq!((r.asked(), told(&r)), (Some("next step"), vec!["done, you were shown 3 pictures of it".to_string()]));
    let one = Step::plain(1, &Action::Watch { part: [0, 0, 9, 9] }.describe(), "", Came::Done, "done");
    assert!(one.aside() && !one.stays(), "of old ones it is enough to know how many there were");
}

/// "Wait for 7 seconds, and show me what goes on meanwhile" ended after half a second, before anything had moved (2026-12-30).
#[tokio::test]
async fn a_pause_that_is_watched_is_not_cut_short() {
    for watched in [true, false] {
        let mut r = filming(if watched { "film-pause" } else { "film-no-pause" });
        r.hear("等它动完，看看球在哪");
        let id = r.flight();
        r.reply(id, Action::Pause { ms: 7000 });
        if watched {
            r.reply(id, Action::Watch { part: [560, 260, 760, 400] });
        }
        r.reply(id, Action::Wait { on: WaitFor::Screen });
        assert_eq!(r.a.next.goes_by_the_screen(), !watched);
    }
}

/// The model was told that nothing had come of it, and gave up a game because of that (2026-12-30).
#[tokio::test]
async fn a_look_back_and_a_wait_in_one_call_count_as_carried_out() {
    let mut r = filming("film-told");
    let looks = ("act", json!({"steps": [{"do": "watch", "x": 0, "y": 0, "to_x": 900, "to_y": 500}, {"do": "wait", "for": "screen"}]}));
    let mut asked = r.on_a_line(rules(vec![("刚才闪过", vec![looks]), ("", vec![("click", json!({"x": 100, "y": 100}))])])).await;
    r.a.cfg.model.max_parallel = 1;
    r.hear("刚才闪过去的是什么");
    r.until("the step after it", |r| r.a.task.acts() == 1).await;
    let (_, second) = (asked.recv().await.unwrap(), asked.recv().await.unwrap());
    assert_eq!(outputs(&second), ["ok"], "{}", r.written());
}

#[tokio::test]
async fn alone_it_shows_what_has_just_been() {
    let mut r = filming("film-back");
    r.hear("刚才闪过去的是什么");
    let id = r.flight();
    r.reply(id, Action::Watch { part: [560, 260, 760, 400] });
    let f = film(&r).unwrap();
    assert!(f.form.is_none() && f.text.starts_with("In the part you wanted to watch nothing has changed during the last "), "{}", f.text);
    // it was gone long before the picture the model has in front of it
    for v in [30, 200] {
        std::thread::sleep(Duration::from_millis(200));
        r.a.store.push(with_a_box(v));
        r.films();
    }
    r.a.flights.get_mut(&id).unwrap().known.asked = Instant::now();
    r.reply(id, Action::Watch { part: [0, 0, 1920, 1080] });
    let f = film(&r).unwrap();
    assert!(f.looks() == 3 && matches!(f.form, Some(Form::Sheet { area, .. }) if area[2] - area[0] < 300), "only the place itself: {} {:?}", f.text, f.form);
    // and something in two corners of the screen: around all of it is more than half of that
    let mut all_over = with_a_box(30);
    for (x0, y0) in [(20, 20), (1850, 1000)] {
        crate::frame::tests::paint(&mut all_over, crate::frame::Rect { x0, y0, x1: x0 + 50, y1: y0 + 30 }, 30);
    }
    for f in [all_over, with_a_box(200)] {
        std::thread::sleep(Duration::from_millis(200));
        r.a.store.push(f);
        r.films();
    }
    let f = film(&r).unwrap();
    assert!(matches!(f.form, Some(Form::Screens { size: (1920, 1080) })) && f.images() == 4, "{} {:?}", f.text, f.form);
    let calls = vec![("c1".to_string(), "watch".to_string())];
    r.a.on_model(id, (1920, 1080), ModelEv::End { ms: 1, usage: json!({}), usd: 0.0, tier: "fast".into(), calls, tokens: 0, place: None });
    assert_eq!(r.asked(), Some("next step"), "the next picture comes at once");
    assert!(r.a.filmed.is_none(), "it went along once, and without a conversation nothing else would end it");
    // a tool nobody has switched on does nothing
    let mut r = rig("film-off");
    r.hear("刚才闪过去的是什么");
    let id = r.flight();
    r.reply(id, Action::Watch { part: [560, 260, 760, 400] });
    assert!(r.a.filmed.is_none());
}

// ---- while a task is going on, the model hears everything ----

fn by_task(name: &str) -> Rig {
    let mut r = rig(name);
    r.a.cfg.live.open_task = true;
    r
}

fn named(name: &str) -> Action {
    Action::Task { name: Some(name.into()), lasting: false }
}

/// "I read, you draw": the model has given it a name and said yes, and has found its own words well placed.
fn agreed(name: &str, open_task: bool) -> Rig {
    let mut r = rig(name);
    r.a.cfg.live.open_task = open_task;
    r.hear("我来念稿子，你跟着画");
    let id = r.flight();
    r.answers(id, vec![named("配合讲解"), say_so("好，你念吧", false), Action::Wait { on: WaitFor::User }]);
    assert_eq!(r.follow_until_asked(), Some("review"));
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    // the pause before he begins
    r.a.task.last_heard -= Duration::from_secs(5);
    r.a.task.silence_looks = SILENCE_LOOKS;
    r
}

impl Rig {
    /// Somebody says something after two seconds without a word. While a task is going on it is only taken down.
    fn talk(&mut self, text: &str) {
        self.a.task.last_heard -= Duration::from_secs(2);
        self.a.hears(text);
    }
    /// People talk for so long, and the model finds every time that it is not meant.
    fn chat(&mut self, s: u64) {
        // so many questions reach the limit of the rig
        self.a.ledger = Ledger::open(&self.dir.join("costs.jsonl"), Budget { daily_usd: 0.0, total_usd: 0.0, ..Default::default() }, Default::default()).unwrap();
        for _ in 0..s / 2 {
            self.talk("他们家的面还不错");
            self.a.task.last_heard -= Duration::from_millis(10);
            later_on(self, 1000);
            if self.asked().is_some() {
                self.wait_answer(WaitFor::User);
            }
        }
    }
}

#[tokio::test]
async fn what_was_agreed_on_goes_on_with_words_that_are_no_request() {
    let mut r = agreed("task-script", true);
    assert!(r.a.task.finished.is_none() && r.a.open(), "that its marks are fine does not end what was agreed on");
    assert_eq!(r.a.bar().map(|b| b.text).as_deref(), Some("配合讲解"), "the user sees that it is still listening");
    r.talk("大模型一次只写一个字，");
    assert_eq!(r.asked(), None, "a moment for the next words");
    later_on(&mut r, 1000);
    assert_eq!(r.asked(), Some("meanwhile"));
    // it draws along
    let id = r.flight();
    r.answers(id, vec![draw("one", Pen::Box, &[(100, 100), (300, 200)]), Action::Wait { on: WaitFor::User }]);
    assert!(r.marks().contains(&"one".to_string()));
    r.a.look = None;
    // a sentence that has been asked about is not asked about once more in the pause after it
    r.talk("写完再把它放回去接着写。");
    r.a.task.last_heard -= Duration::from_millis(400);
    later_on(&mut r, 1000);
    assert_eq!(r.asked(), Some("meanwhile"));
    r.silence(750);
    assert_eq!((r.asked(), r.questions()), (Some("meanwhile"), 1), "not twice within the same pause");
    r.wait_answer(WaitFor::User);
    r.silence(1600);
    assert_eq!(r.asked(), None, "it has been looked at");
    // having nothing to do for one sentence is not the end
    r.talk("这就是为什么它越写越慢。");
    later_on(&mut r, 1000);
    assert_eq!(r.asked(), Some("meanwhile"));
    // and what it drew for stays known, whoever it was for
    r.a.forget_talk();
    assert!(r.log().contains("大模型一次只写一个字") && !r.log().contains("越写越慢"), "{}", r.log());
}

#[tokio::test]
async fn words_a_connection_later_are_still_part_of_it() {
    let mut r = agreed("task-reconnect", true);
    r.a.on_listen(ListenEv::Down { error: None });
    assert!(r.a.session.is_none());
    let (audio_tx, _) = mpsc::unbounded_channel();
    r.a.session = Some(Session { id: 2, audio_tx, _audio: None, _screen: None, up: true });
    r.talk("然后是第二步，");
    later_on(&mut r, 1000);
    assert_eq!(r.asked(), Some("meanwhile"));
}

#[tokio::test]
async fn once_it_is_done_other_talk_starts_nothing() {
    let mut r = by_task("task-done");
    r.hear("打开记事本");
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "记事本".into() });
    r.done(true);
    assert!(r.a.open());
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    assert!(r.a.task.finished.is_some() && r.a.open(), "he may be looking at it and go on in a moment");
    for i in 0..5 {
        r.talk("晚上吃什么");
        later_on(&mut r, 5000);
        assert_eq!(r.a.bar().is_some(), i < IN_VAIN, "{i}: it shows only that it thinks about that");
        if i < IN_VAIN {
            assert_eq!(r.asked(), Some("meanwhile"), "{i}");
            assert!(r.a.notes(Reason::Meanwhile, false).contains("秒前就办完了"));
            r.wait_answer(WaitFor::User);
        }
        r.silence(1600);
        assert!(r.a.flights.is_empty(), "{i}");
    }
    assert!(r.a.task.finished.is_some() && !r.a.open(), "it is over, whatever is said in the room");
    // the next request is one again
    r.hear("再打开计算器");
    assert_eq!(r.asked(), Some("speech"));
    assert!(r.a.task.finished.is_none() && r.a.open());
}

/// "Open the issues on GitHub", he reads them, "and now the second one".
#[tokio::test]
async fn whoever_reads_what_came_of_it_can_simply_go_on() {
    let done = |name: &str| {
        let mut r = by_task(name);
        r.hear("看一下 GitHub 上的 issue");
        let id = r.flight();
        r.reply(id, named("看 issue"));
        r.reply(id, click(9, 9));
        r.done(true);
        let id = r.flight();
        r.answers(id, vec![Action::Done]);
        assert!(r.a.task.finished.is_some() && r.a.name.is_none() && r.a.bar().is_none());
        // he reads, scrolls and clicks around
        r.a.on_guard(GuardEv::Takeover(Touch::Wheel, None));
        assert!(r.a.paused.is_none(), "nothing is under way that he could interrupt");
        r
    };
    let mut r = done("stand-by");
    let pass = |r: &mut Rig, s: u64| {
        let t = Duration::from_secs(s);
        r.a.task.finished = r.a.task.finished.map(|f| f - t);
        (r.a.task.touched, r.a.touch) = (r.a.task.touched - t, r.a.touch - t);
        r.a.task.last_heard -= t;
        r.a.on_tick();
    };
    pass(&mut r, 50);
    assert!(r.a.open(), "one without a name would be dropped by now if it were still going on");
    // that is not certain to be for us, and it is asked all the same. It only waits, so it stands by as before
    r.talk("嗯这个");
    r.silence(750);
    assert_eq!(r.asked(), Some("silence"));
    r.wait_answer(WaitFor::User);
    assert!(r.a.task.finished.is_some() && r.a.open());
    // now it does something: the task goes on as if it had never ended
    r.talk("看第二个");
    r.silence(750);
    let id = r.flight();
    r.reply(id, click(100, 100));
    assert!(r.a.task.finished.is_none());
    r.a.show_bar();
    assert_eq!(r.tag(), ("看 issue", true));
    r.done(true);
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    assert_eq!((r.a.task.vain, r.a.task.steps.iter().filter(|s| s.text.starts_with("click")).count()), ((0, 0), 2), "all in one task");
    // after a minute without a word or a touch it is over
    pass(&mut r, 58);
    assert!(r.a.open() && !r.a.task.steps.is_empty());
    r.a.on_guard(GuardEv::Takeover(Touch::Button, None));
    pass(&mut r, 30);
    assert!(r.a.open(), "he is still at it");
    pass(&mut r, 31);
    assert!(!r.a.open() && r.a.task.steps.is_empty() && r.a.past.len() == 1);

    // whoever is certainly heard sees that at once
    let mut r = done("stand-by-sure");
    r.hear("看第二个");
    r.a.show_bar();
    assert_eq!((r.asked(), r.tag()), (Some("speech"), ("执行中", true)));

    let mut r = done("stand-by-end");
    r.a.on_guard(GuardEv::Stop);
    assert!(!r.a.open() && r.a.task.steps.is_empty() && r.a.flights.is_empty());
    assert!(r.a.earlier().contains("It was finished."), "and nothing of it was stopped");
}

#[tokio::test]
async fn newer_words_are_looked_at_before_it_ends() {
    let mut r = agreed("task-end-more", true);
    r.talk("好我念完了");
    later_on(&mut r, 1000);
    let id = r.flight();
    // whether they are for us is for the model to say, so the answer that did not know them ends nothing
    r.a.hears("把图都擦掉");
    r.answers(id, vec![Action::Done]);
    assert!(r.a.task.finished.is_none());
    r.a.said_to_us(true);
    assert_eq!(r.asked(), Some("speech"));
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    assert!(r.a.task.finished.is_some());
    assert_eq!(r.a.bar(), None);
}

#[tokio::test]
async fn stopping_it_ends_the_task() {
    for (i, stop) in ["连按 Esc", "停止按钮"].into_iter().enumerate() {
        let mut r = agreed(&format!("task-stop-{i}"), true);
        match i {
            0 => r.a.on_guard(GuardEv::Stop),
            _ => r.a.on_guard(GuardEv::Halt),
        }
        r.a.deaf_until = Instant::now();
        assert!(!r.a.open() && r.a.task.steps.is_empty() && r.a.bar().is_none(), "{stop}");
    }
}

#[tokio::test]
async fn a_task_nobody_ended_does_not_listen_for_ever() {
    // with a name: each sentence counts by itself again, but the task is still there
    let mut r = agreed("task-forgot", true);
    r.chat(100);
    assert!(r.a.open());
    let note = r.a.notes(Reason::Meanwhile, false);
    assert!(note.contains("没有为手上这件事做什么") && note.contains(" 100 秒"), "it is reminded in between: {note}");
    r.chat(30);
    assert!(!r.a.open() && r.asked().is_none());
    r.silence(3100);
    assert!(r.a.name.is_some() && r.a.bar().is_none(), "nobody has said that it is over");
    r.talk("他们家的面还不错");
    later_on(&mut r, 5000);
    assert_eq!(r.asked(), None);
    r.hear("接着刚才的，画下一步");
    assert_eq!(r.asked(), Some("speech"));
    assert!(r.a.open(), "and from here on it hears everything again");
    r.wait_answer(WaitFor::User);
    r.talk("第二步是把它放回去，");
    later_on(&mut r, 1000);
    assert_eq!(r.asked(), Some("meanwhile"));

    // without one it is over
    let mut r = by_task("task-forgot-small");
    r.hear("点一下保存");
    let id = r.flight();
    r.reply(id, click(9, 9));
    r.done(true);
    r.wait_answer(WaitFor::User);
    r.chat(130);
    r.silence(3100);
    assert!(r.a.task.steps.is_empty() && !r.a.task.engaged, "the next request begins a new task");

    // 0: never
    let mut r = agreed("task-forgot-never", true);
    r.a.cfg.live.task_talk_s = 0;
    r.chat(400);
    assert!(r.a.open() && !r.a.notes(Reason::Meanwhile, false).contains("没有为手上这件事做什么"));
}

#[tokio::test]
async fn whatever_the_model_does_shows_that_it_is_still_needed() {
    let mut r = agreed("task-needed", true);
    for i in 0..4 {
        r.chat(100);
        assert!(r.a.open(), "{i}");
        r.talk("这里画个箭头连过去");
        later_on(&mut r, 1000);
        let id = r.flight();
        r.answers(id, vec![draw("a", Pen::Arrow, &[(100, 100), (300 + i, 200)]), Action::Wait { on: WaitFor::User }]);
        r.a.look = None;
    }
}

#[tokio::test]
async fn a_long_silence_ends_what_has_no_name_first() {
    let mut r = agreed("task-quiet", true);
    r.quiet_for(Duration::from_secs(300));
    r.a.on_tick();
    assert!(r.a.open(), "he may be looking something up");
    r.talk("好，接着讲第二部分，");
    later_on(&mut r, 1000);
    assert_eq!(r.asked(), Some("meanwhile"));
    r.wait_answer(WaitFor::User);
    // after half an hour with neither a word nor a touch nobody is there any more, whatever was agreed on
    r.quiet_for(Duration::from_secs(1700));
    r.a.on_tick();
    assert!(r.a.open(), "the model itself has said that it is his turn");
    r.talk("好了，登录上了，");
    later_on(&mut r, 1000);
    // it neither goes on nor says what it is waiting for
    let id = r.flight();
    r.answers(id, vec![say_so("看到了", false)]);
    (r.a.look, r.a.task.resting) = (None, false);
    r.a.drop_flights(|_| true);
    r.quiet_for(Duration::from_secs(601));
    r.a.on_tick();
    assert!(!r.a.open() && r.a.name.is_some());
    r.talk("喂，你到哪了");
    later_on(&mut r, 5000);
    assert_eq!(r.asked(), None);

    let mut r = by_task("task-quiet-small");
    r.hear("点一下保存");
    let id = r.flight();
    r.reply(id, click(9, 9));
    r.done(true);
    r.wait_answer(WaitFor::User);
    r.quiet_for(Duration::from_secs(46));
    r.a.on_tick();
    assert!(r.a.task.steps.is_empty());
}

/// "Listen to the meeting, and when it is my turn write down what I could say."
#[tokio::test]
async fn what_was_agreed_on_for_good_ends_only_when_somebody_says_so() {
    let mut r = agreed("task-lasting", true);
    r.talk("一会儿到我发言的时候，帮我写要说的话");
    later_on(&mut r, 1000);
    let id = r.flight();
    r.answers(id, vec![Action::Task { name: Some("陪同会议".into()), lasting: true }, Action::Wait { on: WaitFor::User }]);
    r.chat(600);
    r.silence(3100);
    assert!(r.a.open(), "the others talk for ten minutes, and nothing is to be done yet");
    assert!(r.a.notes(Reason::Meanwhile, false).contains("没说结束就还在进行"), "but it is asked whether that is still so");
    r.a.drop_flights(|_| true);
    r.quiet_for(Duration::from_secs(1700));
    r.a.on_tick();
    assert!(r.a.open() && r.a.flights.is_empty());
    assert_eq!(r.a.bar().map(|b| b.text).as_deref(), Some("陪同会议"));
    // the name goes for something small in between; what was agreed on does not
    r.talk("现在请他来讲讲");
    later_on(&mut r, 1000);
    let id = r.flight();
    r.answers(id, vec![Action::Task { name: None, lasting: false }, Action::Wait { on: WaitFor::User }]);
    assert!(r.a.task.lasting);
    r.talk("好，会开完了，不用了");
    later_on(&mut r, 1000);
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    assert!(r.a.task.finished.is_some() && !r.a.task.lasting && r.a.bar().is_none());
    later(&mut r);
    assert!(!r.a.open());
}

/// The user clicks something in between, and says nothing.
#[tokio::test]
async fn it_goes_on_by_itself_once_the_user_keeps_still() {
    let mut r = rig("carry-on");
    let still = |r: &mut Rig, ms: u64| {
        r.a.touch -= Duration::from_millis(ms);
        r.silence(5000);
        r.asked()
    };
    let grabs = |r: &mut Rig| {
        r.a.on_guard(GuardEv::Takeover(Touch::Button, None));
        r.executor(Kind::Aborted { typed: 0 }, false);
        r.presses();
        assert!(r.a.paused.is_some());
    };
    r.hear("打开设置里的声音");
    let id = r.flight();
    r.reply(id, click(500, 500));
    grabs(&mut r);
    r.a.show_bar();
    assert_eq!(r.tag(), ("执行中", true), "the task is not over");
    assert_eq!(still(&mut r, 1500), None);
    r.a.on_guard(GuardEv::Takeover(Touch::Key, None));
    assert_eq!(still(&mut r, 1500), None, "they are still at it");
    r.a.touch -= Duration::from_millis(700);
    r.silence(100);
    assert_eq!(r.asked(), None, "they are saying something");
    r.silence(5000);
    assert_eq!((r.asked(), r.a.paused.is_none()), (Some("hands off"), true));
    assert!(r.a.notes(Reason::HandsOff, false).contains("现在停手了"), "{}", r.a.notes(Reason::HandsOff, false));
    // whoever does it again has something to do there
    let id = r.flight();
    r.reply(id, click(300, 300));
    grabs(&mut r);
    assert_eq!(still(&mut r, 2500), None);
    assert_eq!(still(&mut r, 2000), Some("hands off"));
    // they are busy with something else: now it waits for them, and their clicks are no matter
    r.wait_answer(WaitFor::User);
    r.a.on_guard(GuardEv::Takeover(Touch::Button, None));
    assert!(r.a.paused.is_none());
    assert_eq!(still(&mut r, 60_000), None);
    r.hear("继续");
    assert_eq!((r.asked(), r.a.task.taken), (Some("speech"), 0));
}

/// They work on it together: he does something in between, and the model is told what.
#[tokio::test]
async fn what_the_user_does_meanwhile_is_told_with_its_place() {
    let mut r = rig("hands");
    r.hear("把这个表填好");
    let id = r.flight();
    r.reply(id, click(500, 500));
    r.a.on_guard(GuardEv::Takeover(Touch::Button, Some((800, 300))));
    r.executor(Kind::Aborted { typed: 0 }, false);
    assert!(r.log().contains("click(500, 500) -> stopped before it took effect, because the user took over"), "{}", r.log());
    // a drag is over when the button is let go, however long ago it was pressed
    r.a.drags = || true;
    r.a.touch -= Duration::from_secs(9);
    r.silence(5000);
    assert!(r.asked().is_none() && r.a.paused.is_some(), "nothing is done in the middle of it");
    r.a.drags = || false;
    r.silence(5000);
    assert!(r.asked().is_none(), "nor right after it");
    (0..5).for_each(|_| r.a.on_guard(GuardEv::Takeover(Touch::Key, None)));
    r.a.on_guard(GuardEv::Takeover(Touch::Wheel, Some((800, 300))));
    r.a.on_guard(GuardEv::Takeover(Touch::Wheel, Some((820, 310))));
    r.a.on_guard(GuardEv::Takeover(Touch::Button, Some((-900, 300))));
    r.a.touch -= Duration::from_secs(2);
    r.silence(5000);
    assert_eq!(r.asked(), Some("hands off"));
    let told = "the user took over mouse and keyboard -> they clicked at (800, 300), then typed something, then scrolled at (820, 310), then clicked on another screen; the screen may be different now, and what they have changed stays as they left it";
    assert!(r.full().contains(told), "{}", r.full());
    // nothing of that is shown to him as a complaint, and the task is still there
    r.a.show_bar();
    assert_eq!(r.tag(), ("执行中", true));

    // opening the box to write is no typing
    let id = r.flight();
    r.reply(id, click(300, 300));
    r.a.on_guard(GuardEv::Front(Press::Ball));
    assert!(r.a.paused.is_some() && r.log().contains("the user opened the box to write to you -> the screen may be different now"), "{}", r.log());
}

/// What was decided on a picture from before he did something is not done any more.
#[tokio::test]
async fn an_answer_from_before_the_users_hand_is_not_carried_out() {
    for words in [false, true] {
        let mut r = rig(if words { "hands-old-words" } else { "hands-old" });
        r.hear("把这个表填好");
        let id = r.flight();
        r.reply(id, click(500, 500));
        r.done(true);
        let old = r.flight();
        r.presses();
        r.a.on_guard(GuardEv::Takeover(Touch::Button, Some((800, 300))));
        if words {
            // two seconds later
            r.a.paused.as_mut().unwrap().0 -= Duration::from_secs(2);
            r.a.flights.get_mut(&old).unwrap().known.asked -= Duration::from_secs(2);
            r.hear("继续");
        } else {
            r.a.touch -= Duration::from_secs(2);
            r.silence(5000);
        }
        assert!(r.a.paused.is_none());
        let new = r.flight();
        r.reply(old, click(700, 700));
        assert!(new != old && r.presses().is_empty(), "words: {words}");
        r.reply(new, click(900, 100));
        assert_eq!(r.presses().len(), 1, "words: {words}");
    }
}

/// Where the pointer is told to stay or to go.
#[derive(Clone, Default)]
struct Told(Arc<std::sync::Mutex<Vec<&'static str>>>);

impl crate::overlay::Pointer for Told {
    fn at(&self, _: i32, _: i32) {}
    fn press(&self) {}
    fn stay(&self) {
        self.0.lock().unwrap().push("stay");
    }
    fn leave(&self) {
        self.0.lock().unwrap().push("leave");
    }
}

#[tokio::test]
async fn the_pointer_goes_only_when_the_task_is_over() {
    let begin = |name: &str| {
        let mut r = rig(name);
        let told = Told::default();
        r.a.tip = Tip::new(told.clone(), Duration::from_secs(4));
        r.hear("打开设置里的声音");
        r.a.show_bar();
        assert!(told.0.lock().unwrap().is_empty(), "nothing is done yet");
        let id = r.flight();
        r.reply(id, click(500, 500));
        r.a.show_bar();
        assert_eq!(*told.0.lock().unwrap(), ["stay"]);
        (r, told)
    };
    // the last thing it was told
    let out = |r: &mut (Rig, Told), yes: bool, when: &str| {
        r.0.a.show_bar();
        assert_eq!(r.1.0.lock().unwrap().last(), Some(if yes { &"stay" } else { &"leave" }), "{when}");
    };
    let mut r = begin("pointer-stays");
    r.0.a.on_guard(GuardEv::Takeover(Touch::Button, None));
    r.0.executor(Kind::Aborted { typed: 0 }, false);
    r.0.presses();
    out(&mut r, true, "the user has the mouse");
    r.0.a.touch -= Duration::from_secs(5);
    r.0.silence(5000);
    r.0.wait_answer(WaitFor::Screen);
    out(&mut r, true, "it waits for the screen");
    r.0.a.ask(Reason::Screen);
    let id = r.0.flight();
    r.0.answers(id, vec![Action::AskConfirm { what: "关掉声音".into(), then: vec![] }]);
    out(&mut r, true, "the question stands beside it");
    r.0.a.on_guard(GuardEv::Confirm);
    r.0.wait_answer(WaitFor::User);
    out(&mut r, false, "the user is to say something");
    r.0.hear("好了");
    let id = r.0.flight();
    r.0.reply(id, click(600, 600));
    r.0.done(true);
    out(&mut r, true, "it goes on");
    let id = r.0.flight();
    r.0.answers(id, vec![Action::Done]);
    out(&mut r, true, "they see where it was last");
    r.0.a.task.finished = r.0.a.task.finished.map(|t| t - Duration::from_secs(1));
    assert!(r.0.a.stands_by());
    out(&mut r, false, "done, although what is said still belongs to it");
    // whoever stops it wants it gone, while it works and afterwards
    for case in ["at-work", "afterwards"] {
        let mut r = begin(&format!("pointer-stopped-{case}"));
        if case == "afterwards" {
            r.0.done(true);
            let id = r.0.flight();
            r.0.answers(id, vec![Action::Done]);
            out(&mut r, true, case);
        }
        r.0.a.on_guard(GuardEv::Halt);
        r.0.a.show_bar();
        assert_eq!(*r.1.0.lock().unwrap(), ["stay", "leave"], "{case}");
    }
}

#[tokio::test]
async fn whoever_stopped_it_or_wants_to_be_asked_is_not_carried_along() {
    for case in ["stop", "off", "enough"] {
        let mut r = rig(&format!("carry-on-{case}"));
        r.a.cfg.session.go_on_s = if case == "off" { 0.0 } else { 3.0 };
        r.hear("打开设置里的声音");
        let id = r.flight();
        r.reply(id, click(500, 500));
        r.a.on_guard(GuardEv::Takeover(Touch::Button, None));
        r.executor(Kind::Aborted { typed: 0 }, false);
        r.presses();
        match case {
            "stop" => r.a.on_guard(GuardEv::Halt),
            "off" => {
                r.a.show_bar();
                assert_eq!(r.tag(), ("", false));
            }
            _ => {
                r.a.paused.as_mut().unwrap().0 -= Duration::from_secs(2);
                r.hear("不用了");
                let id = r.flight();
                r.answers(id, vec![Action::Done]);
            }
        }
        r.a.touch -= Duration::from_secs(30);
        r.silence(5000);
        assert!(!r.log().contains("\"itself\"") && r.asked() != Some("hands off"), "{case}");
    }
}

#[tokio::test]
async fn talk_that_led_to_nothing_opens_no_task() {
    let mut r = by_task("task-mistake");
    r.hear("他让我把那个打开看看");
    r.wait_answer(WaitFor::User);
    assert!(!r.a.open(), "the model has not taken anything up");
    r.talk("后来呢");
    later_on(&mut r, 5000);
    assert_eq!(r.asked(), Some("meanwhile"), "each sentence may be for it");
    r.wait_answer(WaitFor::User);
    assert!(!r.a.open());
}

/// Seen in a real run: he read, clicked something himself, and from then on nothing of what he read was heard.
#[tokio::test]
async fn it_draws_along_while_the_user_has_the_mouse_but_presses_nothing() {
    let mut r = agreed("task-mouse", true);
    r.talk("先打开设置，");
    later_on(&mut r, 1000);
    let id = r.flight();
    r.reply(id, click(500, 500));
    r.a.on_guard(GuardEv::Takeover(Touch::Button, None));
    r.executor(Kind::Aborted { typed: 0 }, false);
    assert!(r.a.paused.is_some());
    r.presses();
    r.a.on_tick();
    assert_eq!(r.asked(), None, "nothing without new words");
    r.talk("然后看左边这一栏，");
    later_on(&mut r, 1000);
    assert_eq!(r.asked(), Some("meanwhile"));
    assert!(r.a.notes(Reason::Meanwhile, false).contains("只能画和写"));
    let id = r.flight();
    r.answers(id, vec![draw("left", Pen::Box, &[(10, 100), (200, 900)]), click(100, 300), Action::Wait { on: WaitFor::User }]);
    assert!(r.marks().contains(&"left".to_string()) && r.presses().is_empty() && r.a.paused.is_some());
    r.a.look = None;
    // it is told to go on
    r.a.paused.as_mut().unwrap().0 -= Duration::from_secs(5);
    r.hear("你来点");
    assert_eq!((r.asked(), r.a.paused.is_none()), (Some("speech"), true));
}

/// "Right" is for the model to understand, in the middle of a text that is read out as well as after something small.
#[tokio::test]
async fn well_then_ends_nothing_by_itself() {
    let mut r = agreed("task-well", true);
    r.talk("好了");
    r.silence(500);
    assert!(r.a.open());
    r.silence(750);
    assert_eq!(r.asked(), Some("silence"));
    // and neither does a word that turns a request around take the name away
    r.talk("这不是记忆，");
    assert!(r.a.name.is_some());
    let mut r = by_task("task-well-small");
    r.hear("点一下保存");
    let id = r.flight();
    r.reply(id, click(9, 9));
    r.done(true);
    r.wait_answer(WaitFor::User);
    r.talk("好了");
    r.silence(500);
    assert!(!r.a.task.steps.is_empty());
}

/// An answer of plain text, the way it comes where steps are lines of text. Nothing at all if it is empty.
fn text_stream(text: &str) -> Vec<(u64, Value)> {
    static ANSWERS: AtomicU64 = AtomicU64::new(1);
    let n = ANSWERS.fetch_add(1, Ordering::Relaxed);
    let id = format!("msg_{n}");
    let mut out = vec![(40, json!({"type": "response.created", "response": {"id": format!("resp_t{n}")}}))];
    if !text.is_empty() {
        out.push((0, json!({"type": "response.output_text.delta", "item_id": id, "delta": text})));
        out.push((0, json!({"type": "response.output_text.done", "item_id": id, "text": text})));
    }
    let usage = json!({"input_tokens": 5800, "input_tokens_details": {"cached_tokens": 0}, "output_tokens": 18});
    out.push((10, json!({"type": "response.completed", "response": {"id": format!("resp_t{n}"), "service_tier": "fast", "usage": usage}})));
    out
}

/// The questions of a task whose steps come as lines of text, answered with these texts in order, until `is` is the case.
async fn told(name: &str, texts: &[&'static str], is: impl Fn(&Rig) -> bool) -> (Rig, Vec<Value>, Vec<String>) {
    let mut r = rig(name);
    let left = std::sync::Mutex::new(texts.to_vec().into_iter());
    let mut asked = r.on_a_line(move |_| Some(text_stream(left.lock().unwrap().next().unwrap_or("wait")))).await;
    Arc::make_mut(&mut r.a.vision).case.lines = true;
    r.a.cfg.model.max_parallel = 1;
    r.hear("查一下附近几家店几点关门");
    r.a.task.silence_looks = SILENCE_LOOKS;
    let did = r.until("the end", is).await;
    let all = std::iter::from_fn(|| asked.try_recv().ok()).collect();
    (r, all, did)
}

/// What the last question says about the answer before it.
fn told_that_nothing_was_there(q: &Value) -> bool {
    self::texts(q).contains("你上一次的回答里没有步骤")
}

fn count(r: &Rig, what: &str) -> usize {
    r.written().matches(what).count()
}

/// One sentence instead of a step, and nothing happened for 45 s (2026-12-30).
#[tokio::test]
async fn a_sentence_instead_of_a_step_is_asked_about_at_once() {
    let (r, asked, did) = told("only-text", &["click 100 100", "我接着看下一家店的营业时间", "click 300 100", "done"], |r| r.a.task.finished.is_some()).await;
    assert_eq!(did.len(), 2, "{did:?}");
    assert_eq!(asked.iter().map(told_that_nothing_was_there).collect::<Vec<_>>(), [false, false, true, false]);
    assert!(r.marks().is_empty() && count(&r, "\"ev\":\"trouble\"") == 0, "{}", r.written());
    assert_eq!(count(&r, "\"ev\":\"stalled\""), 1);
}

/// What it writes twice is what it has to say.
#[tokio::test]
async fn a_sentence_that_comes_twice_is_shown() {
    let (r, asked, _) = told("text-twice", &["click 100 100", "要回他什么？", "要回他什么？"], |r| r.a.task.finished.is_some()).await;
    assert_eq!((asked.len(), r.marks().len()), (3, 1), "{}", r.written());
    // a closer look in between is no progress, or it would go round in circles
    let (r, asked, _) = told("text-look", &["click 100 100", "要回他什么？", "wait", "要回他什么？"], |r| r.a.task.finished.is_some()).await;
    assert_eq!((asked.len(), r.marks().len()), (4, 1), "{}", r.written());
}

/// An answer with nothing in it: once more, then once more in a conversation of its own, and then the user is told. Nobody goes round in circles.
/// He once waited 18 s until he spoke himself (2026-12-30).
#[tokio::test]
async fn an_empty_answer_is_asked_about_twice_and_then_the_user_is_told() {
    let (mut r, asked, _) = told("empty", &["click 100 100", "", "click 300 100", "", "", "", "click 500 100", "done"], |r| count(r, "\"ev\":\"trouble\"") > 0).await;
    assert_eq!(asked.iter().map(told_that_nothing_was_there).collect::<Vec<_>>(), [false, false, true, false, true, true], "what came in between was progress");
    assert!(asked[5]["previous_response_id"].is_null() && r.written().contains("nothing came of it twice"));
    assert!(r.written().contains("\"what\":\"Lost\"") && r.a.task.resting && r.a.bar.is_none(), "{}", r.written());
    let before = r.a.counter;
    r.a.stood = Some(Instant::now() - STALLED * 2);
    r.follow(200);
    assert_eq!(r.a.counter, before, "it stays so");
    // the button beside the words
    r.a.try_again();
    r.until("the end", |r| r.a.task.finished.is_some()).await;
}

/// The net below all of it: whatever the reason, nobody is at work and nothing is waited for.
#[tokio::test]
async fn a_task_that_stands_still_is_taken_up_again() {
    let still = |r: &mut Rig| {
        r.a.task.last_heard = Instant::now() - Duration::from_secs(5);
        let was = r.a.stands_still();
        r.a.on_tick();
        r.a.stood = r.a.stood.map(|t| t - STALLED);
        r.a.on_tick();
        (was, r.asked())
    };
    let begun = |name: &str| {
        let mut r = rig(name);
        r.hear("查一下附近几家店几点关门");
        let id = r.flight();
        r.reply(id, Action::Click { x: 100, y: 100 });
        r.done(true);
        r.a.task.silence_looks = SILENCE_LOOKS;
        // the next question is lost, however that may come about
        r.a.flights.clear();
        r.a.look = None;
        r
    };
    let mut r = begun("still");
    for _ in 0..NUDGES {
        assert_eq!(still(&mut r), (true, Some("next step")), "{}", r.written());
        r.a.flights.clear();
    }
    still(&mut r);
    assert!(r.asked().is_none() && r.a.task.resting && r.written().contains("\"what\":\"Lost\""), "{}", r.written());
    // whatever is waited for, that is no standstill
    type Waits = fn(&mut Rig);
    let all: [(&str, Waits); 6] = [
        ("user", |r| r.a.task.resting = true),
        ("step", |r| r.a.task.step = true),
        ("agreed", |r| r.a.task.lasting = true),
        ("screen", |r| r.a.task.waiting = Some((Instant::now(), r.a.store.latest().unwrap()))),
        ("retry", |r| r.a.task.again = Some(Instant::now() + Duration::from_secs(60))),
        ("done", |r| r.a.task.finished = Some(Instant::now())),
    ];
    for (name, wait) in all {
        let mut r = begun(&format!("still-{name}"));
        wait(&mut r);
        assert!(!r.a.stands_still(), "{name}");
        assert_eq!(still(&mut r).0, false, "{name}");
        assert_eq!(count(&r, "\"ev\":\"stalled\""), 0, "{name}");
    }
}

/// People talk while it works, and it has nothing to say to that: whose turn it was before decides whether it goes on.
#[tokio::test]
async fn talk_that_is_not_answered_leaves_the_work_going() {
    for rested in [true, false] {
        let mut r = rig(if rested { "talk-rested" } else { "talk-working" });
        Arc::make_mut(&mut r.a.vision).case.lines = true;
        r.hear("查一下附近几家店几点关门");
        let id = r.flight();
        r.reply(id, Action::Click { x: 100, y: 100 });
        r.done(true);
        r.a.flights.clear();
        r.a.look = None;
        r.a.task.resting = rested;
        assert!(r.a.by_task());
        r.a.ask(Reason::Meanwhile);
        let id = r.flight();
        r.a.on_model(id, (1920, 1080), ModelEv::End { ms: 1, usage: json!({}), usd: 0.0, tier: "fast".into(), calls: vec![], tokens: 0, place: None });
        assert_eq!((r.asked(), r.a.task.resting), if rested { (None, true) } else { (Some("next step"), false) }, "{}", r.written());
    }
}
