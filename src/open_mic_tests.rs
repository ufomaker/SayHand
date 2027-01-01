//! An open microphone: what is sent and when, what the words lead to, and who has to agree before anything is done.
use super::*;
use crate::config::Api;
use crate::transcriber::{Transcriber, tests as service};
use crate::voice::{self, tests::noise};

fn open(name: &str) -> Rig {
    let mut r = rig(name);
    r.a.hearing = Hearing::Open(Ears::Writer(Arc::new(Transcriber::new(service::to(Api::DeepSeek, "http://127.0.0.1:9/"), Key::fake("k")).unwrap())));
    r.a.cfg.provider.api = Api::DeepSeek;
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
}

#[tokio::test]
async fn nobody_has_paused_while_somebody_speaks() {
    let mut r = open("open-more");
    r.a.cfg.live.ask_every_ms = 0;
    r.said("帮我在那个", 900, true);
    assert!(r.log().contains("somebody is speaking right now"), "{}", r.log());
    assert_eq!(r.whys(), ["speech"], "the model sees that there is more to come");
}

/// The same with another model at work.
fn open_for(name: &str, api: Api) -> Rig {
    let mut r = open(name);
    r.a.cfg.provider.api = api;
    r
}

#[tokio::test]
async fn what_was_said_was_said_to_us() {
    for (name, api) in [("open-gpt", Api::OpenAi), ("open-deepseek", Api::DeepSeek), ("open-own", Api::Custom)] {
        let mut r = open_for(name, api);
        r.said("点一下这个按钮。", 900, false);
        assert_eq!(r.whys(), ["speech"], "{name}: at once, and nobody is asked whether it was meant for us");
        let id = r.flight();
        r.reply(id, CLICK);
        assert_eq!(r.presses(), ["click(100, 100)"]);
        // it is not a request at all: that is for the model to say, and then nothing has happened
        let mut r = open_for(&format!("{name}-talk"), api);
        r.said("晚上吃什么。", 900, false);
        r.wait_answer(WaitFor::User);
        r.silence(2500);
        assert!(r.presses().is_empty() && r.whys().is_empty(), "{name}: and it is not asked again because nobody says anything: {:?}", r.whys());
        assert!(r.a.bar().is_none_or(|b| b.text == "聆听中"), "{name}");
    }
}

#[tokio::test]
async fn it_stands_by_after_the_end() {
    let mut r = open("open-standby");
    r.said("点一下这个按钮。", 900, false);
    let id = r.flight();
    r.reply(id, CLICK);
    assert_eq!(r.presses(), ["click(100, 100)"]);
    r.done(true);
    r.a.drop_flights(|_| true);
    (r.a.look, r.a.dirty) = (None, false);
    r.a.ask(Reason::Screen);
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    assert!(r.a.task.finished.is_some() && r.a.stands_by() && r.a.open());
    let task = r.a.task.id;
    r.a.task.last_heard -= Duration::from_secs(3);
    r.said("再点一下旁边那个。", 900, false);
    assert!(!r.whys().is_empty() && r.a.task.id == task, "it goes on with the same task");
    assert!(r.a.notes(Reason::Silence, false).contains("秒前就办完了"), "{}", r.a.notes(Reason::Silence, false));
    let id = r.flight();
    r.reply(id, Action::Click { x: 300, y: 100 });
    assert_eq!(r.presses(), ["click(300, 100)"]);
    assert!(r.a.task.finished.is_none(), "and it is at work again");
}

/// He has a page opened, and what he wants next comes in pieces.
#[tokio::test]
async fn after_the_end_nothing_to_do_ends_the_standby_but_not_after_half_a_sentence() {
    let begin = |name: &str| {
        let mut r = open(name);
        r.said("新建两个文本文档。", 900, false);
        let id = r.flight();
        r.reply(id, CLICK);
        r.done(true);
        r.a.drop_flights(|_| true);
        (r.a.look, r.a.dirty) = (None, false);
        r.a.ask(Reason::Screen);
        let id = r.flight();
        r.answers(id, vec![Action::Done]);
        assert!(r.a.stands_by());
        r
    };
    // `rest`: he is speaking on
    let next = |r: &mut Rig, text: &str, rest: bool, says: Action| {
        r.a.drop_flights(|_| true);
        r.a.task.last_heard -= Duration::from_secs(2);
        r.said(text, 900, rest);
        if rest {
            // nobody has paused, so it is asked after a while
            let every = r.a.cfg.live.ask_every_ms;
            later_on(r, every);
        }
        let id = r.flight();
        r.answers(id, vec![says]);
    };
    let wait = || Action::Wait { on: WaitFor::User };
    let mut r = begin("standby-half");
    for text in ["好，那下一步要弄的是这个。", "第二张图旁边的那张。", "一整张图。"] {
        next(&mut r, text, true, wait());
        assert!(r.a.stands_by() && r.a.open(), "{text}");
    }
    // to say once more that it is done is as little as to wait
    for says in [Action::Done, wait()] {
        let mut r = begin("standby-vain");
        for n in 1..=IN_VAIN {
            next(&mut r, "你晚上想吃什么。", false, says.clone());
            assert_eq!((r.a.task.vain.0, r.a.stands_by()), (n, n < IN_VAIN), "{says:?}");
        }
    }
    // what is done in between begins all of it anew
    let mut r = begin("standby-work");
    next(&mut r, "好，那下一步要弄的是这个。", false, wait());
    r.said("第二张图，点一下。", 900, false);
    let id = r.flight();
    r.reply(id, CLICK);
    r.done(true);
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    assert!(r.a.stands_by() && r.a.task.vain.0 == 0);
}

#[tokio::test]
async fn a_yes_waits_for_the_end_of_the_sentence() {
    let mut r = open("open-own-yes");
    r.said("发出去。", 900, false);
    let id = r.flight();
    r.reply(id, Action::AskConfirm { what: "发送这条消息".into(), then: vec![] });
    r.a.task.last_heard -= Duration::from_secs(3);
    r.said("确认", 900, true);
    assert!(r.a.confirm.is_some(), "there is more to come");
    r.said("一下收件人。", 900, false);
    assert!(r.a.confirm.is_none() && !r.log().contains(CONFIRMED), "{}", r.log());
    assert!(r.whys().iter().any(|q| *q == "speech"), "something else was wanted: {:?}", r.whys());
}

#[tokio::test]
async fn while_a_task_is_going_on_all_of_it_goes_to_the_model() {
    let mut r = open("open-task");
    r.said("点一下这个按钮。", 900, false);
    let id = r.flight();
    r.reply(id, CLICK);
    r.done(true);
    r.a.drop_flights(|_| true);
    (r.a.look, r.a.dirty) = (None, false);
    assert!(r.a.open());
    r.a.task.last_heard -= Duration::from_secs(3);
    r.said("他说往下一点。", 900, false);
    assert_eq!(r.whys(), ["silence"], "at once");
    assert!(r.log().contains("点一下这个按钮。\n他说往下一点。"), "{}", r.log());
}

#[tokio::test]
async fn what_is_said_after_the_key_that_stops_counts_again() {
    let mut r = open("open-stop");
    r.said("点一下这个按钮。", 900, false);
    let id = r.flight();
    r.reply(id, CLICK);
    assert!(r.a.acting.is_some());
    // what was said before that does not count, what is said right after it does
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
        let id = r.flight();
        r.reply(id, Action::AskConfirm { what: "发送这条消息".into(), then: vec![] });
        assert!(r.a.confirm.is_some());
        r.a.task.last_heard -= Duration::from_secs(3);
        r
    };
    let mut r = ask("open-yes");
    r.said("确认", 900, true);
    assert!(r.a.confirm.is_some());
    r.said("一下收件人。", 900, false);
    assert!(r.a.confirm.is_none() && r.whys().iter().any(|q| *q == "speech"), "something else was wanted: {:?}", r.whys());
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
async fn it_stays_open_while_nobody_speaks() {
    let mut r = open("open-stays");
    r.a.cfg.session.away_s = 1;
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
    let t = tokio::spawn(open_mic::listen(by, rx, voice::Gate::open(r.a.cfg.live.respond()), r.a.ledger.clone(), r.a.log.clone(), move |e| {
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
