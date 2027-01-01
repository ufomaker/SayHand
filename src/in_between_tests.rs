//! The user says something new while a row of steps is being done. A row of three clicks is under way in all of these, and the first of them has
//! been handed over.
use super::*;

/// Returns the answer that wants the three clicks.
fn a_row(name: &str) -> Rig {
    let mut r = rig(name);
    r.hear("把这三个都点一遍");
    let id = r.flight();
    r.answers(id, vec![click(100, 100), click(300, 100), click(500, 100)]);
    assert_eq!(r.presses(), ["click(100, 100)"]);
    r
}

fn notepad() -> Action {
    Action::OpenApp { name: "记事本".into() }
}

fn nothing_to_do() -> Action {
    Action::Wait { on: WaitFor::User }
}

fn at(r: &Rig) -> u64 {
    r.a.generation.load(Ordering::Relaxed)
}

/// All steps so far, as the model is told of them.
fn steps(r: &Rig) -> Vec<String> {
    r.a.task.steps.iter().map(|s| format!("{} -> {}", s.text, s.result)).collect()
}

#[tokio::test]
async fn the_hand_goes_on_while_it_is_asked_and_after_an_addition() {
    let mut r = a_row("between-adds");
    let before = at(&r);
    r.hear("，弄完再打开记事本");
    assert_eq!((r.asked(), r.questions()), (Some("in between"), 1), "at once, not after the row");
    let id = r.flight();
    // nobody waits for the answer
    r.executor(Kind::Done { changed: true }, true);
    assert_eq!((r.presses(), at(&r)), (vec!["click(300, 100)".to_string()], before));
    r.reply(id, nothing_to_do());
    assert!(r.presses().is_empty() && r.questions() == 0, "nothing comes of the answer");
    r.end(id);
    // the same words are not asked about again
    r.silence(1000);
    r.silence(3000);
    assert_eq!(r.questions(), 0);
    r.executor(Kind::Done { changed: true }, true);
    assert_eq!((r.presses(), at(&r)), (vec!["click(500, 100)".to_string()], before));
    r.executor(Kind::Done { changed: true }, false);
    assert_eq!((r.asked(), r.questions()), (Some("next step"), 1));
    assert_eq!(steps(&r).len(), 3, "each of them once: {:?}", steps(&r));
    assert!(r.log().contains("弄完再打开记事本") && !r.log().contains("not done"), "{}", r.log());
    let id = r.flight();
    r.answers(id, vec![notepad()]);
    assert_eq!(r.presses(), ["open_app(\"记事本\")"], "and then what was added");
}

#[tokio::test]
async fn something_else_begins_after_the_step_being_done_and_the_rest_is_remembered() {
    let mut r = a_row("between-else");
    let before = at(&r);
    r.hear("，帮我打开记事本写个买牛奶");
    let id = r.flight();
    r.answers(id, vec![notepad(), text("买牛奶")]);
    assert!(r.presses().is_empty() && at(&r) == before, "the click is not broken off");
    assert!(r.a.next.is_spoken(), "but nobody looks long at what came of it");
    r.executor(Kind::Done { changed: true }, false);
    assert_eq!(r.presses(), ["open_app(\"记事本\")"]);
    let left = format!("click(300, 100), then click(500, 100) -> {}", ELSE_FIRST.0);
    assert!(steps(&r).contains(&left), "{:?}", steps(&r));
    r.executor(Kind::Done { changed: true }, true);
    assert_eq!(r.presses(), [text("买牛奶").describe()]);
    r.executor(Kind::Done { changed: true }, false);
    assert_eq!((r.asked(), r.questions()), (Some("next step"), 1));
    assert!(r.log().contains(ELSE_FIRST.0), "whoever goes on hears what is left: {}", r.log());
    // from what the screen shows by then
    let id = r.flight();
    r.answers(id, vec![click(300, 100), click(500, 100)]);
    assert_eq!(r.presses(), ["click(300, 100)"]);
}

#[tokio::test]
async fn a_text_being_typed_does_not_hold_up_something_else() {
    let mut r = rig("between-types");
    r.hear("写一段自我介绍");
    let id = r.flight();
    r.answers(id, vec![text("大家好，我是新来的同事，很高兴认识你们"), Action::Hotkey { keys: "enter".into() }]);
    r.presses();
    let before = at(&r);
    r.hear("，帮我打开计算器");
    let id = r.flight();
    r.answers(id, vec![Action::OpenApp { name: "计算器".into() }]);
    assert_eq!(at(&r), before + 1, "a few last letters are typed even so, and that is for the hand to say");
    assert!(r.presses().is_empty());
    r.executor(Kind::Aborted { typed: 14 }, false);
    assert_eq!(r.presses(), ["open_app(\"计算器\")"]);
    let all = steps(&r);
    assert!(all.iter().any(|s| s.ends_with("stopped after 14 of 19 characters; the last ones there are \"好，我是新来的同事，很高\", the rest is missing")), "{all:?}");
    assert!(all.iter().any(|s| s == &format!("hotkey(enter) -> {}", ELSE_FIRST.0)), "{all:?}");
}

#[tokio::test]
async fn it_is_asked_in_a_pause_too() {
    let mut r = a_row("between-pause");
    r.begins("，然后那个");
    assert_eq!(r.questions(), 0, "it is not clear yet what is wanted");
    r.silence(3000);
    assert_eq!(r.asked(), Some("in between"));
}

#[tokio::test]
async fn an_answer_that_still_comes_in_is_left_as_well() {
    let mut r = rig("between-stream");
    r.hear("把这五个都点一遍");
    let old = r.flight();
    r.reply(old, click(100, 100));
    r.reply(old, click(300, 100));
    r.presses();
    r.hear("，帮我打开记事本");
    let id = r.flight();
    assert_ne!(id, old);
    r.reply(id, notepad());
    // more of the old one
    r.reply(old, click(500, 100));
    r.executor(Kind::Done { changed: true }, false);
    assert_eq!(r.presses(), ["open_app(\"记事本\")"]);
    r.reply(old, click(700, 100));
    r.end(old);
    r.end(id);
    assert!(r.presses().is_empty());
    r.executor(Kind::Done { changed: true }, false);
    assert_eq!((r.presses().len(), r.asked()), (0, Some("next step")));
}

/// Some services take one question at a time, and that is over only with the last word of the answer.
#[tokio::test]
async fn whoever_remembers_nothing_is_asked_in_between_as_well() {
    let mut r = rig("between-one");
    (r.a.cfg.model.max_parallel, r.a.cfg.provider.api, r.a.cfg.provider.url) = (1, crate::config::Api::DeepSeek, "http://127.0.0.1:9/".into());
    r.hear("把这三个都点一遍");
    let old = r.flight();
    r.reply(old, click(100, 100));
    r.reply(old, click(300, 100));
    r.hear("，帮我打开记事本");
    assert_eq!((r.asked(), r.questions()), (Some("in between"), 1), "while the first answer is still being written");
    r.reply(old, click(500, 100));
    r.end(old);
    assert_eq!((r.asked(), r.questions()), (Some("in between"), 1), "and not once more when that is complete");
}

#[tokio::test]
async fn the_same_steps_written_once_more_are_not_done_twice() {
    let mut r = a_row("between-same");
    r.hear("，弄完再打开记事本");
    let id = r.flight();
    r.executor(Kind::Done { changed: true }, true);
    assert_eq!(r.presses(), ["click(300, 100)"]);
    r.answers(id, vec![Action::Pause { ms: 100 }, click(301, 101), click(500, 100), notepad()]);
    r.executor(Kind::Done { changed: true }, true);
    assert_eq!(r.presses(), ["click(500, 100)"]);
    r.executor(Kind::Done { changed: true }, false);
    assert_eq!((r.presses().len(), r.asked(), steps(&r).len()), (0, Some("next step"), 3), "{:?}", steps(&r));
}

#[tokio::test]
async fn the_model_can_call_it_off_and_the_user_at_once() {
    let mut r = a_row("between-done");
    let before = at(&r);
    r.hear("，剩下的不用点");
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    assert_eq!(at(&r), before + 1, "not even the step being done is finished");
    r.executor(Kind::Aborted { typed: 0 }, false);
    assert!(r.presses().is_empty() && r.a.task.finished.is_some() && r.questions() == 0);
}

/// 停, and a moment later 接着点: it hears which steps were done and which were not.
#[tokio::test]
async fn after_a_stop_the_next_question_tells_what_was_left() {
    let mut r = rig("between-stop-line");
    let press = |x: i32| ("click", json!({"x": x, "y": 100}));
    let mut asked = r
        .on_a_line(rules(vec![
            ("点一遍", vec![press(100), press(300), press(500)]),
            ("停", vec![("done", json!({}))]),
            ("接着点", vec![("wait", json!({"for": "user"}))]),
        ]))
        .await;
    r.a.cfg.live.pause_ms = 60_000;
    // only what the model says: the hand is slow, and the first click is still being done
    async fn slow_hand(r: &mut Rig, what: &str, until: impl Fn(&Rig) -> bool) {
        let t0 = Instant::now();
        while !until(r) {
            assert!(t0.elapsed() < Duration::from_secs(8), "{what}: {}", r.written());
            tokio::time::sleep(Duration::from_millis(5)).await;
            while let Ok(e) = r._ev.try_recv() {
                if matches!(e, Ev::Model(..)) {
                    r.a.on(e);
                }
            }
        }
    }
    r.hear("把这三个都点一遍");
    slow_hand(&mut r, "the row", |r| r.a.acting.as_ref().is_some_and(|a| a.queue.len() == 2) && r.a.tails.is_empty() && r.a.head.is_some()).await;
    r.hear("，停");
    slow_hand(&mut r, "the answer", |r| r.a.acting.as_ref().is_some_and(|a| a.queue.is_empty()) && r.a.tails.is_empty()).await;
    r.executor(Kind::Aborted { typed: 0 }, false);
    assert!(r.a.task.finished.is_some() && r.a.acting.is_none() && r.presses().len() <= 1, "nothing after the first");
    while asked.try_recv().is_ok() {}
    r.hear("，接着点");
    let q = asked.recv().await.unwrap();
    let told = outputs(&q).join("; ") + " | " + &texts(&q);
    assert!(told.contains(SPOKE.0) && told.contains("接着点"), "{told}");
}

#[tokio::test]
async fn whichever_comes_first_counts_once_the_row_is_over() {
    for first in ["between", "next step"] {
        let mut r = a_row(&format!("between-over-{}", first.len()));
        r.hear("，帮我打开记事本");
        let id = r.flight();
        for _ in 0..3 {
            r.executor(Kind::Done { changed: true }, false);
        }
        r.presses();
        assert_eq!((r.asked(), r.questions()), (Some("next step"), 2), "nobody stands still because of it");
        let next = r.flight();
        let (one, other) = if first == "between" { (id, next) } else { (next, id) };
        r.answers(one, vec![notepad()]);
        assert_eq!(r.presses(), ["open_app(\"记事本\")"], "{first}");
        r.answers(other, vec![notepad()]);
        r.executor(Kind::Done { changed: true }, false);
        assert!(r.presses().is_empty(), "only once: {first}");
    }
    // the other one goes on alone
    let mut r = a_row("between-over-wait");
    r.hear("，弄完再打开记事本");
    let id = r.flight();
    for _ in 0..3 {
        r.executor(Kind::Done { changed: true }, false);
    }
    r.answers(id, vec![nothing_to_do()]);
    assert_eq!((r.asked(), r.questions()), (Some("next step"), 1));
}

#[tokio::test]
async fn nothing_that_is_being_dragged_is_dropped_halfway() {
    let mut r = rig("between-drag");
    r.hear("把文件拖过去再点一下");
    let id = r.flight();
    let go = |x| Action::Move { x, y: 300 };
    r.answers(id, vec![go(100), Action::Hold { keys: "mouse_left".into() }, go(500), Action::Release, click(700, 100)]);
    r.executor(Kind::Done { changed: true }, true);
    assert_eq!(r.presses().len(), 2);
    r.hear("，帮我打开记事本");
    let id = r.flight();
    r.answers(id, vec![notepad()]);
    let mut did = vec![];
    for _ in 0..3 {
        r.executor(Kind::Done { changed: true }, true);
        did.extend(r.presses());
    }
    assert_eq!(did, [go(500).describe(), Action::Release.describe(), notepad().describe()], "{:?}", steps(&r));
}

#[tokio::test]
async fn a_question_that_fails_costs_nothing() {
    let mut r = a_row("between-fails");
    r.hear("，帮我打开记事本");
    let id = r.flight();
    r.a.on_model(id, (1920, 1080), ModelEv::Failed("no connection".into()));
    for x in [300, 500] {
        r.executor(Kind::Done { changed: true }, true);
        assert_eq!(r.presses(), [format!("click({x}, 100)")]);
    }
    r.executor(Kind::Done { changed: true }, false);
    assert_eq!(r.asked(), Some("next step"));
    assert!(r.log().contains("打开记事本"));
}

#[tokio::test]
async fn a_step_that_cannot_be_done_is_asked_about_with_the_new_words() {
    let mut r = a_row("between-stale");
    r.hear("，帮我打开记事本");
    let id = r.flight();
    r.executor(Kind::Stale(("the target area changed", "变了")), false);
    assert_eq!((r.asked(), r.questions()), (Some("stale"), 1));
    r.answers(id, vec![notepad()]);
    assert!(r.presses().is_empty(), "the one that knows more counts");
    // the answer was there already
    let mut r = a_row("between-stale-turns");
    r.hear("，帮我打开记事本");
    let id = r.flight();
    r.answers(id, vec![notepad()]);
    r.executor(Kind::Stale(("the target area changed", "变了")), false);
    assert_eq!(r.presses(), ["open_app(\"记事本\")"]);
}

#[tokio::test]
async fn a_question_is_answered_beside_the_row() {
    let mut r = a_row("between-answer");
    r.hear("，这是哪个网站");
    let id = r.flight();
    let answer = Action::Reply { near: None, look: Look::default(), stay: Stay::Keep, finished: false, text: "必应".into() };
    r.answers(id, vec![answer, nothing_to_do()]);
    assert!(r.marks().is_empty() && r.presses().is_empty(), "the click that is on its way would not be done any more");
    for x in [300, 500] {
        r.executor(Kind::Done { changed: true }, true);
        assert_eq!((r.marks().len(), r.a.marking.is_none()), (1, true), "it can be read while the clicks go on");
        assert_eq!(r.a.acting.as_ref().unwrap().basis.marks, r.a.ink.watch.rev(), "which know that it is there");
        assert_eq!(r.presses(), [format!("click({x}, 100)")]);
    }
    r.executor(Kind::Done { changed: true }, false);
    assert_eq!((r.asked(), r.questions()), (Some("next step"), 1));
    assert!(r.full().contains("必应"), "{}", r.full());
}

/// The user has said yes to it, and says something else before it is done.
#[tokio::test]
async fn what_cannot_be_taken_back_waits_for_the_answer() {
    for wanted in [true, false] {
        let mut r = a_row(&format!("between-agreed-{wanted}"));
        r.a.acting.as_mut().unwrap().agreed = true;
        r.hear("，帮我看看那边");
        let id = r.flight();
        r.executor(Kind::Done { changed: true }, true);
        std::thread::sleep(ROW_WAIT + Duration::from_millis(50));
        r.a.on_tick();
        assert!(r.presses().is_empty() && r.a.acting.is_some(), "not before it is clear");
        r.answers(id, vec![if wanted { nothing_to_do() } else { notepad() }]);
        assert_eq!(r.presses(), [if wanted { "click(300, 100)" } else { "open_app(\"记事本\")" }]);
    }
}

/// What the question says, and what the one after it says, in one conversation.
#[tokio::test]
async fn it_is_told_what_goes_on_and_the_next_one_hears_the_words_again() {
    let mut r = rig("between-line");
    let press = |x: i32| ("click", json!({"x": x, "y": 100}));
    let mut asked = r
        .on_a_line(rules(vec![
            ("点一遍", vec![press(100), press(300), press(500)]),
            ("弄完再打开", vec![("wait", json!({"for": "user"}))]),
            ("弄完再打开", vec![("open_app", json!({"name": "记事本"}))]),
        ]))
        .await;
    r.a.cfg.live.pause_ms = 60_000;
    r.hear("把这三个都点一遍");
    // the hand takes its time
    let t0 = Instant::now();
    while r.a.acting.as_ref().is_none_or(|a| a.queue.len() < 2) || !r.a.tails.is_empty() || r.a.head.is_none() {
        assert!(t0.elapsed() < Duration::from_secs(8), "{}", r.written());
        tokio::time::sleep(Duration::from_millis(5)).await;
        while let Ok(e) = r._ev.try_recv() {
            if matches!(e, Ev::Model(..)) {
                r.a.on(e);
            }
        }
    }
    r.hear("，弄完再打开记事本");
    let first = asked.recv().await.unwrap();
    assert!(texts(&first).contains("点一遍"));
    let q = asked.recv().await.unwrap();
    assert!(q["previous_response_id"].is_string(), "it goes on from the answer whose steps are being done");
    let (told, text) = (outputs(&q), texts(&q));
    assert!(told[0].contains(STARTED) && told[0].contains(FOLLOWS), "{told:?}");
    assert!(text.starts_with("The user says: ，弄完再打开记事本") && text.contains("still being done") && text.contains("click(") && text.contains("follow by themselves"), "{text}");
    assert!(text.contains(&r.a.vision.prompts.note("in_between", &[])) && !r.a.vision.prompts.note("in_between", &[]).is_empty());
    let did = r.until("the notepad", |r| r.a.task.steps.last().is_some_and(|s| s.text.starts_with("open_app"))).await;
    assert_eq!(did.len(), 4, "each of them once: {did:?}");
    let q = asked.recv().await.unwrap();
    assert!(texts(&q).contains("The user says: ，弄完再打开记事本"), "nothing came of the answer in between: {}", texts(&q));
    assert!(outputs(&q)[0].matches("done").count() >= 1 && !outputs(&q)[0].contains(FOLLOWS), "{:?}", outputs(&q));
    let log = r.written();
    for word in ["\"why\":\"in between\"", "\"new_words\"", "\"verdict\":\"wait\"", "after_last_word"] {
        assert!(log.contains(word), "{word}: {log}");
    }
}

/// The real hand on the keypad, nine steps in one answer, and something new is said (`words`) once two of them are done. The model takes 850 ms for
/// the first step of every answer. Returns everything the hand did with the time at which it was over, and when the words came.
async fn keypad_and_words(name: &str, words: Option<(&'static str, Vec<(&'static str, Value)>)>) -> (Vec<(String, u64)>, u64, Rig) {
    const AT: [(i32, i32); 7] = [(1200, 435), (740, 435), (1200, 575), (970, 435), (970, 575), (740, 575), (860, 726)];
    let mut r = rig(name);
    let sim = with_a_hand(&mut r, None);
    let all: Vec<(&'static str, Value)> = AT.iter().map(|p| ("click", json!({"x": (p.0 * 600 + 540) / 1080, "y": (p.1 * 600 + 540) / 1080}))).chain([("type_text", json!({"text": "收到"})), ("hotkey", json!({"keys": "enter"}))]).collect();
    let (screen, new) = (sim.clone(), std::sync::Mutex::new(words.clone()));
    let _questions = r
        .on_a_line(move |q| {
            let mut new = new.lock().unwrap();
            if new.as_ref().is_some_and(|n| texts(q).contains(n.0)) {
                return Some(stream(&new.take().unwrap().1, 850));
            }
            // it goes on from what the screen shows
            let at = screen.state().trim_start_matches('k').parse::<usize>().unwrap_or(9);
            let unhurried = |s: &(&'static str, Value)| [s.clone(), ("pause", json!({"ms": 250}))];
            Some(stream(&if at < 9 { all[at..].iter().flat_map(unhurried).collect() } else { waits() }, 850))
        })
        .await;
    r.hear("按顺序点一遍");
    r.a.task.silence_looks = SILENCE_LOOKS;
    let (t0, mut did, mut said) = (Instant::now(), vec![], 0);
    while sim.state() != "k_ok" {
        assert!(t0.elapsed() < Duration::from_secs(20), "{:?}\n{}\n{}", did, r.log(), r.written());
        while let Ok(e) = r._ev.try_recv() {
            let step = if let Ev::Executed(o) = &e { Some(o.step) } else { None };
            if matches!(e, Ev::Executed(_) | Ev::Model(..)) {
                r.a.on(e);
            }
            if let Some(a) = step.and_then(|id| r.a.task.steps.iter().find(|s| s.id == id)).map(|s| s.acts[0].clone()).filter(|a| !matches!(a, Action::Pause { .. })) {
                did.push((a.describe(), t0.elapsed().as_millis() as u64));
            }
        }
        if let (0, 2, Some(w)) = (said, did.len(), &words) {
            said = t0.elapsed().as_millis() as u64;
            r.hear(w.0);
        }
        r.a.on_tick();
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert!(r.written().matches("\"why\":\"in between\"").count() <= 1, "asked once: {}", r.written());
    (did, said, r)
}

fn longest_wait(did: &[(String, u64)]) -> u64 {
    did.windows(2).map(|w| w[1].1 - w[0].1).max().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_a_real_hand_nobody_notices_that_it_was_asked() {
    let (alone, _, _) = keypad_and_words("between-hand-alone", None).await;
    let (did, said, r) = keypad_and_words("between-hand-adds", Some(("，弄完再去关灯", waits()))).await;
    println!("longest wait between two steps: {} ms alone, {} ms with new words after {said} ms", longest_wait(&alone), longest_wait(&did));
    assert_eq!(did.iter().map(|d| &d.0).collect::<Vec<_>>(), alone.iter().map(|d| &d.0).collect::<Vec<_>>());
    assert!(longest_wait(&did) < longest_wait(&alone) + 150, "{alone:?}\n{did:?}");
    assert!(r.written().contains("\"verdict\":\"wait\""), "{}", r.written());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_a_real_hand_it_turns_and_comes_back() {
    let (did, said, r) = keypad_and_words("between-hand-else", Some(("，先按一下保存", vec![("hotkey", json!({"keys": "ctrl+s"}))]))).await;
    let at = did.iter().position(|d| d.0 == "hotkey(ctrl+s)").unwrap_or_else(|| panic!("it was never done: {did:?}\n{}", r.written()));
    println!("new words after {said} ms, done after {} ms, as step {}: {did:?}", did[at].1, at + 1);
    assert!(at < 8, "not only after the row");
    assert!(did[at].1 - said < 2400, "0.2 s for the end of the old answer, 0.9 s for the new one, and then only the step being done is finished");
    // the pretend screen does not show the last press, so whoever goes by the screen alone presses there again
    let mut pressed: Vec<_> = did.iter().map(|d| &d.0).filter(|d| d.starts_with("click(")).collect();
    pressed.dedup();
    assert_eq!(pressed.len(), 7, "nothing is done twice and nothing is left out: {did:?}");
    let log = r.written();
    assert!(log.contains("\"verdict\":\"something else first\"") && log.contains("\"turns\"") && log.contains("已改为执行新指令"), "{log}");
}

const OLD: Action = Action::Click { x: 218, y: 183 };

/// The words of his exam, with and without a key: 先看远澜 V27，不，看鸿图 H24. The question knew the 不, and was answered with the old one.
#[tokio::test]
async fn nobody_waits_for_what_may_come_after_a_no() {
    let mut r = rig("no-live");
    r.a.cfg.model.max_parallel = 2;
    r.hear("先看远兰V二十七");
    let id = r.flight();
    r.a.hears("。不");
    r.answers(id, vec![OLD, Action::Click { x: 700, y: 500 }]);
    assert_eq!(r.presses().len(), 1);
    r.hear("，看鸿图");
    assert_eq!(r.asked(), Some("in between"));
    let id = r.flight();
    r.answers(id, vec![Action::Click { x: 300, y: 300 }]);
    r.hands_done(true);
    assert_eq!(r.presses(), ["click(300, 300)"], "one step of the old, and then the new");
}

#[tokio::test]
async fn whoever_only_adds_something_takes_nothing_back() {
    for (name, first, then) in [("adds", "", "，顺便把发票也下载了"), ("adds-no", "。不", "错，顺便把发票也下载了"), ("adds-not", "，不用", "管弹窗")] {
        let mut r = rig(name);
        r.a.cfg.model.max_parallel = 1;
        r.hear("先看远兰V二十七");
        let id = r.flight();
        if !first.is_empty() {
            r.a.hears(first);
        }
        r.answers(id, vec![OLD, Action::Click { x: 700, y: 500 }]);
        assert_eq!(r.presses().len(), 1, "{name}: it is pressed without another question");
        r.a.hears(then);
        r.hands_done(true);
        assert_eq!(r.presses(), ["click(700, 500)"], "{name}: and so is what comes after it");
    }
}
