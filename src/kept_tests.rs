//! What is kept about the user: the model is told their preferences once, what they say about them is worked in from their own words alone,
//! and what they did can be looked up.
use super::*;
use crate::chatgpt::tests::server;
use crate::memory::{self, MOST, Memory, Unwritten};
use std::sync::Mutex;

fn with_memory(r: &mut Rig) -> Memory {
    let m = Memory::at(&r.dir.join("kept"), 7);
    r.a.kept = Kept::new(Some(m.clone()));
    let case = &mut Arc::make_mut(&mut r.a.vision).case;
    (case.memory, case.records) = (true, true);
    m
}

/// An answer to the question about the user's wishes.
fn change(add: &[&str], remove: &[usize]) -> (u16, String) {
    let args = json!({"remove": remove, "add": add}).to_string();
    let all = [
        json!({"type": "response.function_call_arguments.done", "item_id": "f", "arguments": args}),
        json!({"type": "response.completed", "response": {"service_tier": "default", "usage": {"input_tokens": 300, "output_tokens": 20}}}),
    ];
    (200, all.iter().map(|e| format!("event: x\ndata: {e}\n\n")).collect())
}

/// A sentence about a task that is over.
fn says(text: &str) -> (u16, String) {
    let all = [json!({"type": "response.output_text.delta", "delta": text}), json!({"type": "response.completed", "response": {"usage": {"input_tokens": 300, "output_tokens": 20}}})];
    (200, all.iter().map(|e| format!("event: x\ndata: {e}\n\n")).collect())
}

/// Somebody who answers what is asked in the background, and what they were asked: about the words, and about the tasks.
struct Asked {
    words: Mutex<Vec<Value>>,
    tasks: Mutex<Vec<String>>,
}

impl Asked {
    fn words(&self) -> Vec<String> {
        self.words.lock().unwrap().iter().map(|q| q["input"].as_str().unwrap().split_once("用户刚才说的：\n").unwrap().1.to_string()).collect()
    }
}

/// `answers`: one after the other, about the words; then nothing is to be changed. `about`: the answer about a task.
async fn clerk(r: &mut Rig, answers: Vec<(u16, String)>, about: impl Fn(&str) -> (u16, String) + Send + Sync + 'static) -> Arc<Asked> {
    let asked = Arc::new(Asked { words: Default::default(), tasks: Default::default() });
    let (all, answers) = (asked.clone(), Mutex::new(VecDeque::from(answers)));
    let url = server(move |q| {
        let body: Value = serde_json::from_str(q.split_once("\r\n\r\n").unwrap().1).unwrap();
        if body["tools"][0]["name"] == "change" {
            all.words.lock().unwrap().push(body);
            return answers.lock().unwrap().pop_front().unwrap_or(change(&[], &[]));
        }
        // the questions about the screen find nobody
        let Some(told) = body["input"].as_str().filter(|t| t.contains("助手做的，按先后")) else { return (500, String::new()) };
        all.tasks.lock().unwrap().push(told.into());
        about(told)
    })
    .await;
    r.with_model(url, None);
    asked
}

/// Until everything is written that can be.
async fn written(r: &mut Rig) {
    let t0 = Instant::now();
    r.a.on_tick();
    while r.a.kept.pending() {
        assert!(t0.elapsed() < Duration::from_secs(8), "it never came\n{}", r.written());
        tokio::time::sleep(Duration::from_millis(5)).await;
        r.a.on_tick();
    }
}

/// The user stops talking, and what they want is worked in.
async fn work_in(r: &mut Rig) {
    r.silence(1300);
    written(r).await;
}

#[tokio::test]
async fn preferences_are_told_once_and_again_when_they_change() {
    let mut r = rig("preferences");
    let m = with_memory(&mut r);
    // on a busy computer the answer may come after the pause, and there would be another question before it
    r.a.cfg.live.pause_ms = 60_000;
    m.set_preferences("少说话\n以后别开 Edge").unwrap();
    let click = |x: i32| vec![("click", json!({"x": x, "y": 20}))];
    let mut q = r.on_a_line(rules(vec![("算一加一", click(10)), ("", click(30)), ("", click(50)), ("", click(70))])).await;
    r.hear("算一加一", 0.9, 0.9);
    // whichever question follows it, for there may be more than one
    r.until("the first step", |r| r.a.task.steps.len() == 1 && r.asked().is_some()).await;
    let first = texts(&q.recv().await.unwrap());
    assert!(first.starts_with("The user's own preferences, for everything you do:\n- 少说话\n- 以后别开 Edge\n"), "{first}");
    let second = q.recv().await.unwrap();
    assert!(second["previous_response_id"].is_string() && !texts(&second).contains("preferences"), "{}", texts(&second));
    m.set_preferences("多说几句").unwrap();
    r.until("the third step", |r| r.a.task.steps.len() == 3).await;
    let mut news = String::new();
    while !news.contains("only these count:\n- 多说几句\n") {
        let next = tokio::time::timeout(Duration::from_secs(5), q.recv()).await.expect("it is told about the change").unwrap();
        news = texts(&next);
        assert!(!news.contains("少说话"));
    }
    // none is something to be told, too
    assert_eq!(r.a.preferences_news("多说几句"), "");
    m.set_preferences("").unwrap();
    r.a.look_up_what_is_kept();
    assert!(r.a.preferences_news("多说几句").contains("no longer count") && r.a.preferences_text().is_empty() && r.a.preferences_news("").is_empty());
}

#[tokio::test]
async fn a_wish_is_taken_from_the_words_of_the_user_alone() {
    let mut r = rig("wish");
    let m = with_memory(&mut r);
    m.set_preferences("少说话").unwrap();
    // the first try fails
    let asked = clerk(&mut r, vec![(500, String::new()), change(&["不要开 Edge"], &[]), change(&["多说几句"], &[1])], |_| says("无")).await;
    r.hear("以后别开 Edge，打开计算器", 0.9, 0.9);
    let id = r.flight();
    r.reply(id, Action::Remember);
    r.a.on_tick();
    assert!(asked.words().is_empty() && r.a.kept.pending(), "the user may not be through");
    r.reply(id, Action::OpenApp { name: "计算器".into() });
    assert_eq!(r.presses(), ["open_app(\"计算器\")"], "the work does not wait for it");
    r.done(true);
    work_in(&mut r).await;
    assert_eq!(m.preferences(), "少说话\n不要开 Edge");
    {
        let all = asked.words.lock().unwrap();
        assert_eq!(all.len(), 2);
        let q = &all[1];
        assert_eq!(q["input"], "现在的偏好：\n1. 少说话\n\n用户刚才说的：\n以后别开 Edge，打开计算器", "no picture, and nothing of what stands on the screen");
        assert_eq!((q["tool_choice"].as_str(), q["tools"].as_array().unwrap().len()), (Some("required"), 1));
    }
    assert!(r.log().contains("remember -> ok"), "{}", r.log());
    // the model says it twice about the same words
    let id = r.flight();
    r.reply(id, Action::Remember);
    work_in(&mut r).await;
    assert_eq!(asked.words().len(), 2);
    // new words: those from before help to understand them
    r.hear("算了，还是多说几句", 0.9, 0.9);
    let id = r.flight();
    r.reply(id, Action::Remember);
    work_in(&mut r).await;
    assert_eq!(m.preferences(), "不要开 Edge\n多说几句");
    let q = asked.words.lock().unwrap().last().unwrap()["input"].as_str().unwrap().to_string();
    assert!(q.contains("只帮你看懂后面的话：\n以后别开 Edge，打开计算器\n") && q.ends_with("用户刚才说的：\n算了，还是多说几句"), "{q}");
    let log = r.written();
    assert!(log.contains("\"wishes\"") && !log.contains("\"why\":\"wishes\""));
    // once the task is over nothing of it is asked a second time
    r.a.stop_task("完成");
    written(&mut r).await;
    assert_eq!(asked.words().len(), 3);
}

/// One with several paragraphs is still one of them, and where there is no room for another one nothing changes.
#[tokio::test]
async fn a_wish_there_is_no_room_for_changes_nothing() {
    let mut r = rig("wish-full");
    let m = with_memory(&mut r);
    let own = memory::written(&[format!("周报这样写：\n{}", "字".repeat(MOST - 14)), "少说话".into()]);
    m.set_preferences(&own).unwrap();
    let asked = clerk(&mut r, vec![change(&["不要开 Edge"], &[]), change(&["别说话"], &[1, 2])], |_| says("无")).await;
    r.a.look_up_what_is_kept();
    let told = r.a.preferences_text();
    assert!(told.contains("\n- 周报这样写：\n  字字") && told.ends_with("字\n- 少说话\n"), "{told}");
    r.hear("以后别开 Edge，打开计算器", 0.9, 0.9);
    let id = r.flight();
    r.reply(id, Action::Remember);
    r.reply(id, Action::OpenApp { name: "计算器".into() });
    r.done(true);
    work_in(&mut r).await;
    assert_eq!(m.preferences(), own);
    assert!(r.written().contains("自定义指令最长 2000 字"), "{}", r.written());
    assert!(asked.words.lock().unwrap()[0]["input"].as_str().unwrap().contains("\n1. 周报这样写：\n  字字"));
    // one in the place of another one has room enough, but a long one stays, whatever the model thinks of it
    r.hear("以后别说话", 0.9, 0.9);
    let id = r.flight();
    r.reply(id, Action::Remember);
    work_in(&mut r).await;
    assert!(m.preferences().ends_with("字\n别说话") && m.preferences().starts_with("周报这样写：\n  字字"));
}

/// The model at work has enough to do. What it does not notice is found when the task is over, whether it was done or stopped halfway, and
/// the user hears about it only if there was something.
#[tokio::test]
async fn what_nobody_has_noticed_is_found_when_the_task_is_over() {
    let mut r = rig("wish-late");
    let m = with_memory(&mut r);
    let asked = clerk(&mut r, vec![change(&["家在第三个路口左边"], &[])], |_| says("无")).await;
    r.hear("记住我家在第三个路口左边，帮我看看怎么过去", 0.9, 0.9);
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "地图".into() });
    r.done(true);
    r.silence(5000);
    r.a.on_tick();
    assert!(!r.a.kept.pending() && asked.words().is_empty());
    r.a.stop_task("停止");
    written(&mut r).await;
    assert_eq!(asked.words(), ["记住我家在第三个路口左边，帮我看看怎么过去"]);
    assert_eq!(m.preferences(), "家在第三个路口左边");
    assert!(r.written().contains("\"noticed\":false"));
    // the service is away: it stays there until it can be written, and is not asked about for ever
    let away = clerk(&mut r, vec![(500, String::new()), (500, String::new()), change(&["少说话"], &[])], |_| (500, String::new())).await;
    r.hear("以后少说话，打开计算器", 0.9, 0.9);
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "计算器".into() });
    r.done(true);
    r.a.stop_task("停止");
    written(&mut r).await;
    assert_eq!((away.words().len(), away.tasks.lock().unwrap().len(), m.unwritten().len()), (2, 1, 2));
    assert_eq!(m.preferences(), "家在第三个路口左边");
    // the next one who starts finds it
    let mut next = rig("wish-later");
    let asked = clerk(&mut next, vec![change(&["少说话"], &[])], |_| says("无")).await;
    with_memory(&mut next);
    next.a.kept = Kept::new(Some(m.clone()));
    next.a.write_up();
    written(&mut next).await;
    assert_eq!((m.preferences().as_str(), asked.tasks.lock().unwrap().len(), m.unwritten().len()), ("家在第三个路口左边\n少说话", 1, 0));
}

/// Whoever leaves asks nothing any more, but leaves behind what is to be written.
#[tokio::test]
async fn nothing_is_lost_when_the_program_ends_in_the_middle() {
    let mut r = rig("kept-leaves");
    let m = with_memory(&mut r);
    let asked = clerk(&mut r, vec![], |_| says("无")).await;
    r.hear("以后默认用 Firefox，打开网页", 0.9, 0.9);
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "Firefox".into() });
    r.done(true);
    r.a.kept.leaves();
    r.a.stop_task("退出");
    assert!(!r.a.kept.pending() && asked.words().is_empty());
    let all: Vec<Unwritten> = m.unwritten().into_iter().map(|u| u.1).collect();
    let [Unwritten::Words(w), Unwritten::Task(t)] = &all[..] else { panic!("{all:?}") };
    assert_eq!((w.words.as_str(), w.noticed), ("以后默认用 Firefox，打开网页", false));
    assert!(t.said.contains("Firefox") && t.steps == ["opened Firefox"], "{t:?}");
    // the user clears everything before anybody has come to it
    m.clear().unwrap();
    assert!(m.unwritten().is_empty());
}

#[tokio::test]
async fn what_the_user_has_changed_meanwhile_is_not_overwritten() {
    let mut r = rig("wish-meanwhile");
    let m = with_memory(&mut r);
    m.set_preferences("少说话\n说人话").unwrap();
    let asked = Arc::new(Mutex::new(vec![]));
    let (own, all) = (m.clone(), asked.clone());
    let url = server(move |q| {
        let body: Value = serde_json::from_str(q.split_once("\r\n\r\n").unwrap().1).unwrap();
        if body["tools"][0]["name"] != "change" {
            return (500, String::new());
        }
        let mut all = all.lock().unwrap();
        all.push(body["input"].as_str().unwrap().to_string());
        if all.len() > 1 {
            return change(&[], &[1]);
        }
        // the first line goes in the window while the question is under way
        own.set_preferences("说人话\n主动一点").unwrap();
        change(&[], &[2])
    })
    .await;
    r.with_model(url, None);
    r.hear("以后不用说人话了", 0.9, 0.9);
    let id = r.flight();
    r.reply(id, Action::Remember);
    work_in(&mut r).await;
    assert_eq!(m.preferences(), "主动一点", "asked again about the lines as they are now");
    assert!(asked.lock().unwrap()[1].contains("1. 说人话\n2. 主动一点"));
    // where nothing can be kept nobody is asked
    let mut r = rig("wish-nowhere");
    r.hear("以后少说话", 0.9, 0.9);
    let id = r.flight();
    r.reply(id, Action::Remember);
    assert!(!r.a.kept.pending() && r.log().contains("remember -> failed"));
}

/// Something else is begun while the first task still stands by.
#[tokio::test]
async fn another_name_closes_the_record_of_the_task_before() {
    let mut r = rig("records-next");
    let m = with_memory(&mut r);
    let asked = clerk(&mut r, vec![], |t| says(if t.contains("比较价格") { "第二家最便宜" } else { "下载文件夹理好了" })).await;
    let today = chrono::Local::now().date_naive();
    let name = |n: &str| Action::Task { name: Some(n.into()), lasting: false };
    let does = |r: &mut Rig, words: &str, first: Action, app: &str| {
        r.hear(words, 0.9, 0.9);
        let id = r.flight();
        r.reply(id, first);
        r.reply(id, Action::OpenApp { name: app.into() });
        r.done(true);
        let id = r.flight();
        r.answers(id, vec![Action::Done]);
    };
    does(&mut r, "帮我把便宜的那家记下来", name("比较价格"), "记事本");
    // under the same name it is still the same task
    does(&mut r, "再查一家", name("比较价格"), "Google Chrome");
    assert!(m.unwritten().is_empty() && r.a.task.recorded == (0, 0));
    does(&mut r, "把下载文件夹整理一下", name("整理下载"), "文件资源管理器");
    written(&mut r).await;
    {
        let tasks = asked.tasks.lock().unwrap();
        let [one] = &tasks[..] else { panic!("{tasks:?}") };
        for there in ["助手叫它：比较价格\n", "帮我把便宜的那家记下来", "再查一家", "opened 记事本；opened Google Chrome", "It was finished."] {
            assert!(one.contains(there), "{there}\n{one}");
        }
        assert!(!one.contains("整理下载") && !one.contains("下载文件夹"), "{one}");
    }
    r.a.stop_task("完成");
    written(&mut r).await;
    let all = m.told(today, today, today);
    for once in ["比较价格: 第二家最便宜", "整理下载: 下载文件夹理好了"] {
        assert_eq!(all.matches(once).count(), 1, "{once}\n{all}");
    }
    assert_eq!(asked.tasks.lock().unwrap().len(), 2);
    let words = asked.words();
    assert!(words.len() == 2 && words[1] == "把下载文件夹整理一下", "nothing is looked through twice: {words:?}");
}

#[tokio::test]
async fn a_task_that_is_over_is_written_down_and_can_be_looked_up() {
    let mut r = rig("records");
    let m = with_memory(&mut r);
    let asked = clerk(&mut r, vec![], |t| says(if t.contains("便宜") { "比了两家，便宜的是第二家，记在 报价.txt" } else { "无" })).await;
    let today = chrono::Local::now().date_naive();
    assert_eq!(r.a.records_text(), "");
    r.hear("帮我把便宜的那家记下来", 0.9, 0.9);
    let id = r.flight();
    r.reply(id, Action::Task { name: Some("比较价格".into()), lasting: false });
    r.reply(id, Action::OpenApp { name: "记事本".into() });
    r.done(true);
    let id = r.flight();
    r.reply(id, Action::TakeNote { text: "第二家 30 元".into() });
    r.reply(id, Action::Type { text: "打进去的字".into() });
    r.done(true);
    let id = r.flight();
    r.answers(id, vec![Action::Reply { near: None, look: Look::default(), stay: Stay::Long, text: "最便宜的是第二家".into(), finished: true }]);
    r.a.stop_task("完成");
    // it can be looked up at once
    assert!(m.told(today, today, today).contains("帮我把便宜的那家记下来"));
    written(&mut r).await;
    let told = asked.tasks.lock().unwrap()[0].clone();
    assert!(told.contains("第二家 30 元；最便宜的是第二家") && !told.contains("打进去的字"), "{told}");
    let all = m.told(today, today, today);
    assert!(all.contains(", 比较价格: 比了两家，便宜的是第二家，记在 报价.txt"), "{all}");
    for gone in ["帮我把", "30 元", "打进去的字", "记事本", "steps"] {
        assert!(!all.contains(gone), "one sentence is all that stays: {gone}\n{all}");
    }
    // talk that was not for us is nobody's business
    r.hear("你晚上想吃什么", 0.1, 0.0);
    r.a.stop_task("非指令");
    // and nobody will ever ask about this
    r.hear("打开计算器", 0.9, 0.9);
    let id = r.flight();
    r.reply(id, Action::OpenApp { name: "计算器".into() });
    r.done(true);
    r.a.stop_task("停止");
    written(&mut r).await;
    assert_eq!((m.told(today, today, today), asked.tasks.lock().unwrap().len()), (all, 2));
    assert!(m.unwritten().is_empty() && !asked.words().iter().any(|w| w.contains("晚上")));

    // asked about, it is looked up; nothing of it goes along before
    r.hear("我今天做了什么", 0.9, 0.9);
    assert_eq!(r.a.records_text(), format!("\npast_days has records of {today}."));
    let (id, day) = (r.flight(), today.to_string());
    r.answers(id, vec![Action::PastDays { from: day.clone(), to: day.clone() }]);
    assert_eq!(r.asked(), Some("looked back"));
    assert!(r.log().contains(&format!("past_days({day} to {day}) -> what the user did with you")) && r.log().contains("第二家"), "{}", r.log());
    let id = r.flight();
    r.answers(id, vec![Action::PastDays { from: "昨天".into(), to: day }]);
    assert!(r.log().contains("-> failed: write the days like 2026-12-26"));

    // cleared: neither there nor in what the next conversation begins with
    assert!(!r.a.past.is_empty());
    m.clear().unwrap();
    r.a.look_up_what_is_kept();
    assert!(r.a.past.is_empty() && r.a.records_text().is_empty() && !r.a.earlier().contains("第二家"));
}

/// Live opens programs without knowing what the user prefers.
#[tokio::test]
async fn with_preferences_live_alone_opens_nothing() {
    for (preferences, opens) in [("", true), ("我的浏览器是 Firefox", false)] {
        let mut r = rig("live-preferences");
        let m = with_memory(&mut r);
        let Hearing::Always { live, .. } = &mut r.a.hearing else { unreachable!() };
        live.apps = Arc::new(vec!["Google Chrome".into()]);
        m.set_preferences(preferences).unwrap();
        r.a.look_up_what_is_kept();
        r.a.on_heard("打开浏览器", 0);
        r.a.on_app("Google Chrome".into(), 0.95, 0.95);
        assert_eq!(!r.presses().is_empty(), opens, "{preferences}");
        assert_eq!(r.a.doubt, !opens, "somebody who knows them is asked instead");
    }
}
