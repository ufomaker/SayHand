use super::*;
use crate::wire::tests::{Asked, Reply, as_opencode, service, stream};
use std::sync::{Arc, Mutex};

/// A model that sees the blocks and says where they are. `places`: in its own numbers.
fn hits(places: Places, off: i32) -> Value {
    hits_on(SIZE, places, off)
}

/// The same on a picture of this size.
fn hits_on(size: (u32, u32), places: Places, off: i32) -> Value {
    let ((w, h), k) = (SIZE, larger(size));
    let of = |(x, y): (i32, i32)| match places {
        Places::Pixels => (((x + off) as f64 * k.0).round() as i32, ((y + off) as f64 * k.1).round() as i32),
        Places::Thousandths => (((x + off) as f64 * 1000.0 / w as f64).round() as i32, ((y + off) as f64 * 1000.0 / h as f64).round() as i32),
    };
    json!({"steps": BLOCKS.iter().map(|b| { let (x, y) = of(b.2); json!({"do": "click", "color": b.0, "x": x, "y": y}) }).collect::<Vec<_>>()})
}

const KIND: &str = "text/event-stream";

fn ok(events: &[Value]) -> Reply {
    (200, KIND, stream(events))
}

/// `thought`: so many tokens.
fn chat(args: &Value, thought: u64) -> Reply {
    chat_calls("act", args, thought)
}

fn chat_calls(name: &str, args: &Value, thought: u64) -> Reply {
    let mut events = vec![];
    if thought > 0 {
        events.push(json!({"choices": [{"delta": {"reasoning_content": "hm"}}]}));
    }
    events.push(json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c", "type": "function", "function": {"name": name, "arguments": args.to_string()}}]}}]}));
    events.push(json!({"choices": [{"delta": {}, "finish_reason": "tool_calls"}], "usage": {"prompt_tokens": 1000, "completion_tokens": 50 + thought, "completion_tokens_details": {"reasoning_tokens": thought}}}));
    ok(&events)
}

fn responses(args: &Value) -> Reply {
    let call = json!({"type": "function_call", "id": "f", "call_id": "c", "name": "act", "arguments": args.to_string()});
    ok(&[json!({"type": "response.output_item.added", "item": call}), json!({"type": "response.function_call_arguments.done", "item_id": "f", "arguments": args.to_string()}),
        json!({"type": "response.completed", "response": {"id": "r", "output": [call], "usage": {"input_tokens": 1000, "output_tokens": 50}}})])
}

fn messages(args: &Value) -> Reply {
    ok(&[json!({"type": "message_start", "message": {"id": "m", "usage": {"input_tokens": 1000}}}), json!({"type": "content_block_start", "index": 0, "content_block": {"type": "tool_use", "id": "t", "name": "act", "input": {}}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": args.to_string()}}), json!({"type": "content_block_stop", "index": 0}),
        json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 50}}), json!({"type": "message_stop"})])
}

fn says(text: &str) -> Reply {
    ok(&[json!({"choices": [{"delta": {"content": text}}]}), json!({"choices": [{"delta": {}, "finish_reason": "stop"}]})])
}

fn no(status: u16, text: &str) -> Reply {
    (status, "application/json", json!({"error": {"message": text}}).to_string())
}

fn nothing() -> Reply {
    (404, "text/plain", "404 page not found".into())
}

/// Most services speak only this language.
fn only_chat(reply: impl Fn(&Asked) -> Reply + Send + Sync + 'static) -> impl Fn(&Asked) -> Reply + Send + Sync + 'static {
    move |a| if a.path.ends_with("/v1/chat/completions") { reply(a) } else { nothing() }
}

/// How many of the questions were about all the blocks, and not about one of them on an enlarged part.
fn about_all(asked: &[Asked]) -> usize {
    asked.iter().filter(|a| a.body.to_string().contains(TASK)).count()
}

struct Went {
    found: Result<Found, Refusal>,
    asked: Vec<Asked>,
    stages: Vec<Stage>,
}

async fn tried(end: &str, reply: impl Fn(&Asked) -> Reply + Send + Sync + 'static) -> Went {
    let (url, got) = service(reply).await;
    let (auth, stages) = (Auth::Key(crate::key::Key::fake("sk-test")), Arc::new(Mutex::new(vec![])));
    let found = probe(&crate::vision::client().unwrap(), &format!("{url}{end}"), "some-model", Some(&auth), |s| stages.lock().unwrap().push(s)).await;
    let (asked, stages) = (got.lock().unwrap().clone(), stages.lock().unwrap().clone());
    Went { found, asked, stages }
}

#[test]
fn one_slow_answer_is_not_taken_for_the_pace() {
    let took = |ms, thought| Seen { size: SIZE, steps: vec![], calls: vec![], kept: Value::Null, thought, ms };
    assert_eq!(pace(&took(1400, None), &took(12_511, None)), 1400);
    assert_eq!(pace(&took(9000, None), &took(1500, None)), 1500);
    assert_eq!(pace(&took(1400, None), &took(12_511, Some(300))), 12_511, "it thinks when it goes on");
}

#[tokio::test]
async fn the_language_is_found() {
    let args = hits(Places::Pixels, 3);
    let a = args.clone();
    let w = tried("", only_chat(move |_| chat(&a, 0))).await;
    let f = w.found.unwrap();
    assert!(f.address.ends_with("/v1/chat/completions") && f.aims && !f.thinks && !f.line, "{f:?}");
    assert_eq!((&f.manner, f.places), (&Manner { depth: Depth::Effort, least: "none".into(), ..Manner::new(Format::Chat) }, Places::Pixels));
    assert_eq!(w.stages, [Stage::Reaching, Stage::Trying, Stage::GoingOn]);
    // both ways to the other language, then the question, the same without thinking, and one that brings along what was said
    assert_eq!(about_all(&w.asked), 5);
    let m = w.asked[4].body["messages"].as_array().unwrap();
    assert!(m[4]["content"][1]["text"] == "Screen now, 1722x966 pixels:", "{}", m[4]);
    assert_eq!(m[1]["content"][1]["text"], "Screen now, 1067x600 pixels:");
    assert_eq!(m.iter().map(|m| m["role"].as_str().unwrap()).collect::<Vec<_>>(), ["system", "user", "assistant", "tool", "user"]);
    let a = args.clone();
    let w = tried("", move |q| if q.path.ends_with("/v1/messages") { messages(&a) } else { nothing() }).await;
    assert_eq!(w.found.unwrap().manner.format, Format::Messages);
    let a = args.clone();
    let w = tried("/v1", move |q| if q.path.ends_with("/v1/responses") { responses(&a) } else { nothing() }).await;
    let f = w.found.unwrap();
    assert_eq!((f.manner.format, f.line, w.stages.last()), (Format::Responses, false, Some(&Stage::Line)), "a line cannot be opened there");
    // it can be written down and read again
    assert_eq!(serde_json::from_str::<Found>(&serde_json::to_string(&f).unwrap()).unwrap(), f);
}

#[tokio::test]
async fn the_numbers_are_found() {
    for (places, off, aims) in [(Places::Pixels, 0, true), (Places::Thousandths, 0, true), (Places::Thousandths, 12, true), (Places::Pixels, -20, true), (Places::Thousandths, 45, false)] {
        let args = hits(places, off);
        let f = tried("/v1", only_chat(move |_| chat(&args, 0))).await.found.unwrap();
        assert_eq!((f.places, f.aims), (places, aims), "{off}");
    }
    let p = Places::Thousandths.pixel((500.0, 1000.0), (1920, 1080));
    assert_eq!((p, Places::Pixels.pixel((5.0, 6.0), (1920, 1080))), ((960.0, 1080.0), (5.0, 6.0)));
}

/// The second picture is larger. Does it arrive as it was sent?
#[tokio::test]
async fn how_large_a_picture_may_be_is_found() {
    let is_large = |a: &Asked| a.body.to_string().contains("1722x966");
    let on = move |size, off| tried("/v1", only_chat(move |a| chat(&if is_large(a) { hits_on(size, Places::Pixels, off) } else { hits(Places::Pixels, 0) }, 0)));
    let f = on(TRIED, 5).await.found.unwrap();
    assert_eq!((f.places, f.aims, f.large, f.service().large), (Places::Pixels, true, true, true));
    // it is made smaller on the way, by as much as Claude's servers do it, and by a little; the smaller picture is hit all the same
    for size in [(1456, 816), (1568, 880)] {
        let f = on(size, 0).await.found.unwrap();
        assert_eq!((f.places, f.aims, f.large), (Places::Pixels, true, false), "{size:?}");
    }
    // it does not take one so large, or sees nothing on it
    let w = tried("/v1", only_chat(move |a| if is_large(a) { no(400, "image exceeds the maximum size") } else { chat(&hits(Places::Pixels, 0), 0) })).await;
    let f = w.found.unwrap();
    assert_eq!((f.aims, f.large, about_all(&w.asked), f.manner.without.len()), (true, false, 5, 0), "nothing else is given up for it");
    let w = tried("/v1", only_chat(move |a| if is_large(a) { says("我看不到图") } else { chat(&hits(Places::Pixels, 0), 0) })).await;
    let f = w.found.unwrap();
    assert_eq!((f.aims, f.large), (true, false));
}

/// Some say where things are in pixels on the whole screen, and in thousandths on an enlarged part of it.
#[tokio::test]
async fn how_it_counts_on_an_enlarged_part_is_found() {
    let (k, (x, y)) = (larger(CLOSE), BLOCKS[2].2);
    let pixels = (x as f64 * k.0, y as f64 * k.1);
    let thousandths = (pixels.0 * 1000.0 / CLOSE.0 as f64, pixels.1 * 1000.0 / CLOSE.1 as f64);
    for (at, near) in [(pixels, Places::Pixels), (thousandths, Places::Thousandths), ((900.0, 100.0), Places::Pixels)] {
        let w = tried("/v1", only_chat(move |a| match a.body.to_string().contains("960x540 pixels:") {
            true => chat_calls("point", &json!({"x": at.0.round(), "y": at.1.round()}), 0),
            false => chat(&hits(Places::Pixels, 0), 0),
        }))
        .await;
        let f = w.found.unwrap();
        assert_eq!((f.places, f.near, f.service().near), (Places::Pixels, near, near), "{at:?}");
    }
    // whoever counts in thousandths everywhere is not asked
    let w = tried("/v1", only_chat(|_| chat(&hits(Places::Thousandths, 0), 0))).await;
    assert_eq!((w.asked.len(), w.found.as_ref().unwrap().near), (about_all(&w.asked), Places::Thousandths));
    // found before there was such a question: it is tried again
    let mut old = serde_json::to_value(w.found.unwrap()).unwrap();
    old.as_object_mut().unwrap().remove("near");
    assert!(serde_json::from_value::<Found>(old).is_err());
}

#[tokio::test]
async fn what_it_does_not_take_is_left_out() {
    let args = hits(Places::Thousandths, 0);
    let w = tried("/v1", only_chat(move |a| match &a.body {
        b if b.get("stream_options").is_some() => no(400, "Unrecognized request argument supplied: stream_options"),
        b if b.get("tool_choice").is_some() => no(400, "tool_choice only supports auto"),
        // only the second question shows this
        b if b["messages"].to_string().contains("reasoning_content") => no(400, "reasoning_content is not allowed in messages"),
        _ => chat(&args, 7),
    }))
    .await;
    let f = w.found.unwrap();
    assert_eq!(f.manner.without, [Extra::Counts, Extra::Forced, Extra::Thoughts].into());
    assert!(f.thinks && f.aims);
}

#[tokio::test]
async fn it_is_kept_from_thinking() {
    let args = hits(Places::Pixels, 0);
    let a = args.clone();
    // it does not mind the words of the others, but only listens to one of them
    let w = tried("/v1", only_chat(move |q| chat(&a, if q.body["enable_thinking"] == false { 0 } else { 900 }))).await;
    let f = w.found.unwrap();
    assert_eq!((f.manner.depth, f.thinks), (Depth::Enable, false));
    assert!(w.stages.contains(&Stage::Calming));
    // it cannot do without, but less will do
    let a = args.clone();
    let w = tried("/v1", only_chat(move |q| match q.body["reasoning_effort"].as_str() {
        Some("none") => no(400, "reasoning_effort: none is not supported"),
        Some("low") => chat(&a, 100),
        _ => chat(&a, 900),
    }))
    .await;
    let f = w.found.unwrap();
    assert_eq!((f.manner.depth, f.manner.least.as_str(), f.thinks), (Depth::Effort, "low", true));
    // while it thinks it cannot be made to call a function
    let w = tried("/v1", only_chat(move |q| match &q.body {
        b if b["thinking"]["type"] != "disabled" && b.get("tool_choice").is_some() => no(400, "tool_choice 'required' is incompatible with thinking enabled"),
        b => chat(&args, if b["thinking"]["type"] == "disabled" { 0 } else { 900 }),
    }))
    .await;
    let f = w.found.unwrap();
    assert_eq!((f.manner.depth, f.manner.without.len(), f.thinks), (Depth::Thinking, 0, false));
}

#[tokio::test]
async fn it_is_told_not_to_think_even_if_it_has_not() {
    let args = hits(Places::Pixels, 0);
    // as OpenAI has it: with functions it wants to hear that it is not to think
    let a = args.clone();
    let w = tried("/v1", only_chat(move |q| match q.body["reasoning_effort"].as_str() {
        Some("none") => chat(&a, 0),
        _ => no(400, "On this model, function tools conflict with the default 'reasoning_effort' in Chat Completions. To disable reasoning in Chat, set 'reasoning_effort' to 'none'."),
    }))
    .await;
    let f = w.found.unwrap();
    assert_eq!((f.manner.depth, f.manner.least.as_str(), f.manner.without.len()), (Depth::Effort, "none", 0));
    assert_eq!(w.asked.iter().filter(|a| a.path.ends_with("/chat/completions") && a.body.to_string().contains(TASK)).count(), 3);
    // it knows none of the words
    let w = tried("/v1", only_chat(move |q| match ["reasoning_effort", "thinking", "enable_thinking", "reasoning"].iter().find(|k| q.body.get(**k).is_some()) {
        Some(k) => no(400, &format!("Unknown parameter: {k}")),
        None => chat(&args, 0),
    }))
    .await;
    let f = w.found.unwrap();
    assert_eq!(f.manner, Manner::new(Format::Chat));
    assert!(!f.thinks && f.aims);
}

#[tokio::test]
async fn why_it_cannot_be_used() {
    let args = hits(Places::Pixels, 0);
    let wrong = json!({"steps": [{"do": "click", "color": "red", "x": 100, "y": 100}, {"do": "click", "color": "green", "x": 500, "y": 300}, {"do": "click", "color": "blue", "x": 900, "y": 500}]});
    let has_picture = |a: &Asked| a.body.to_string().contains("image_url");
    let why = async |reply: Box<dyn Fn(&Asked) -> Reply + Send + Sync>| tried("/v1", only_chat(reply)).await.found.unwrap_err();
    assert_eq!(why(Box::new(|_| no(401, "Incorrect API key provided"))).await, Refusal::Key("Incorrect API key provided".into()));
    assert_eq!(why(Box::new(|_| no(402, "Insufficient Balance"))).await, Refusal::Money);
    assert_eq!(why(Box::new(|_| no(429, "You exceeded your current quota: insufficient_quota"))).await, Refusal::Money);
    // it says that it sees none, turns pictures down, or guesses
    assert_eq!(why(Box::new(move |_| chat(&wrong, 0))).await, Refusal::Blind);
    let a = args.clone();
    assert_eq!(why(Box::new(move |q| if has_picture(q) { no(400, "unsupported content type") } else { chat(&a, 0) })).await, Refusal::Blind);
    assert_eq!(why(Box::new(|_| says("好的，我点一下"))).await, Refusal::NoHands);
    assert_eq!(why(Box::new(|q| if q.body.get("tools").is_some() { no(400, "tools are not supported") } else { says("好") })).await, Refusal::NoHands);
    assert_eq!(why(Box::new(|_| no(400, "something else"))).await, Refusal::Other("{\"error\":{\"message\":\"something else\"}}".into()));
    // a page for people, and nothing at all
    assert_eq!(tried("", |_| (200, "text/html", "<html></html>".into())).await.found.unwrap_err(), Refusal::NotAnApi);
    assert_eq!(tried("", |_| nothing()).await.found.unwrap_err(), Refusal::NotAnApi);
    let gone = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap();
    let http = crate::vision::client().unwrap();
    assert_eq!(probe(&http, &format!("http://{gone}/v1"), "m", None, |_| {}).await.unwrap_err(), Refusal::Unreachable);
    assert_eq!(probe(&http, "http://example.com/v1", "m", None, |_| {}).await.unwrap_err(), Refusal::Address(BadAddress::Open));
}

#[tokio::test]
async fn names_like_the_one_that_is_not_there() {
    let w = tried("/v1", |a| match a.path.as_str() {
        "/v1/models" => (200, "application/json", json!({"data": [{"id": "vendor/some-model-2"}, {"id": "some-mode1"}, {"id": "whisper-large"}]}).to_string()),
        p if p.ends_with("/chat/completions") => no(404, "The model `some-model` does not exist"),
        _ => nothing(),
    })
    .await;
    assert_eq!(w.found.unwrap_err(), Refusal::NoModel(vec!["some-mode1".into(), "vendor/some-model-2".into()]));
    let all = ["qwen3.8-flash", "qwen3.8-max", "deepseek-flash", "gpt-6.1-terra"].map(String::from);
    assert_eq!(alike("Qwen3.8 Flash", &all)[0], "qwen3.8-flash");
    assert_eq!(alike("deepseek", &all), ["deepseek-flash"]);
    assert!(alike("zzz", &all).is_empty());
}

#[tokio::test]
async fn the_header_of_the_key_is_found() {
    let args = hits(Places::Pixels, 0);
    let w = tried("/v1/messages", move |a| if a.head.contains("authorization: bearer") { messages(&args) } else { no(401, "missing authorization") }).await;
    assert_eq!(w.found.unwrap().manner.without, [Extra::OwnHeader].into());
}

/// A line that stays open, on which the second question goes on from the first.
#[tokio::test]
async fn a_line_that_remembers() {
    for (remembers, line) in [(true, true), (false, false)] {
        let (url, mut got) = crate::conversation::tests::stand_in(move |q| {
            let known = q["previous_response_id"].is_null() || remembers;
            Some(vec![(0, if known { json!({"type": "response.completed", "response": {"id": "r1"}}) } else { json!({"type": "error", "message": "previous_response_id is not supported"}) })])
        })
        .await;
        let (http, auth) = (crate::vision::client().unwrap(), Auth::Key(crate::key::Key::fake("sk-test")));
        let s = Service { http: &http, auth: Some(&auth), model: "m", pictures: Default::default(), talk: Talk::begin(), asked: AtomicU32::new(0) };
        let f = Found { address: url, manner: Manner::new(Format::Responses), places: Places::Pixels, near: Places::Pixels, aims: true, large: false, thinks: false, line: false, ms: 1 };
        assert_eq!(s.line(&f).await, line);
        let (first, second) = (got.recv().await.unwrap(), got.recv().await.unwrap());
        assert_eq!((&first["type"], &first["store"], &second["previous_response_id"]), (&json!("response.create"), &json!(false), &json!("r1")));
    }
}

#[test]
fn what_was_found_is_kept_beside_the_keys() {
    let dir = std::env::temp_dir().join(format!("sayhand-found-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let f = |ms| Found { address: "https://x.com/v1/responses".into(), manner: Manner { depth: Depth::Effort, least: "low".into(), without: [Extra::Sealed].into(), ..Manner::new(Format::Chat) }, places: Places::Thousandths, near: Places::Thousandths, aims: true, large: false, thinks: false, line: true, ms };
    let of = |url: &str, model: &str| kept_in::<Found>(&dir, "model", url, model);
    assert_eq!(of("https://x.com/v1", "a"), None);
    keep_in(&dir, "model", "https://x.com/v1/", "a", &f(1)).unwrap();
    keep_in(&dir, "model", "https://x.com/v1", "b", &f(2)).unwrap();
    keep_in(&dir, "model", "https://x.com/v1", "a", &f(3)).unwrap();
    assert_eq!((of("https://x.com/v1", " a "), of("https://x.com/v1", "b"), of("https://y.com/v1", "a")), (Some(f(3)), Some(f(2)), None));
    std::fs::write(dir.join(FILE), "{broken").unwrap();
    assert_eq!(of("https://x.com/v1", "a"), None, "then it is tried again");
    std::fs::remove_dir_all(&dir).unwrap();
    let text = |f: Found| f.text();
    assert_eq!(text(f(1234)), "可以用，每步约 1.2 秒");
    assert_eq!(text(Found { thinks: true, ..f(12_400) }), "能用，但每步都会先想，约 12 秒");
    assert_eq!(text(Found { aims: false, ..f(1) }), "能用，但点得不准");
}

#[test]
fn every_reason_is_said_in_words() {
    let other = |message: &str| Refusal::Other(json!({"error": {"message": message}}).to_string()).text();
    // all of it, so that the user can do something about it or pass it on
    assert_eq!(other(&format!("bad\n{}", "字".repeat(300))), format!("服务拒绝了请求：bad {}", "字".repeat(300)));
    let long = other(&"字".repeat(SHOWN + 1));
    assert!(long.ends_with("字…") && long.chars().count() == 8 + SHOWN + 1, "{long}");
    assert_eq!(Refusal::Other("<!DOCTYPE html><html><head><title>502\n Bad Gateway</title></head><body>".into()).text(), "服务拒绝了请求：502 Bad Gateway");
    assert_eq!((Refusal::Other("<html><body>".into()).text(), Refusal::Key(String::new()).text()), ("服务拒绝了请求".into(), "Key 无效，或没有权限使用这个模型".into()));
    assert_eq!(Refusal::Key("OpenCode Go subscription required.".into()).text(), "Key 无效，或没有权限使用这个模型：OpenCode Go subscription required.");
    assert_eq!([Refusal::Unreachable.field(), Refusal::Key(String::new()).field(), Refusal::Blind.field(), Refusal::Money.field()], ["url", "key", "model", ""]);
    for r in [Refusal::Address(BadAddress::Open), Refusal::Address(BadAddress::Secret), Refusal::Address(BadAddress::Unreadable), Refusal::Key(String::new()), Refusal::Money, Refusal::Busy, Refusal::NoModel(vec![]), Refusal::NoModel(vec!["a".into(), "b".into()]), Refusal::Blind, Refusal::NoHands, Refusal::Unreachable, Refusal::NotAnApi, Refusal::Other("x".into())] {
        assert!(!r.text().is_empty());
    }
    assert!(Refusal::NoModel(vec!["a".into(), "b".into()]).text().contains("a、b"));
}

/// What OpenCode's Go answers whoever does not say which conversation it is, letter by letter, seen on 2026-12-29.
pub const NO_SESSION: &str = r#"{"type":"error","error":{"type":"MissingSessionID","message":"Request is missing x-opencode-session and cannot be routed efficiently. Please see https://opencode.ai/docs/console/go/#where-can-i-use-it"}}"#;

/// OpenCode as it is: it looks for the conversation first, then at the key, and only then at the question.
fn opencode(reply: impl Fn(&Asked) -> Reply + Send + Sync + 'static) -> impl Fn(&Asked) -> Reply + Send + Sync + 'static {
    move |a| match a.path.as_str() {
        "/zen/go/v1/models" => (200, "application/json", json!({"object": "list", "data": [
            {"id": "deepseek-v4.1-flash", "name": "DeepSeek V4.1 Flash 1214", "type": "chat", "modalities": {"input": ["text", "image/jpeg", "image/png"], "output": ["text"]}, "capabilities": {"tools": {"supported": true}}},
            {"id": "deepseek-v4-pro", "name": "DeepSeek V4 Pro", "type": "chat", "modalities": {"input": ["text"], "output": ["text"]}, "capabilities": {"tools": {"supported": true}}},
            {"id": "gpt-6-luna-decision", "name": "GPT-6 Luna Decision", "type": "decision", "modalities": {"input": ["text", "image/png"], "output": ["text"]}, "capabilities": {"tools": {"supported": false}}},
            {"id": "some-embedding", "name": "Some Embedding", "type": "embedding"}]}).to_string()),
        _ if a.talk().is_empty() => (400, "application/json", NO_SESSION.into()),
        _ if a.header("authorization") != Some("bearer sk-test") => (401, "application/json", json!({"error": {"type": "authentication_error", "message": "Invalid credential"}}).to_string()),
        p if p == "/zen/go/v1/chat/completions" => reply(a),
        _ => nothing(),
    }
}

#[tokio::test]
async fn opencode_can_be_tried_and_says_what_is_wrong() {
    let args = hits(Places::Pixels, 0);
    let (url, got) = service(opencode(move |a| if a.body["model"] == "deepseek-v4.1-flash" { chat(&args, 0) } else { no(403, "OpenCode Go subscription required.") })).await;
    let (http, there) = as_opencode(&url);
    let key = |k: &str| Auth::Key(crate::key::Key::fake(k));
    let ask = async |k: &str, model: &str| {
        let s = Service { http: &http, auth: Some(&key(k)), model, pictures: [picture(SIZE).unwrap(), picture(TRIED).unwrap()], talk: Talk::begin(), asked: AtomicU32::new(0) };
        s.settle(Format::Chat, &format!("{there}/v1/chat/completions"), &|_| ()).await
    };
    assert_eq!(ask("sk-test", "deepseek-v4.1-flash").await.unwrap().manner.format, Format::Chat);
    {
        let asked = got.lock().unwrap();
        assert!(asked.len() > 1 && asked.iter().all(|a| a.talk() == asked[0].talk() && a.talk().len() == 32), "one conversation, however many questions");
        assert!(asked.iter().all(|a| a.header("user-agent") == Some(concat!("sayhand/", env!("CARGO_PKG_VERSION")))));
    }
    assert_eq!(ask("sk-wrong", "deepseek-v4.1-flash").await.unwrap_err(), Refusal::Key("Invalid credential".into()));
    assert_eq!(ask("sk-test", "kimi").await.unwrap_err().text(), "Key 无效，或没有权限使用这个模型：OpenCode Go subscription required.");
    let talks: std::collections::HashSet<_> = got.lock().unwrap().iter().map(|a| a.talk().to_string()).collect();
    assert_eq!(talks.len(), 3, "a number of its own for each time it is tried");
    // the list shows what the model is called and hands over what it is asked for by. Those without eyes or hands are not in it
    let all = offers(&crate::vision::client().unwrap(), &format!("{url}/zen/go/v1"), None).await;
    assert_eq!(all.iter().map(|m| (m.id.as_str(), m.full.as_str())).collect::<Vec<_>>(), [("deepseek-v4.1-flash", "DeepSeek V4.1 Flash 1214")]);
    assert_eq!(alike("DeepSeek V4.1 Flash 1214", &["kimi-k3".into(), "deepseek-v4.1-flash".into()])[0], "deepseek-v4.1-flash", "typed by hand, without a list");
}
