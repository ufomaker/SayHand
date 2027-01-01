//! A program that needs a while until its window is there, with DeepSeek: it is asked once more when the screen changes, and the question before
//! that one is still under way.
use super::*;

/// What the model at work does: how long it thinks, and its answer. It gets the question, what the screen shows by then, and how many
/// questions about the same picture came before.
type Brain = dyn Fn(&Value, &str, usize) -> (u64, Vec<(&'static str, Value)>) + Send + Sync;

fn chrome() -> (&'static str, Value) {
    ("open_app", json!({"name": "Google Chrome"}))
}

/// What is new in a question: everything after the last answer, and with it what became of the steps in that one.
fn newest(q: &Value) -> String {
    let all = q["input"].as_array().unwrap();
    let from = all.iter().rposition(|i| i["type"] == "function_call" || i["role"] == "assistant").map_or(0, |i| i + 1);
    all[from..].iter().map(Value::to_string).collect::<Vec<_>>().join("\n")
}

/// Stands in for DeepSeek, on this computer: it sees the pretend desktop as it is when it is asked.
async fn looking_on(sim: Arc<Sim>, brain: Arc<Brain>) -> (String, Arc<std::sync::Mutex<Vec<(String, Value)>>>) {
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (url, asked) = (format!("http://{}/", server.local_addr().unwrap()), Arc::new(std::sync::Mutex::new(Vec::<(String, Value)>::new())));
    let all = asked.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = server.accept().await {
            let (sim, brain, all) = (sim.clone(), brain.clone(), all.clone());
            tokio::spawn(async move {
                let mut b = vec![];
                let body = loop {
                    if s.read_buf(&mut b).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let Some(at) = b.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                    let head = String::from_utf8_lossy(&b[..at]).to_lowercase();
                    let len = head.split("content-length:").nth(1).and_then(|l| l.lines().next()?.trim().parse().ok()).unwrap_or(0);
                    if b.len() >= at + 4 + len {
                        break serde_json::from_slice::<Value>(&b[at + 4..]).unwrap_or_default();
                    }
                };
                let state = sim.state();
                let before = {
                    let mut all = all.lock().unwrap();
                    all.push((state.clone(), body.clone()));
                    all.iter().filter(|a| a.0 == state).count() - 1
                };
                let (thinks, answer) = brain(&body, &state, before);
                let mut events = stream(&answer, 0);
                and_all_of_it(&mut events, before);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n").await;
                tokio::time::sleep(Duration::from_millis(thinks)).await;
                let all: String = events.iter().map(|(_, e)| format!("event: x\ndata: {e}\n\n")).collect();
                let _ = s.write_all(all.as_bytes()).await;
            });
        }
    });
    (url, asked)
}

/// What came of it once everything is done: the steps with their results, what the screen shows, and all questions with what it showed then.
struct Course {
    steps: Vec<String>,
    state: String,
    asked: Vec<(String, Value)>,
    /// From the words to the first key, in ms.
    first: u64,
}

impl Course {
    fn opened(&self) -> usize {
        self.steps.iter().filter(|s| s.starts_with("open_app")).count()
    }

    /// What was in the questions that were asked when the screen was like this.
    fn looks(&self, state: &str) -> Vec<String> {
        self.asked.iter().filter(|a| a.0 == state).map(|a| newest(&a.1)).collect()
    }
}

/// These sentences, each of them once the one before is done.
async fn asked_for(name: &str, sentences: &[&str], brain: Arc<Brain>) -> Course {
    let mut r = held(name, None);
    let sim = with_a_hand_on(&mut r, "slow", None);
    sim.watch(r.a.view.clone(), None);
    let (url, asked) = looking_on(sim.clone(), brain).await;
    deepseek(&mut r, url);
    let mut first = None;
    for words in sentences {
        r.type_in(words);
        let (t0, mut over) = (Instant::now(), None);
        while over.is_none_or(|t: Instant| t.elapsed() < Duration::from_millis(300)) {
            assert!(t0.elapsed() < Duration::from_secs(20), "no end\n{}\n{}", r.log(), r.written());
            while let Ok(e) = r._ev.try_recv() {
                r.a.on(e);
            }
            r.a.on_tick();
            if sim.state() != "desktop" {
                first.get_or_insert(t0.elapsed().as_millis() as u64);
            }
            if r.a.task.finished.is_some() {
                over.get_or_insert_with(Instant::now);
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }
    let all = r.a.past.iter().map(|p| &p.task).chain([&r.a.task]).flat_map(|t| &t.steps);
    let steps = all.map(|s| format!("{} -> {}", s.text, s.result)).collect();
    let asked = asked.lock().unwrap().clone();
    let c = Course { steps, state: sim.state(), asked, first: first.unwrap() };
    println!("{name}: first key after {} ms, {:?}, {}, asked: {:?}", c.first, c.steps, c.state, c.asked.iter().map(|a| a.0.as_str()).collect::<Vec<_>>());
    c
}

/// As in the log of 2026-12-27: of two answers about a screen without the browser one waits for it, and the other one opens it again.
fn of_two_minds(_: &Value, state: &str, before: usize) -> (u64, Vec<(&'static str, Value)>) {
    match state {
        "desktop" => (150, vec![chrome()]),
        "browser" | "twice" => (300, vec![("done", json!({}))]),
        _ if before % 2 == 0 => (300, vec![("wait", json!({"for": "screen"}))]),
        _ => (450, vec![chrome()]),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_browser_that_takes_its_time_is_opened_once() {
    let c = asked_for("opens-once", &["打开浏览器"], Arc::new(of_two_minds)).await;
    assert_eq!((c.opened(), c.state.as_str()), (1, "browser"), "{:?}", c.steps);
    assert!(c.looks("opening").is_empty(), "nobody looks before it is there");
    let after = c.looks("browser");
    assert!(after.len() == 1 && after[0].contains(WINDOW_CAME), "{after:?}");
}

/// Longer than anybody wants to stand still for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_that_takes_much_longer_is_waited_for_by_the_model() {
    let knows = |q: &Value, state: &str, before: usize| match state {
        "desktop" => (150, vec![("open_app", json!({"name": "微信"}))]),
        "opening_slowly" if newest(q).contains(NO_WINDOW_YET) => (300, vec![("wait", json!({"for": "screen"}))]),
        _ => of_two_minds(q, state, before),
    };
    let c = asked_for("opens-slowly", &["打开微信"], Arc::new(knows)).await;
    assert_eq!((c.opened(), c.state.as_str()), (1, "browser"), "{:?}", c.steps);
    assert_eq!(c.looks("opening_slowly").len(), 1, "one that would open it again does not come before the one that waits");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_windows_are_two_windows() {
    let both = |q: &Value, state: &str, before: usize| match state {
        "desktop" => (300, vec![chrome(), chrome()]),
        _ => of_two_minds(q, state, before),
    };
    let c = asked_for("opens-two", &["开两个浏览器窗口"], Arc::new(both)).await;
    assert_eq!((c.opened(), c.state.as_str()), (2, "twice"), "{:?}", c.steps);
}
