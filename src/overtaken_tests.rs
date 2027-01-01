//! What becomes of a question that nobody waits for any more, and of the conversation it belongs to.
use super::*;
use super::overtaken::WORDS;

/// As with OpenAI: one question at a time, and none without a picture.
fn alone(name: &str) -> Rig {
    let mut r = rig(name);
    r.a.cfg.model.max_parallel = 1;
    r
}

/// As with a ChatGPT plan: one lane without a name, of which only the last answer is remembered; and single requests beside it.
async fn on_one_lane(r: &mut Rig, answers: Vec<Vec<(&'static str, Value)>>, beside: Vec<Vec<(&'static str, Value)>>) -> (mpsc::UnboundedReceiver<Value>, mpsc::UnboundedReceiver<Value>) {
    let state = std::sync::Mutex::new((VecDeque::from(answers), None::<String>));
    let (url, on_line) = crate::conversation::tests::stand_in(move |q| {
        let mut s = state.lock().unwrap();
        assert!(q.get("stream_id").is_none() && !q["input"].to_string().contains("configuration_update"), "a plan refuses both");
        if let Some(p) = q["previous_response_id"].as_str() {
            assert_eq!(Some(p), s.1.as_deref(), "everything before the last answer is forgotten");
        }
        let events = stream(&s.0.pop_front()?, 60);
        s.1 = events[0].1["response"]["id"].as_str().map(String::from);
        Some(events)
    })
    .await;
    let (http, single) = pretend_openai(Arc::new(std::sync::Mutex::new(beside.into()))).await;
    let line = crate::conversation::Line::new(&url, Auth::Key(Key::fake("test")), r.a.log.clone()).on_one_lane(true);
    crate::conversation::tests::connected(&line).await;
    r.with_model(http, Some(line));
    (on_line, single)
}

/// The answer over the lane is given up, as when the user corrects themselves, and the question is asked anew.
fn corrected(r: &mut Rig) {
    r.a.drop_for(WORDS, |_| true);
    r.a.ask(Reason::Speech);
}

pub fn lines(r: &Rig, ev: &str) -> Vec<serde_json::Value> {
    let all: String = std::fs::read_dir(&r.dir).unwrap().flatten().filter(|f| f.file_name().to_string_lossy().starts_with("run-")).map(|f| std::fs::read_to_string(f.path()).unwrap()).collect();
    all.lines().filter_map(|l| serde_json::from_str(l).ok()).filter(|v: &serde_json::Value| v["ev"] == ev).collect()
}

fn hand(r: &mut Rig, kind: Kind, notes: crate::executor::Notes) {
    let id = r.a.acting.as_ref().expect("a step is running").flight;
    r.end(id);
    let step = r.a.acting.as_ref().and_then(|a| a.running).expect("a step is running");
    let now = Instant::now();
    r.a.on_executed(Outcome { step, kind, hurried: false, rested: false, drifted: false, notes, started: Some(now), acted: now });
}

fn click(x: i32) -> (&'static str, Value) {
    ("click", json!({"x": x, "y": 100}))
}

fn all_of(asked: &mut mpsc::UnboundedReceiver<Value>) -> Vec<Value> {
    std::iter::from_fn(|| asked.try_recv().ok()).collect()
}

#[tokio::test]
async fn on_a_plan_everything_goes_over_the_one_line() {
    let mut r = alone("one-lane-waited");
    let (mut on_line, mut single) = on_one_lane(&mut r, vec![vec![click(100)], vec![("wait", json!({"for": "screen"}))], vec![click(200)], vec![("done", json!({}))]], vec![]).await;
    r.hear("点一下左边");
    r.until("the first step", |r| r.a.task.acts() == 1 && r.asked() == Some("next step")).await;
    let id = r.flight();
    r.hear("，再点右边");
    assert!(r.flight() == id && r.a.tails.is_empty() && r.a.dirty, "the answer that is on its way is waited for");
    r.until("the end", |r| r.a.task.finished.is_some()).await;
    let all = all_of(&mut on_line);
    assert!(all.len() == 4 && all[1..].iter().all(|q| q["previous_response_id"].is_string()) && single.try_recv().is_err(), "{}", r.written());
    assert!(texts(&all[2]).contains("再点右边"));
}

#[tokio::test]
async fn on_a_plan_the_conversation_goes_on_from_the_last_answer_whoever_wanted_it() {
    let mut r = alone("one-lane");
    let (mut on_line, mut single) = on_one_lane(&mut r, vec![vec![click(100)], vec![("task", json!({"name": "点来点去"})), click(200)], vec![("done", json!({}))]], vec![vec![click(300)]]).await;
    r.hear("点一下左边");
    r.until("the first step", |r| r.a.task.acts() == 1 && r.asked() == Some("next step")).await;
    r.hear("，再点右边");
    corrected(&mut r);
    assert!(r.a.tails.len() == 1 && r.a.flights.len() == 1, "the old answer is read to its end, and the new question does not wait for that");
    let did = r.until("the end", |r| r.a.task.finished.is_some()).await;
    assert_eq!(did, ["click(300, 100)"], "nothing of the answer that was given up");
    // the one beside it was told everything, with a sharp picture
    let q = single.recv().await.unwrap();
    assert!(q["previous_response_id"].is_null() && texts(&q).contains("点一下左边，再点右边") && texts(&q).contains("1920x1080 pixels") && single.try_recv().is_err(), "{}", texts(&q));
    let all = all_of(&mut on_line);
    assert_eq!(all.len(), 3, "{}", r.written());
    let told = outputs(&all[2]);
    assert!(told.iter().all(|t| t.starts_with("not carried out")) && !told.is_empty(), "{told:?}");
    assert!(texts(&all[2]).contains("Besides your last answer: click(167, 56) -> done"), "{}", texts(&all[2]));
}

#[tokio::test]
async fn on_a_plan_an_answer_that_only_waits_is_gone_on_from_as_well() {
    let mut r = alone("one-lane-waits");
    let (mut on_line, mut single) = on_one_lane(&mut r, vec![waits(), vec![("done", json!({}))]], vec![]).await;
    r.hear("帮我看一下");
    // one question for all words, or the script would be used up too early
    r.a.task.silence_looks = SILENCE_LOOKS;
    r.until("its end", |r| r.a.flights.is_empty()).await;
    r.hear("左边那个");
    r.a.task.silence_looks = SILENCE_LOOKS;
    r.until("the end", |r| r.a.task.finished.is_some() && r.a.flights.is_empty()).await;
    let all = all_of(&mut on_line);
    assert!(all.len() == 2 && all[1]["previous_response_id"].is_string() && single.try_recv().is_err());
    // when the lane breaks under an answer nobody wants, everything is told again
    assert!(r.a.head.is_some());
    r.hear("再看右边");
    corrected(&mut r);
    r.until("the break", |r| r.a.tails.is_empty()).await;
    assert!(r.a.head.is_none() && r.a.line_failures == 1);
}

#[tokio::test]
async fn an_answer_that_breaks_off_leaves_no_picture_behind() {
    let mut r = alone("no-picture-left");
    r.hear("打开记事本");
    let id = r.flight();
    r.reply(id, Action::Task { name: Some("记事本".into()), lasting: false });
    // it came over the line, where it cannot be called off
    r.a.flights.get_mut(&id).unwrap().abort = None;
    r.a.drop_flights(|_| true);
    assert!(r.a.tails.contains_key(&id), "its end may still come, and what it was about is kept for that");
    r.a.on_model(id, (1920, 1080), ModelEv::Failed("连接已断开".into()));
    assert!(r.a.tails.is_empty());
    assert_eq!(r.a.line_failures, 0, "with more than one lane the others go on");
}

/// Something has been marked, and the look at whether it came out well is on its way.
fn being_checked(name: &str) -> (Rig, u64) {
    let mut r = alone(name);
    r.hear("哪个是保存");
    let id = r.flight();
    r.answers(id, vec![draw("u1", Pen::Line, &[(300, 320), (380, 320)]), label("t1", 600, 400, "点这里保存"), Action::Wait { on: WaitFor::User }]);
    assert_eq!(r.wait_for_question(), Some("review"));
    let id = r.flight();
    (r, id)
}

#[tokio::test]
async fn a_look_at_our_own_marks_is_dropped_when_the_user_wants_something() {
    let (mut r, look) = being_checked("check-dropped");
    r.hear("点一下设置");
    let id = r.flight();
    assert!(id != look && r.a.flights.len() == 1 && r.asked() == Some("speech"));
    let up = lines(&r, "given_up");
    assert!(up.len() == 1 && up[0]["for"] == "check" && up[0]["asked"] == "review", "{up:?}");
    r.reply(id, Action::Click { x: 100, y: 100 });
    assert_eq!(r.presses().len(), 1);
}

#[tokio::test]
async fn a_look_that_is_about_to_begin_waits_for_the_question_about_the_words() {
    let (mut r, look) = being_checked("check-put-off");
    r.a.drop_flights(|_| true);
    r.a.look = Some((Instant::now() - Duration::from_secs(1), Reason::Review));
    r.a.task.engaged = true;
    r.begins("点一下设置");
    r.a.on_tick();
    assert!(r.asked().is_none() && r.a.look.is_some());
    later_on(&mut r, 2100);
    r.a.on_tick();
    assert!(r.asked().is_some_and(|w| w != "review") && r.a.look.is_none() && r.flight() != look, "{:?}", r.asked());
}

#[tokio::test]
async fn a_look_that_has_begun_to_put_something_right_is_not_taken_back() {
    let (mut r, look) = being_checked("check-begun");
    r.a.on_model(look, (1920, 1080), ModelEv::Growing { action: label("t1", 620, 420, "点") });
    r.hear("点一下设置");
    assert!(r.flight() == look && r.a.dirty);
    r.answers(look, vec![label("t1", 620, 420, "点这里保存")]);
    assert_eq!(r.asked(), Some("new words"), "and the words are not forgotten");
}

#[tokio::test]
async fn any_other_question_is_waited_for() {
    let mut r = alone("check-other");
    r.hear("打开记事本");
    let id = r.flight();
    r.hear("，写上明天开会");
    assert!(r.flight() == id && r.a.dirty && !r.written().contains("given_up"), "asking anew at every word starts later and hardly ends sooner");
}

#[tokio::test]
async fn wiping_and_the_next_step_fit_into_one_answer() {
    let marked = |name: &str| {
        let (mut r, look) = being_checked(name);
        r.answers(look, vec![Action::Done]);
        r.hear("好，帮我点一下");
        let id = r.flight();
        (r, id)
    };
    let (erase, click) = (|id: &str| Action::Erase { id: id.into() }, |x, y| Action::Click { x, y });
    let basis = |r: &Rig| r.jobs.try_iter().find_map(|j| if let Job::Do { action, basis, .. } = j { Some((action.describe(), basis.marks)) } else { None });
    let (mut r, id) = marked("wipe-along");
    r.reply(id, erase("t1"));
    r.reply(id, erase("u1"));
    r.reply(id, click(340, 300));
    let now = r.a.ink.watch.rev();
    assert_eq!(basis(&r), Some(("click(340, 300)".into(), now)), "the marks are as this answer has left them");
    assert!(r.marks().is_empty(), "{:?}", r.marks());
    assert_eq!(r.a.flights.keys().copied().collect::<Vec<_>>(), [id], "no question in between");
    // where the text lay the model has not seen anything yet
    let (mut r, id) = marked("wipe-under");
    let [x0, y0, x1, y1] = r.area("t1");
    r.answers(id, vec![erase("all"), click((x0 + x1) / 2, (y0 + y1) / 2)]);
    assert!(basis(&r).is_none() && r.asked() == Some("next step"));
    // nor does a later step of the same answer go there
    let (mut r, id) = marked("wipe-under-later");
    r.reply(id, erase("all"));
    r.reply(id, click(100, 100));
    r.reply(id, click((x0 + x1) / 2, (y0 + y1) / 2));
    assert!(r.presses().len() == 1 && r.a.acting.as_ref().unwrap().queue.is_empty() && r.a.acting.as_ref().unwrap().closed);
    // somebody else has changed the marks as well: that the model does not know
    let (mut r, id) = marked("wipe-closed");
    r.a.ink.run(Cmd::Erase { which: "t1".into() });
    r.reply(id, erase("u1"));
    r.reply(id, click(340, 300));
    assert_ne!(basis(&r).unwrap().1, r.a.ink.watch.rev());
    // wiped too late, it is left, and the steps after it are done all the same
    let (mut r, id) = marked("wipe-late");
    r.reply(id, click(340, 300));
    r.reply(id, erase("t1"));
    r.reply(id, click(100, 100));
    let a = r.a.acting.as_ref().unwrap();
    assert!(a.queue.len() == 1 && !a.closed && !r.marks().is_empty());
    // a new mark still has to be looked at first
    let (mut r, id) = marked("wipe-and-draw");
    r.answers(id, vec![erase("t1"), label("t2", 900, 400, "这里"), click(340, 300)]);
    assert!(basis(&r).is_none());
    // DeepSeek wipes with a function of its own, and what comes after it is done just the same
    let (mut r, id) = marked("wipe-deepseek");
    r.a.cfg.provider.api = crate::config::Api::DeepSeek;
    r.reply(id, erase("t1"));
    r.reply(id, click(340, 300));
    assert!(basis(&r).is_some() && r.marks() == ["u1"]);
}

#[tokio::test]
async fn nobody_waits_for_what_a_step_that_was_left_out_would_have_done() {
    let (mut r, look) = being_checked("left-out");
    r.answers(look, vec![Action::Done]);
    r.hear("好，帮我点一下");
    let id = r.flight();
    let [x0, y0, x1, y1] = r.area("t1");
    let under = Action::Click { x: (x0 + x1) / 2, y: (y0 + y1) / 2 };
    r.answers(id, vec![Action::Erase { id: "all".into() }, under, Action::Wait { on: WaitFor::Screen }]);
    assert!(r.presses().is_empty() && r.asked() == Some("next step") && r.a.task.screen_waits == 0, "it is asked at once, and not when the screen has not moved");
    // whoever has only wiped may well wait for the screen
    let (mut r, look) = being_checked("wiped-and-waits");
    r.answers(look, vec![Action::Done]);
    r.hear("好，看看下完没有");
    let id = r.flight();
    r.answers(id, vec![Action::Erase { id: "all".into() }, Action::Wait { on: WaitFor::Screen }]);
    assert!(r.asked().is_none() && r.a.task.screen_waits == 1);
}

#[tokio::test]
async fn it_is_told_when_a_page_does_not_move_any_more() {
    let after = |name: &str, action: Action, over: Over| {
        let mut r = alone(name);
        r.hear("翻到最下面");
        let id = r.flight();
        r.reply(id, action);
        let waited = Some((Duration::from_millis(320), over));
        hand(&mut r, Kind::Done { changed: over != Over::Nothing }, crate::executor::Notes { waited, ..Default::default() });
        r.a.task.steps.last().unwrap().result.clone()
    };
    let down = || Action::Scroll { x: 900, y: 500, down: true, notches: 20 };
    assert_eq!(after("scroll-end", down(), Over::Nothing), super::STUCK);
    assert_eq!(after("scroll-on", down(), Over::Still), super::DONE);
    assert_eq!(after("click-nothing", Action::Click { x: 100, y: 100 }, Over::Nothing), super::DONE, "that is for it to see");
}

#[tokio::test]
async fn the_log_tells_the_way_from_the_words_to_the_hand() {
    let mut r = alone("log-first");
    r.hear("打开记事本");
    corrected(&mut r);
    let id = r.flight();
    r.reply(id, Action::Click { x: 100, y: 100 });
    assert!(lines(&r, "first_act").is_empty(), "the hand is still on its way");
    let waited = Some((Duration::from_millis(420), crate::frame::Over::Still));
    hand(&mut r, Kind::Done { changed: true }, crate::executor::Notes { waited, ..Default::default() });
    let first = lines(&r, "first_act");
    assert!(first.len() == 1 && first[0]["id"] == id && first[0]["questions"] == 2 && first[0]["given_up"] == 1, "{first:?}");
    assert!(["spoke_ms", "words_came_ms", "first_asked_ms", "asked_ms", "decided_ms", "hand_ms", "pressing_ms", "total_ms"].iter().all(|k| first[0][k].is_i64()), "{first:?}");
    let step = &lines(&r, "step")[0];
    assert!(step["waited_ms"] == 420 && step["wait_over"] == "still" && step["only_color"].is_null(), "{step}");
    // the next step is not about new words
    let id = r.flight();
    r.reply(id, Action::Click { x: 500, y: 100 });
    r.done(true);
    assert_eq!(lines(&r, "first_act").len(), 1);
}

#[tokio::test]
async fn the_log_tells_what_became_of_a_press_that_was_held_back() {
    let mut r = alone("log-held");
    r.hear("点保存");
    for (x, same) in [(104, true), (700, false)] {
        let id = r.flight();
        r.reply(id, Action::Click { x: 100, y: 100 });
        assert_eq!(r.presses().len(), 1);
        let lit = crate::frame::Recolored { changed: 0.8, alike: Some(0.97), contrast: (60.0, 55.0), shift: [-20.0, -20.0, -4.0] };
        hand(&mut r, Kind::Stale(crate::executor::TARGET_CHANGED), crate::executor::Notes { waited: None, recolored: Some([Some(lit), Some(lit)]), ..Default::default() });
        assert!(r.presses().is_empty(), "nothing is pressed because of it");
        let step = lines(&r, "step").pop().unwrap();
        assert!(step["only_color"] == true && step["changed_target"][0]["alike"] == 0.97, "{step}");
        let id = r.flight();
        r.reply(id, Action::Click { x, y: 100 });
        let after = lines(&r, "after_held_back").pop().unwrap();
        assert!(after["same_place"] == same && after["id"] == id, "{after}");
        r.done(true);
        r.presses();
    }
    assert_eq!(lines(&r, "after_held_back").len(), 2);
}

#[tokio::test]
async fn the_log_tells_when_it_was_looked_at_too_early() {
    for (name, then, says) in [("log-early", Action::Wait { on: WaitFor::Screen }, true), ("log-right", Action::Done, false)] {
        let mut r = alone(name);
        r.hear("点一下设置");
        let id = r.flight();
        r.reply(id, Action::Click { x: 100, y: 100 });
        hand(&mut r, Kind::Done { changed: true }, Default::default());
        assert_eq!(r.asked(), Some("next step"));
        let id = r.flight();
        r.answers(id, vec![then]);
        let early = lines(&r, "too_early");
        assert!(early.len() == says as usize && early.iter().all(|e| e["asked"] == "next step" && e["after_step_ms"].is_u64()), "{early:?}");
        let until = Instant::now() + Duration::from_secs(4);
        while says && lines(&r, "waited").is_empty() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!says || lines(&r, "waited")[0]["over"] == "nothing moved");
    }
}

#[tokio::test]
async fn the_log_tells_the_same_about_typed_words() {
    let mut r = alone("log-typed");
    r.a.hearing = Hearing::Held(None);
    r.a.task = Task::new(1, true);
    r.a.on(Ev::Typed(crate::console_input::Typed::Line("打开计算器".into())));
    let id = r.flight();
    r.reply(id, Action::Click { x: 100, y: 100 });
    hand(&mut r, Kind::Done { changed: true }, Default::default());
    let first = lines(&r, "first_act");
    assert!(first.len() == 1 && first[0]["id"] == id && first[0]["questions"] == 1 && first[0]["total_ms"].is_i64(), "{first:?}");
}

#[tokio::test]
async fn a_place_that_is_not_on_the_picture_is_not_pressed_at_its_edge() {
    let mut r = alone("beside");
    let mut asked = r.on_a_line(rules(vec![("点一下设置", vec![("click", json!({"x": 5000, "y": 100}))]), ("", vec![click(100)]), ("", vec![("done", json!({}))])])).await;
    r.a.cfg.model.max_parallel = 1;
    r.hear("点一下设置");
    let did = r.until("the end", |r| r.a.task.finished.is_some()).await;
    assert!(did.len() == 1 && did[0].starts_with("click(") && !did[0].contains("1919"), "{did:?}");
    let all = all_of(&mut asked);
    let told = outputs(&all[1]);
    assert!(told.len() == 1 && told[0].starts_with("not carried out: there is no such place on the picture: (5000, 100); it is "), "{told:?}");
    assert_eq!(lines(&r, "beside_the_picture").len(), 1);
    // the pointer does not even go there, and a later step of the same answer is sent back as well
    let mut r = alone("beside-later");
    r.hear("点一下设置");
    let id = r.flight();
    r.a.on_model(id, (1920, 1080), ModelEv::Aim { x: -40, y: 100 });
    assert!(r.a.acting.is_none());
    r.reply(id, Action::Click { x: 1920, y: 1080 });
    r.reply(id, Action::Drag { x: 100, y: 100, to: (100, 1300) });
    r.reply(id, Action::Click { x: 300, y: 300 });
    let a = r.a.acting.as_ref().unwrap();
    assert!(a.queue.is_empty() && a.closed && r.presses() == ["click(1919, 1079)"], "the edge itself is a place like any other");
}

/// The user allows the fast tier in the meantime, or gets a larger plan. Nobody may have to sign in again for that.
#[tokio::test]
async fn the_fast_tier_is_found_again_when_the_account_has_got_it() {
    use crate::fast::{Why, kept, settings_opened};
    let mut r = alone("fast-again");
    // Only a tier refusal should repeat a request. Keep both the look after a pause and the hedge beyond Rig::until's 8 s limit.
    r.a.cfg.live.pause_ms = 10_000;
    r.a.cfg.model.hedge_ms = 10_000;
    // what is found out is kept for the whole test run
    r.a.cfg.provider.url = "https://fast-again.test/v1".into();
    let has = |why| kept(false, "https://fast-again.test/v1", "gpt-6.1-terra") == why;
    let allowed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let yes = allowed.clone();
    let mut asked = r
        .on_a_line(move |q| {
            let no = json!({"type": "error", "status": 400, "error": {"type": "invalid_request_error", "param": "service_tier", "message": "The requested service tier is not allowed for this project."}});
            Some(if q.get("service_tier").is_some() && !yes.load(Ordering::Relaxed) { vec![(0, no)] } else { stream(&[("done", json!({}))], 20) })
        })
        .await;
    let tiers = |all: &[Value]| all.iter().map(|q| q["service_tier"].as_str().map(String::from)).collect::<Vec<_>>();
    let fast = || Some("fast".to_string());
    r.hear("看一下左边");
    r.until("the first end", |r| r.a.task.finished.is_some() && r.a.flights.is_empty() && has(Some(Why::Refused))).await;
    let all = all_of(&mut asked);
    assert_eq!(tiers(&all), [fast(), None], "{}", r.written());
    assert!(all[0]["input"] == all[1]["input"] && r.a.line_failures == 0 && lines(&r, "ask").len() == 1, "for the user it was one question");
    allowed.store(true, Ordering::Relaxed);
    r.hear("再看右边");
    r.until("the second end", |r| r.a.task.finished.is_some() && r.a.flights.is_empty()).await;
    assert!(tiers(&all_of(&mut asked)).iter().all(Option::is_none) && has(Some(Why::Refused)), "nobody can know of it yet");
    settings_opened();
    let line = r.a.vision.line.clone().unwrap();
    let before = line.number();
    r.until("a new connection", |_| line.number().is_some_and(|n| Some(n) != before)).await;
    assert!(r.a.head.is_none() && has(Some(Why::Refused)), "the settings say what is known, until it is known better");
    r.hear("再看中间");
    r.until("the third end", |r| r.a.task.finished.is_some() && r.a.flights.is_empty() && has(None)).await;
    let all = all_of(&mut asked);
    assert!(all.len() == 1 && tiers(&all) == [fast()] && all[0]["previous_response_id"].is_null(), "{}", r.written());
}

/// It is often known that another window is in front before there is a picture of it. Asked at once, the old picture would go out once more.
#[tokio::test]
async fn another_window_is_asked_about_with_a_picture_of_it() {
    // so many milliseconds after the news the picture is there; None: never, as with a window that nobody can see
    for (name, comes) in [("late", Some(120)), ("before", Some(0)), ("never", None)] {
        let mut r = rig(&format!("another-window-{name}"));
        let screen = &r.a.cfg.screen;
        let (quiet, late) = (Duration::from_millis(screen.quiet_ms), Duration::from_millis(screen.first_change_ms));
        r.hear("点一下确定");
        let id = r.flight();
        if comes == Some(0) {
            r.a.store.push(flat(1920, 1080, 90));
            std::thread::sleep(quiet + Duration::from_millis(30));
        }
        r.a.flights.get_mut(&id).unwrap().basis.foreground = 1;
        let t0 = Instant::now();
        r.a.on_tick();
        assert!(r.a.flights.is_empty());
        if let Some(ms @ 1..) = comes {
            std::thread::sleep(Duration::from_millis(ms));
            r.a.store.push(flat(1920, 1080, 90));
        }
        while r.a.flights.is_empty() {
            let e = tokio::time::timeout(Duration::from_secs(5), r._ev.recv()).await.expect("it is asked again").unwrap();
            if matches!(e, Ev::ScreenWaited(_)) {
                r.a.on(e);
            }
        }
        let (took, shade) = (t0.elapsed(), r.a.flights.values().next().unwrap().basis.frame.bgra[0]);
        assert_eq!((r.asked(), shade), (Some("screen"), if comes.is_some() { 90 } else { 200 }), "{name}");
        match name {
            "before" => assert!(took < late, "what is there already is not waited for: {took:?}"),
            "late" => assert!(took >= Duration::from_millis(120) + quiet, "until it stands still: {took:?}"),
            _ => assert!(took >= late && took < late * 3, "not for long: {took:?}"),
        }
    }
}
