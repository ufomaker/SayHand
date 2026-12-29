//! What becomes of a question that nobody waits for any more, and of the conversation it belongs to.
use super::*;

/// As with OpenAI: one question at a time, and none without a picture.
fn alone(name: &str) -> Rig {
    let mut r = rig(name);
    (r.a.cfg.model.max_parallel, r.a.cfg.model.quick) = (1, false);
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
    r.a.drop_flights(|f| !f.quick);
    r.a.ask("speech");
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
    r.hear("点一下左边", 0.9, 0.9);
    r.until("the first step", |r| r.a.task.acts() == 1 && r.asked() == Some("next step")).await;
    let id = r.flight();
    r.hear("，再点右边", 0.9, 0.9);
    assert!(r.flight() == id && r.a.tails.is_empty() && r.a.dirty, "the answer that is on its way is waited for");
    r.until("the end", |r| r.a.task.finished.is_some()).await;
    let all = all_of(&mut on_line);
    assert!(all.len() == 4 && all[1..].iter().all(|q| q["previous_response_id"].is_string()) && single.try_recv().is_err(), "{}", r.written());
    assert!(texts(&all[2]).contains("再点右边"));
}

#[tokio::test]
async fn on_a_plan_what_takes_more_thinking_goes_beside_the_line() {
    let mut r = alone("one-lane-thinks");
    let (mut on_line, mut single) = on_one_lane(&mut r, vec![vec![click(100)], waits(), vec![("done", json!({}))]], vec![vec![click(300)]]).await;
    r.hear("点一下左边", 0.9, 0.9);
    r.until("the first step", |r| r.a.task.acts() == 1 && r.asked() == Some("next step")).await;
    r.a.drop_flights(|_| true);
    r.a.task.think = true;
    r.a.ask("new words");
    assert!(r.a.flights[&r.flight()].think);
    r.until("the end", |r| r.a.task.finished.is_some()).await;
    let q = single.recv().await.unwrap();
    assert_eq!(q["reasoning"]["effort"], r.a.cfg.provider.think);
    // nothing was refused, so the line is still there and the conversation goes on over it
    let all = all_of(&mut on_line);
    assert!(all.len() == 3 && all.last().unwrap()["previous_response_id"].is_string() && r.a.line_failures == 0, "{}", r.written());
}

#[tokio::test]
async fn on_a_plan_the_conversation_goes_on_from_the_last_answer_whoever_wanted_it() {
    let mut r = alone("one-lane");
    let (mut on_line, mut single) = on_one_lane(&mut r, vec![vec![click(100)], vec![("task", json!({"name": "点来点去"})), click(200)], vec![("done", json!({}))]], vec![vec![click(300)]]).await;
    r.hear("点一下左边", 0.9, 0.9);
    r.until("the first step", |r| r.a.task.acts() == 1 && r.asked() == Some("next step")).await;
    r.hear("，再点右边", 0.9, 0.9);
    corrected(&mut r);
    assert!(r.a.tails.len() == 1 && r.a.flights.values().filter(|f| !f.quick).count() == 1, "the old answer is read to its end, and the new question does not wait for that");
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
    r.hear("帮我看一下", 0.9, 0.9);
    // one question for all words, or the script would be used up too early
    r.a.task.silence_looks = SILENCE_LOOKS;
    r.until("its end", |r| r.a.flights.is_empty()).await;
    r.hear("左边那个", 0.9, 0.9);
    r.a.task.silence_looks = SILENCE_LOOKS;
    r.until("the end", |r| r.a.task.finished.is_some() && r.a.flights.is_empty()).await;
    let all = all_of(&mut on_line);
    assert!(all.len() == 2 && all[1]["previous_response_id"].is_string() && single.try_recv().is_err());
    // when the lane breaks under an answer nobody wants, everything is told again
    assert!(r.a.head.is_some());
    r.hear("再看右边", 0.9, 0.9);
    corrected(&mut r);
    r.until("the break", |r| r.a.tails.is_empty()).await;
    assert!(r.a.head.is_none() && r.a.line_failures == 1);
}
