//! An open microphone without Live: what is sent and when, what the words lead to, and who has to agree before anything is done.
use super::*;
use crate::config::{Api, Pace};
use crate::transcriber::{Transcriber, tests as service};
use crate::voice::{self, tests::noise};

fn open(name: &str) -> Rig {
    let mut r = rig(name);
    r.a.hearing = Hearing::Open(Arc::new(Transcriber::new(service::to(Api::DeepSeek, "http://127.0.0.1:9/"), Key::fake("k")).unwrap()));
    (r.a.cfg.provider.api, r.a.cfg.provider.pace, r.a.cfg.provider.ahead) = (Api::DeepSeek, Pace::Fast, true);
    // it has been listening for a while
    r.a.deaf_until -= Duration::from_secs(60);
    r
}

const CLICK: Action = Action::Click { x: 100, y: 100 };

impl Rig {
    /// Somebody said this for half a second, and since then `ago` ms have passed. `more`: they are speaking already again.
    fn said(&mut self, text: &str, ago: u64, more: bool) {
        let ended = Instant::now() - Duration::from_millis(ago);
        self.a.on_listen(ListenEv::Words { text: text.into(), began: ended - Duration::from_millis(500), ended, more });
        self.a.on_tick();
    }
    /// Whether all of it so far was meant for us, and whether it is enough to begin with.
    fn verdict(&mut self, meant: f64, clear: bool) {
        let (task, heard) = (self.a.task.id, self.a.task.heard.len());
        self.a.on(Ev::Meant(Meant { task, heard, again: false, aside: false, ms: 400, meant: Ok(meant), clear }));
        self.a.on_tick();
    }
    /// Why each question with a picture was asked, and whether its answer still has to wait.
    fn asked_now(&self) -> Vec<(&'static str, bool)> {
        self.a.flights.values().filter(|f| !f.quick && !f.used).map(|f| (f.why, f.ahead.is_some())).collect()
    }
}

#[tokio::test]
async fn the_first_step_waits_for_the_word_that_it_is_wanted() {
    let mut r = open("open-ahead");
    r.said("点一下这个按钮。", 900, false);
    assert_eq!(r.asked_now(), [("ahead", true)]);
    assert!(r.a.flights.values().any(|f| f.quick && f.ahead.is_some()), "and the quick one");
    assert_eq!(r.tag().0, "", "nobody knows yet whether it is for us");
    // the answer is here first, and nothing comes of it
    let id = r.flight();
    r.reply(id, CLICK);
    for _ in 0..3 {
        r.a.on_tick();
    }
    assert!(r.presses().is_empty() && r.a.acting.is_none() && r.asked_now() == [("ahead", true)]);
    r.verdict(0.99, true);
    assert_eq!(r.presses(), ["click(100, 100)"], "at once, without another question");
    assert!(r.asked_now().iter().all(|q| q.0 == "ahead" && !q.1), "{:?}", r.asked_now());
    // the other way round: once it is wanted, the answer counts as it comes
    let mut r = open("open-ahead-2");
    r.said("点一下这个按钮。", 900, false);
    let id = r.flight();
    r.verdict(0.99, true);
    assert!(r.presses().is_empty() && r.asked_now() == [("ahead", false)]);
    r.a.on_tick();
    assert_eq!(r.asked_now().len(), 1, "it was known that these were all the words, so nobody asks again because of silence");
    r.reply(id, CLICK);
    assert_eq!(r.presses(), ["click(100, 100)"]);
}

#[tokio::test]
async fn what_is_not_for_us_leads_to_nothing() {
    let mut r = open("open-chatter");
    r.said("他昨天说那个按钮要点一下。", 900, false);
    let id = r.flight();
    r.reply(id, CLICK);
    r.verdict(0.2, true);
    assert!(r.a.flights.is_empty() && r.presses().is_empty() && !r.a.task.engaged);
    // people talk to each other: nothing is asked ahead any more, but whatever is for us still is asked about
    r.said("对，他就是这么说的。", 900, false);
    assert!(r.a.flights.is_empty());
    r.verdict(0.5, true);
    assert_eq!(r.asked_now(), [("speech", false)], "rather once too often than not at all");
    // what was nearly for us does not make it chatter: the next one is thought about ahead again
    let mut r = open("open-nearly");
    r.said("嘿，那谁。", 900, false);
    r.verdict(0.45, true);
    assert!(r.a.flights.is_empty() && !r.a.task.engaged, "not sure enough");
    r.said("把窗口关了。", 900, false);
    assert_eq!(r.asked_now(), [("ahead", true)]);
    // what is forgotten again has cost nothing but the verdict
    let mut r = open("open-forgotten");
    r.a.cfg.provider.ahead = false;
    r.said("今天真冷。", 900, false);
    r.verdict(0.0, true);
    assert!(r.a.flights.is_empty());
    r.silence(9000);
    assert!(r.a.task.heard.is_empty());
}

#[tokio::test]
async fn whoever_judges_knows_what_we_have_answered() {
    let mut r = open("open-answer");
    r.said("查一下图书馆开了没。", 900, false);
    assert_eq!(r.a.last_line().unwrap(), (String::new(), "查一下图书馆开了没。".into()));
    let id = r.flight();
    r.verdict(0.99, true);
    let answer = format!("已经开了，\n今天到 21:00。{}", "很长".repeat(400));
    r.answers(id, vec![say_so(&answer, true)]);
    r.a.chatter = Some(Instant::now());
    // nobody has said anything since, so there is nothing new to judge
    assert_eq!(r.a.last_line().unwrap().1, "查一下图书馆开了没。");
    r.a.lines.iter_mut().for_each(|l| l.at -= Duration::from_secs(5));
    r.said("居然开了吗？", 100, false);
    let (before, last) = r.a.last_line().unwrap();
    assert_eq!(last, "居然开了吗？", "not in one line with the answer");
    assert!(before.starts_with("听到：查一下图书馆开了没。\n助手：已经开了， 今天到 21:00。很长") && before.lines().count() == 2, "{before}");
    assert!(before.chars().count() < 340, "the beginning of it is enough");
    // whoever is answered is no longer among people who only talk to each other
    r.a.we_said("好的");
    assert!(r.a.chatter.is_none());
    // with a key held there is no such question
    let mut r = rig("open-answer-held");
    r.a.we_said("好的");
    assert!(r.a.lines.is_empty());
}

#[tokio::test]
async fn a_verdict_counts_only_for_all_of_the_words() {
    let mut r = open("open-late");
    r.said("他说", 500, true);
    let (task, heard) = (r.a.task.id, r.a.task.heard.len());
    r.said("把窗口关了", 500, false);
    r.a.on(Ev::Meant(Meant { task, heard, again: false, aside: false, ms: 400, meant: Ok(0.99), clear: true }));
    assert_eq!(r.asked_now(), [("ahead", true)], "asked with all of them, and still waiting");
    assert!(r.a.task.heard == "他说把窗口关了" && !r.a.task.engaged);
    // no answer: asked once more, and then it is not for us
    let heard = r.a.task.heard.len();
    r.a.on(Ev::Meant(Meant { task, heard, again: false, aside: false, ms: 2000, meant: Err("超时".into()), clear: true }));
    assert_eq!(r.asked_now(), [("ahead", true)]);
    r.a.on(Ev::Meant(Meant { task, heard, again: true, aside: false, ms: 2000, meant: Err("超时".into()), clear: true }));
    assert!(r.a.flights.is_empty() && !r.a.task.engaged);
}

#[tokio::test]
async fn nobody_has_paused_while_somebody_speaks() {
    let mut r = open("open-more");
    r.a.cfg.live.ask_every_ms = 0;
    r.said("帮我在那个", 900, true);
    assert!(r.log().contains("somebody is speaking right now"), "{}", r.log());
    r.verdict(0.99, false);
    for _ in 0..3 {
        r.a.on_tick();
    }
    assert_eq!(r.asked_now(), [("ahead", true)], "for us, but not enough to begin with");
    // it was all the same: the answer that is there already counts
    r.a.on_listen(ListenEv::Coming(false));
    r.a.on_tick();
    assert_eq!(r.asked_now(), [("ahead", false)]);
    // whoever goes on speaking for long is looked at after a while in any case
    let mut r = open("open-long");
    r.said("帮我在那个", 900, true);
    r.verdict(0.99, false);
    later_on(&mut r, 3000);
    assert_eq!(r.asked_now(), [("ahead", false)]);
}

/// The same with another model at work: with a ChatGPT plan, or one that the user has brought along.
fn open_for(name: &str, api: Api) -> Rig {
    let mut r = open(name);
    (r.a.cfg.provider.api, r.a.cfg.provider.pace, r.a.cfg.provider.ahead) = (api, Pace::Fast, false);
    r
}

#[tokio::test]
async fn with_another_model_at_work_what_was_said_was_said_to_us() {
    for (name, api) in [("open-plan", Api::OpenAi), ("open-own", Api::Custom)] {
        let mut r = open_for(name, api);
        r.said("点一下这个按钮。", 900, false);
        assert_eq!(r.asked_now(), [("speech", false)], "{name}: at once, and nobody is asked whether it was meant for us");
        let id = r.flight();
        r.reply(id, CLICK);
        assert_eq!(r.presses(), ["click(100, 100)"]);
        assert!(!r.written().contains("\"meant\"") && r.written().contains("\"decision\""));
        // it is not a request at all: that is for the model to say, and then nothing has happened
        let mut r = open_for(&format!("{name}-talk"), api);
        r.said("晚上吃什么。", 900, false);
        r.wait_answer(WaitFor::User);
        r.silence(2500);
        assert!(r.presses().is_empty() && r.asked_now().is_empty(), "{name}: and it is not asked again because nobody says anything: {:?}", r.asked_now());
        assert!(r.a.bar().is_none_or(|b| b.text == "聆听中"), "{name}");
    }
}

#[tokio::test]
async fn a_plan_comes_first_where_one_is_needed() {
    let hard = |r: &mut Rig, hard| {
        let (task, steps) = (r.a.task.id, r.a.task.steps.len());
        r.a.on(Ev::Weighed(Weighed { task, steps, ms: 300, hard }));
    };
    let thinks = |r: &Rig| r.a.flights.values().filter(|f| !f.quick && !f.used).map(|f| (f.think, f.ahead.is_some())).collect::<Vec<_>>();
    const LONG: &str = "查一下明天去上海的高铁，挑最便宜的那班。";
    // with DeepSeek it is not even known yet whether it was meant for us
    let mut r = open("open-plan-first");
    r.said(LONG, 900, false);
    assert_eq!((thinks(&r), r.a.task.weighed), (vec![(false, true)], LONG.len()));
    hard(&mut r, Ok(true));
    assert_eq!(thinks(&r), [(true, true)]);
    assert!(r.a.notes("speech", true, false).contains("先把整条路想一遍"));
    r.verdict(0.99, true);
    assert_eq!(thinks(&r), [(true, false)]);
    // the first step is on its way already: then the next one is thought about
    let mut r = open_for("open-plan-late", Api::Custom);
    r.said(LONG, 900, false);
    let id = r.flight();
    r.reply(id, CLICK);
    hard(&mut r, Ok(true));
    assert_eq!(r.presses(), ["click(100, 100)"]);
    r.done(true);
    r.a.ask("next step");
    assert!(!thinks(&r).is_empty() && thinks(&r).iter().all(|t| *t == (true, false)), "{:?}", thinks(&r));
    // more is said before anything has come of it: the plan is still wanted
    let mut r = open_for("open-plan-more-words", Api::Custom);
    r.said(LONG, 900, false);
    hard(&mut r, Ok(true));
    r.said("要靠窗的。", 900, false);
    assert!(r.a.task.think && !thinks(&r).is_empty() && thinks(&r).iter().all(|t| t.0), "{:?}", thinks(&r));
    // it turns around, or is called off: that is another matter
    r.said("不对，先打开记事本。", 900, false);
    assert!(thinks(&r).iter().all(|t| !t.0), "{:?}", thinks(&r));
    assert_eq!(r.a.task.weighed, r.a.task.heard.len(), "and it is asked about all of it");
    hard(&mut r, Ok(true));
    r.a.task.last_heard -= Duration::from_secs(3);
    r.said("停。", 700, false);
    assert!(!r.a.task.think && r.a.task.weighed == 0);
    // a few words more about the same thing are asked about, but not a mere yes
    let mut r = open_for("open-plan-few-words", Api::Custom);
    r.said(LONG, 900, false);
    let at = r.a.task.weighed;
    r.said("嗯，确认。", 900, false);
    assert_eq!(r.a.task.weighed, at);
    r.said("要靠窗的。", 900, false);
    assert_eq!(r.a.task.weighed, r.a.task.heard.len());
    // it needs none, or nobody knows: nothing changes
    for (n, no) in [Ok(false), Err("too late".into())].into_iter().enumerate() {
        let mut r = open_for(&format!("open-no-plan-{n}"), Api::OpenAi);
        r.said(LONG, 900, false);
        let id = r.flight();
        hard(&mut r, no);
        assert!(thinks(&r) == [(false, false)] && r.flight() == id);
    }
    // a short one is not even asked about, nor is one that is not complete
    let mut r = open_for("open-plan-short", Api::Custom);
    r.said("点一下这个按钮。", 900, false);
    assert_eq!(r.a.task.weighed, 0);
    let mut r = open_for("open-plan-more", Api::Custom);
    r.said(LONG, 900, true);
    assert_eq!(r.a.task.weighed, 0);
}

#[tokio::test]
async fn with_another_model_at_work_it_stands_by_as_well() {
    let mut r = open_for("open-standby", Api::Custom);
    r.said("点一下这个按钮。", 900, false);
    let id = r.flight();
    r.reply(id, CLICK);
    assert_eq!(r.presses(), ["click(100, 100)"]);
    r.done(true);
    r.a.drop_flights(|_| true);
    (r.a.look, r.a.dirty) = (None, false);
    r.a.ask("look");
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    assert!(r.a.task.finished.is_some() && r.a.stands_by() && r.a.open());
    let task = r.a.task.id;
    r.a.task.last_heard -= Duration::from_secs(3);
    r.said("再点一下旁边那个。", 900, false);
    assert!(!r.asked_now().is_empty() && r.a.task.id == task, "it goes on with the same task");
    assert!(r.a.notes("silence", false, false).contains("秒前就办完了"), "{}", r.a.notes("silence", false, false));
    let id = r.flight();
    r.reply(id, Action::Click { x: 300, y: 100 });
    assert_eq!(r.presses(), ["click(300, 100)"]);
    assert!(r.a.task.finished.is_none(), "and it is at work again");
}

/// He has a page opened, and what he wants next comes in pieces. The model waits for the rest each time.
#[tokio::test]
async fn half_a_sentence_is_no_sign_that_nobody_means_us() {
    let begin = |name: &str, api: Api| {
        let mut r = open_for(name, api);
        r.a.cfg.model.quick = false;
        r.said("新建两个文本文档。", 900, false);
        if api == Api::DeepSeek {
            r.verdict(1.0, true);
        }
        let id = r.flight();
        r.reply(id, CLICK);
        r.done(true);
        r.a.drop_flights(|_| true);
        (r.a.look, r.a.dirty) = (None, false);
        r.a.ask("look");
        let id = r.flight();
        r.answers(id, vec![Action::Done]);
        assert!(r.a.stands_by());
        r
    };
    let half = |r: &mut Rig, text: &str| {
        r.a.drop_flights(|_| true);
        r.a.task.last_heard -= Duration::from_secs(2);
        r.said(text, 900, false);
        let id = r.flight();
        r.answers(id, vec![Action::Wait { on: WaitFor::User }]);
    };
    // the word on the side: was that for us at all?
    let aside = |r: &mut Rig, meant: Result<f64, String>| {
        let (task, heard) = (r.a.task.id, r.a.task.heard.len());
        r.a.on(Ev::Meant(Meant { task, heard, again: true, aside: true, ms: 400, meant, clear: true }));
    };

    // nobody can tell: it goes on standing by, but not for ever
    let mut r = begin("half-custom", Api::Custom);
    for text in ["好，那下一步要弄的是这个。", "第二张图旁边的那张。", "一整张图。", "就是那张。"] {
        half(&mut r, text);
        assert!(r.a.stands_by() && r.a.open(), "{text}");
    }
    let (since, _) = r.a.task.idle.unwrap();
    r.a.task.idle.as_mut().unwrap().0 = since - IDLE_MOST + Duration::from_secs(5);
    r.a.on_tick();
    assert!(r.a.stands_by());
    r.a.task.idle.as_mut().unwrap().0 = since - IDLE_MOST;
    r.a.on_tick();
    assert!(!r.a.stands_by(), "three minutes of that are enough");

    // what is done in between begins all of it anew
    let mut r = begin("half-then-work", Api::Custom);
    half(&mut r, "好，那下一步要弄的是这个。");
    r.a.task.idle.as_mut().unwrap().0 -= IDLE_MOST - Duration::from_secs(1);
    r.said("第二张图，点一下。", 900, false);
    let id = r.flight();
    r.reply(id, CLICK);
    r.done(true);
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    assert!(r.a.stands_by() && r.a.task.idle.is_none());

    // where somebody can be asked, only a clear no counts
    let mut r = begin("half-deepseek", Api::DeepSeek);
    for (text, meant) in [("好，那下一步要弄的是这个。", Ok(0.9)), ("第二张图旁边的那张。", Err("no answer".into()))] {
        half(&mut r, text);
        let before = r.a.counter;
        aside(&mut r, meant);
        assert!(r.a.task.vain.0 == 0 && r.a.stands_by() && r.a.counter == before, "{text}: and nothing is asked again");
    }
    for n in 1..=IN_VAIN {
        half(&mut r, "你晚上想吃什么。");
        assert!(r.a.stands_by());
        aside(&mut r, Ok(0.1));
        aside(&mut r, Ok(0.1));
        assert_eq!((r.a.task.vain.0, r.a.stands_by()), (n, n < IN_VAIN), "once for every time");
    }
}

#[tokio::test]
async fn with_another_model_at_work_a_yes_waits_for_the_end_of_the_sentence_too() {
    let mut r = open_for("open-own-yes", Api::Custom);
    r.said("发出去。", 900, false);
    let id = r.flight();
    r.reply(id, Action::AskConfirm { what: "发送这条消息".into() });
    r.a.task.last_heard -= Duration::from_secs(3);
    r.said("确认", 900, true);
    assert!(r.a.confirm.is_some(), "there is more to come");
    r.said("一下收件人。", 900, false);
    assert!(r.a.confirm.is_none() && !r.log().contains(CONFIRMED), "{}", r.log());
    assert!(r.asked_now().iter().any(|q| q.0 == "speech"), "something else was wanted: {:?}", r.asked_now());
}

#[tokio::test]
async fn while_a_task_is_going_on_all_of_it_goes_to_the_model() {
    let mut r = open("open-task");
    r.said("点一下这个按钮。", 900, false);
    r.verdict(0.99, true);
    let id = r.flight();
    r.reply(id, CLICK);
    r.done(true);
    r.a.drop_flights(|_| true);
    (r.a.look, r.a.dirty) = (None, false);
    assert!(r.a.open());
    r.a.task.last_heard -= Duration::from_secs(3);
    r.said("他说往下一点。", 900, false);
    assert_eq!(r.asked_now(), [("silence", false)], "at once, and without a verdict");
    assert!(!r.a.flights.values().any(|f| f.quick));
    assert!(r.log().contains("点一下这个按钮。\n他说往下一点。"), "{}", r.log());
}

#[tokio::test]
async fn stop_stops_even_if_more_is_being_said() {
    let mut r = open("open-stop");
    r.said("点一下这个按钮。", 900, false);
    r.verdict(0.99, true);
    let id = r.flight();
    r.reply(id, CLICK);
    assert!(r.a.acting.is_some());
    r.a.task.last_heard -= Duration::from_secs(3);
    let task = r.a.task.id;
    r.said("停！", 700, true);
    assert!(r.a.task.id != task && r.a.stopped && r.a.flights.is_empty());
    // stopped with a key: what was said before that does not count, what is said right after it does
    r.a.on_guard(GuardEv::Stop);
    r.said("再点一下", 100, false);
    assert!(r.a.task.heard.is_empty() && r.a.flights.is_empty());
    std::thread::sleep(Duration::from_millis(40));
    let now = Instant::now();
    r.a.on_listen(ListenEv::Words { text: "打开记事本".into(), began: now - Duration::from_millis(20), ended: now, more: false });
    assert_eq!(r.a.task.heard, "打开记事本");
}

#[tokio::test]
async fn a_yes_is_not_taken_for_one_before_the_sentence_is_over() {
    let ask = |name: &str| {
        let mut r = open(name);
        r.said("发出去。", 900, false);
        r.verdict(0.99, true);
        let id = r.flight();
        r.reply(id, Action::AskConfirm { what: "发送这条消息".into() });
        assert!(r.a.confirm.is_some());
        r.a.task.last_heard -= Duration::from_secs(3);
        r
    };
    let mut r = ask("open-yes");
    r.said("确认", 900, true);
    assert!(r.a.confirm.is_some());
    r.said("一下收件人。", 900, false);
    assert!(r.a.confirm.is_some(), "that is no yes");
    r.verdict(0.99, true);
    assert!(r.a.confirm.is_none() && r.asked_now().iter().any(|q| q.0 == "speech"), "something else was wanted: {:?}", r.asked_now());
    let mut r = ask("open-yes-2");
    r.said("确认", 900, true);
    r.a.on_listen(ListenEv::Coming(false));
    r.a.on_tick();
    assert!(r.a.confirm.is_none());
}

/// After every change of the settings the work begins anew, and listens again only if this is not so.
#[tokio::test]
async fn whoever_has_switched_the_listening_off_is_not_listened_to_until_they_want_it() {
    let begin = |name: &str, live: bool| {
        let mut r = if live { rig(name) } else { open(name) };
        r.a.off = false;
        // no test opens the real one
        r.a.opts.source = Source::Mic("no such microphone".into());
        r
    };
    for live in [true, false] {
        let mut r = begin(&format!("off-{live}"), live);
        assert!(r.a.face().live && !r.a.face().off);
        r.a.on_guard(GuardEv::Halt);
        assert!(!r.a.face().off, "that ends what is being done, and what comes with it ends the listening");
        r.a.on_guard(GuardEv::Session(false));
        let f = r.a.face();
        assert!(f.off && !f.open && !f.mic);
        // a typed line is worked on, but it is no reason to listen. There is no money left, so no test looks at the real screen
        r.a.ledger.charge("model", 2.0, json!({}));
        r.a.on_typed(crate::console_input::Typed::Line("打开记事本".into()));
        assert!(r.a.quiet && r.a.face().off);
        r.a.quiet = false;
        // the button beside the line
        r.a.on_guard(GuardEv::Front(Press::Mic));
        assert!(!r.a.face().off);

        // the hotkey does both
        let mut r = begin(&format!("off-key-{live}"), live);
        r.a.on_guard(GuardEv::Toggle);
        assert!(r.a.face().off);
        r.a.on_guard(GuardEv::Toggle);
        assert!(!r.a.face().off);
        // while the connection is gone it wants to listen all the same, unless it is switched off then
        (r.a.session, r.a.reopen) = (None, Some(Instant::now() + Duration::from_secs(60)));
        assert!(r.a.face().lost && !r.a.face().off);
        r.a.on_guard(GuardEv::Toggle);
        assert!(r.a.face().off && !r.a.face().lost);

        // what has gone wrong is why the settings are changed, and then it goes on
        let mut r = begin(&format!("off-wrong-{live}"), live);
        r.a.on_listen(ListenEv::Down { error: Some("401 invalid_api_key".into()) });
        assert!(r.a.session.is_none() && !r.a.face().off);
    }
    // nobody has been there for long
    let mut r = begin("off-away", true);
    let long_ago = Instant::now() - Duration::from_secs(r.a.cfg.session.away_s + 1);
    (r.a.last_voice, r.a.task.touched, r.a.task.last_heard) = (long_ago, long_ago, long_ago);
    r.a.on_tick();
    assert!(r.a.session.is_none() && r.a.face().off);
}

/// The whole of the work, from the first moment to the last.
#[tokio::test]
async fn work_that_begins_switched_off_opens_no_microphone() {
    for begins in [false, true] {
        let mut r = open(&format!("off-begins-{begins}"));
        (r.a.session, r.a.opts.autostart, r.a.off) = (None, begins, !begins);
        r.a.opts.source = Source::Mic("no such microphone".into());
        // it takes the agent with it, and the rig wants to clean up after itself
        let r = std::mem::ManuallyDrop::new(r);
        let (a, rx) = unsafe { (std::ptr::read(&r.a), std::ptr::read(&r._ev)) };
        let tx = a.tx.clone();
        let user = async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let _ = tx.send(Ev::Leave);
        };
        tokio::join!(a.run(rx), user);
        assert_eq!(r.written().contains("NoMic"), begins, "it has tried to open one");
        let _ = std::fs::remove_dir_all(&r.dir);
    }
}

#[tokio::test]
async fn it_stays_open_and_remembers_the_last_lines() {
    let mut r = open("open-lines");
    r.a.cfg.session.away_s = 1;
    for n in 0..9 {
        r.a.lines.iter_mut().for_each(|l| l.at -= Duration::from_secs(5));
        r.said(&format!("第{n}句"), 100, false);
    }
    r.said("还有", 0, false);
    let lines: Vec<&str> = r.a.lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!((lines.len(), lines[0], lines[6]), (7, "第2句", "第8句还有"));
    r.a.stop_task("x");
    let long_ago = Instant::now() - Duration::from_secs(30);
    (r.a.last_voice, r.a.task.touched, r.a.task.last_heard) = (long_ago, long_ago, long_ago);
    r.a.on_tick();
    assert!(r.a.session.is_some(), "nobody said anything, and that costs nothing");
}

/// What the listener makes of this sound, all of it there at once. `reply`: what the service answers to each piece, by its number and its seconds;
/// the numbers of two that are sent together are a matter of luck.
async fn listened(name: &str, sound: Vec<Vec<i16>>, reply: impl Fn(usize, f64) -> (u16, &'static str) + Send + Sync + 'static) -> (Vec<String>, usize) {
    let r = rig(name);
    let (url, mut got) = service::stand_in(move |n, sent| {
        let (status, text) = reply(n, sent.samples.len() as f64 / audio::RATE as f64);
        (status, json!({"text": text}).to_string())
    })
    .await;
    let by = Arc::new(Transcriber::new(service::to(Api::DeepSeek, &url), Key::fake("k")).unwrap());
    let ((tx, rx), all) = (mpsc::unbounded_channel(), Arc::new(std::sync::Mutex::new(vec![])));
    let seen = all.clone();
    let t = tokio::spawn(open_mic::listen(by, rx, voice::Gate::default(), r.a.ledger.clone(), r.a.log.clone(), move |e| {
        seen.lock().unwrap().push(match e {
            ListenEv::Up { .. } => "up".into(),
            ListenEv::Coming(c) => format!("coming {c}"),
            ListenEv::Words { text, more, began, ended } => {
                assert!(began <= ended);
                format!("{text} {more}")
            }
            ListenEv::Warn(e) => format!("warn {}", e.contains("400")),
            _ => "?".into(),
        })
    }));
    for part in sound {
        part.chunks_exact(audio::CHUNK).for_each(|c| tx.send(c.to_vec()).unwrap());
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
    drop(tx);
    t.await.unwrap();
    let sent = std::iter::from_fn(|| got.try_recv().ok()).count();
    let all = all.lock().unwrap().clone();
    (all, sent)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn words_come_in_order_and_silence_sends_nothing() {
    let (speech, quiet) = (service::speech, |s| noise(s, 60));
    let (all, sent) = listened("listen-nothing", vec![quiet(6.0)], |_, _| (200, "?")).await;
    assert_eq!((all, sent), (vec!["up".to_string()], 0));
    // the first piece takes the longest
    let two = vec![[quiet(1.0), speech(1.0), quiet(0.6), speech(0.5), quiet(0.6)].concat()];
    let (all, sent) = listened("listen-order", two, |_, seconds| {
        let first = seconds > 1.0;
        if first {
            std::thread::sleep(Duration::from_millis(150));
        }
        (200, if first { "一" } else { "二" })
    })
    .await;
    assert_eq!((all.join(", ").as_str(), sent), ("up, coming true, 一 true, 二 false", 2));
    // a short gap is no pause: what was sent too early is not told
    let gap = vec![[quiet(1.0), speech(1.0), quiet(0.24)].concat(), [speech(1.0), quiet(0.6)].concat()];
    let (all, sent) = listened("listen-gap", gap, |_, seconds| (200, if seconds < 1.8 { "半句" } else { "整句" })).await;
    assert_eq!((all.join(", ").as_str(), sent), ("up, coming true, 整句 false", 2));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn noise_and_failures_hold_nobody_up() {
    let one = || [noise(0.4, 60), service::speech(0.5), noise(0.6, 60)].concat();
    // what turned out to be no words is no reason to wait the next time
    let (all, _) = listened("listen-noise", vec![one(), one(), one(), one()], |n, _| (200, if n < 2 { "。" } else { "好" })).await;
    assert_eq!(all.join(", "), "up, coming true, coming false, 好 false, coming true, 好 false");
    // and it is told once that the service fails, not every time
    let (all, _) = listened("listen-fails", vec![one(), one(), one(), one()], |n, _| if n == 2 { (200, "好") } else { (400, "") }).await;
    assert_eq!(all.iter().filter(|e| *e == "warn true").count(), 2, "{all:?}");
}
