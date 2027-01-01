use super::*;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A question as it has arrived.
#[derive(Clone, Debug)]
pub struct Asked {
    pub path: String,
    /// In small letters.
    pub head: String,
    pub body: Value,
}

/// Status, content type and text.
pub type Reply = (u16, &'static str, String);

/// Somebody else's service: answers every question as `reply` says, and keeps them all.
pub async fn service(reply: impl Fn(&Asked) -> Reply + Send + Sync + 'static) -> (String, Arc<Mutex<Vec<Asked>>>) {
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (url, got) = (format!("http://{}", server.local_addr().unwrap()), Arc::new(Mutex::new(vec![])));
    let (seen, reply) = (got.clone(), Arc::new(reply));
    tokio::spawn(async move {
        while let Ok((mut s, _)) = server.accept().await {
            let (seen, reply) = (seen.clone(), reply.clone());
            tokio::spawn(async move {
                let mut b = vec![];
                let (head, body) = loop {
                    if s.read_buf(&mut b).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let Some(p) = b.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                    let head = String::from_utf8_lossy(&b[..p]).to_lowercase();
                    let long = head.lines().find_map(|l| l.strip_prefix("content-length: ")?.trim().parse::<usize>().ok()).unwrap_or(0);
                    if b.len() >= p + 4 + long {
                        break (head, b[p + 4..].to_vec());
                    }
                };
                let path = head.split(' ').nth(1).unwrap_or("").to_string();
                // what is no JSON is a form
                let body = serde_json::from_slice(&body).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).into()));
                let asked = Asked { path, head, body };
                let (status, kind, text) = reply(&asked);
                seen.lock().unwrap().push(asked);
                let _ = s.write_all(format!("HTTP/1.1 {status} X\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}", text.len()).as_bytes()).await;
            });
        }
    });
    (url, got)
}

/// A client to whom this service is OpenCode, and the address it has then. Nothing goes to the real one.
pub fn as_opencode(url: &str) -> (reqwest::Client, String) {
    let here: std::net::SocketAddr = url.trim_start_matches("http://").parse().unwrap();
    (reqwest::Client::builder().no_proxy().resolve("opencode.ai", here).build().unwrap(), format!("http://opencode.ai:{}/zen/go", here.port()))
}

impl Asked {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(": "))
    }

    /// The conversation it says it belongs to, as OpenCode wants it.
    pub fn talk(&self) -> &str {
        self.header("x-opencode-session").unwrap_or("")
    }
}

/// As an event stream.
pub fn stream(events: &[Value]) -> String {
    events.iter().map(|e| format!("data: {e}\n\n")).collect()
}

fn chat(delta: Value) -> Value {
    json!({"id": "same", "choices": [{"index": 0, "delta": delta, "finish_reason": null}]})
}

fn stopped(why: &str) -> Value {
    json!({"id": "same", "choices": [{"index": 0, "delta": {}, "finish_reason": why}]})
}

/// Everything it says, except that it is at work.
fn told(r: &mut Reading, events: &[Value]) -> Vec<Value> {
    events.iter().flat_map(|e| r.take(e)).filter(|e| e["type"] != "alive").collect()
}

fn kinds(events: &[Value]) -> Vec<&str> {
    events.iter().map(|e| e["type"].as_str().unwrap().rsplit("response.").next().unwrap()).collect()
}

/// The arguments of the calls, as somebody puts them together who only knows the Responses API.
fn calls(events: &[Value]) -> Vec<(String, String)> {
    let done = events.iter().filter(|e| e["type"] == "response.function_call_arguments.done");
    done.map(|d| {
        let item = d["item_id"].as_str().unwrap();
        let begun = events.iter().find(|e| e["item"]["id"] == item).expect("nobody has heard of this call");
        let pieces: String = events.iter().filter(|e| e["type"] == "response.function_call_arguments.delta" && e["item_id"] == item).filter_map(|e| e["delta"].as_str()).collect();
        assert!(pieces.is_empty() || pieces == d["arguments"], "{pieces} {d}");
        (begun["item"]["name"].as_str().unwrap().to_string(), d["arguments"].as_str().unwrap().to_string())
    })
    .collect()
}

fn question() -> Value {
    json!({"model": "m", "stream": true, "reasoning": {"effort": "none"}, "tool_choice": "required", "instructions": "rules",
        "tools": [{"type": "function", "name": "act", "description": "does", "strict": true, "parameters": {"type": "object"}}],
        "input": [{"type": "function_call_output", "call_id": "c1", "output": "done"}, {"type": "function_call_output", "call_id": "written_x", "output": "t1"},
            {"role": "user", "content": [{"type": "input_text", "text": "Screen"}, {"type": "input_image", "image_url": "data:image/jpeg;base64,AAAA", "detail": "original"}]}]})
}

#[test]
fn an_address_may_be_written_in_many_ways() {
    let of = |s: &str| addresses(s).unwrap().into_iter().map(|(f, a)| format!("{f:?} {a}")).collect::<Vec<_>>();
    assert_eq!(of("https://api.x.com/v1"), ["Responses https://api.x.com/v1/responses", "Chat https://api.x.com/v1/chat/completions", "Messages https://api.x.com/v1/messages"]);
    assert_eq!(of("https://api.x.com/v1/"), of("https://api.x.com/v1"));
    // the version is left out, and so is the scheme
    assert_eq!(of("api.x.com")[..3], ["Responses https://api.x.com/v1/responses", "Responses https://api.x.com/responses", "Chat https://api.x.com/v1/chat/completions"]);
    // the whole address says which language it is
    assert_eq!(of(" https://x.com/api/v3/chat/completions "), ["Chat https://x.com/api/v3/chat/completions"]);
    assert_eq!(of("https://x.com/v1/responses"), ["Responses https://x.com/v1/responses"]);
    assert_eq!(of("https://x.com/anthropic/v1/messages"), ["Messages https://x.com/anthropic/v1/messages"]);
    // Gemini, as Google writes it, with the stroke at the end
    let google = "https://generativelanguage.googleapis.com/v1beta/openai";
    assert_eq!(of(&format!("{google}/")), [format!("Responses {google}/responses"), format!("Chat {google}/chat/completions"), format!("Messages {google}/messages")]);
    for a in ["https://api.anthropic.com", "https://x.com/anthropic"] {
        assert!(of(a)[0].starts_with("Messages ") && of(a)[0].ends_with("/v1/messages"), "{:?}", of(a));
    }
    // what somebody needs to get through stays
    assert_eq!(of("https://x.com/v1/chat/completions?api-version=2")[0], "Chat https://x.com/v1/chat/completions?api-version=2");
}

#[test]
fn some_addresses_are_turned_down() {
    for (a, why) in [("http://x.com/v1", BadAddress::Open), ("https://x.com/v1?key=abc", BadAddress::Secret), ("https://me:pw@x.com", BadAddress::Secret), ("ftp://x.com", BadAddress::Unreadable), ("", BadAddress::Unreadable), ("https://", BadAddress::Unreadable)] {
        assert_eq!(addresses(a).unwrap_err(), why, "{a}");
    }
    for a in ["http://localhost:8000/v1", "http://127.0.0.1:11434", "http://[::1]:80", "http://192.168.1.5:3000"] {
        assert!(addresses(a).is_ok(), "{a}");
    }
}

#[test]
fn a_question_in_chat_completions() {
    let r = Manner::new(Format::Chat).whole(&question());
    let m = r["messages"].as_array().unwrap();
    assert_eq!(m.iter().map(|m| m["role"].as_str().unwrap()).collect::<Vec<_>>(), ["system", "tool", "user"]);
    assert_eq!(m[1], json!({"role": "tool", "tool_call_id": "c1", "content": "done"}));
    // a call that was only written down gets no result of a call
    assert_eq!(m[2]["content"].as_array().unwrap().iter().map(|p| p["type"].as_str().unwrap()).collect::<Vec<_>>(), ["text", "text", "image_url"]);
    assert_eq!(m[2]["content"][2]["image_url"]["url"], "data:image/jpeg;base64,AAAA");
    assert_eq!(r["tools"], json!([{"type": "function", "function": {"name": "act", "description": "does", "parameters": {"type": "object"}}}]));
    assert_eq!((&r["tool_choice"], &r["stream_options"]["include_usage"]), (&json!("required"), &json!(true)));
    assert!(["input", "instructions", "reasoning", "reasoning_effort", "store"].iter().all(|k| r.get(k).is_none()), "{r}");
    let r = Manner::new(Format::Chat).whole(&json!({"model": "m", "input": "text"}));
    assert_eq!(r, json!({"model": "m", "messages": [{"role": "user", "content": "text"}]}));
}

#[test]
fn a_question_in_messages() {
    let r = Manner::new(Format::Messages).whole(&question());
    assert_eq!(r["messages"].as_array().unwrap().len(), 1);
    let c = r["messages"][0]["content"].as_array().unwrap();
    assert_eq!(c.iter().map(|p| p["type"].as_str().unwrap()).collect::<Vec<_>>(), ["tool_result", "text", "text", "image"]);
    assert_eq!((&c[0]["tool_use_id"], &c[3]["source"]), (&json!("c1"), &json!({"type": "base64", "media_type": "image/jpeg", "data": "AAAA"})));
    assert_eq!((&r["system"][0]["text"], &r["tool_choice"], &r["max_tokens"]), (&json!("rules"), &json!({"type": "any"}), &json!(LONGEST)));
    assert_eq!(r["tools"][0], json!({"name": "act", "description": "does", "input_schema": {"type": "object"}, "eager_input_streaming": true}));
    let plain = Manner { without: [Extra::Cache, Extra::Eager, Extra::Forced].into(), ..Manner::new(Format::Messages) }.whole(&question());
    assert_eq!((&plain["system"], plain.get("tool_choice")), (&json!("rules"), None));
    assert!(!plain.to_string().contains("cache_control") && !plain.to_string().contains("eager"));
}

#[test]
fn a_question_in_responses() {
    let r = Manner::new(Format::Responses).whole(&question());
    assert_eq!((&r["store"], &r["include"], &r["tool_choice"]), (&json!(false), &json!(["reasoning.encrypted_content"]), &json!("required")));
    assert_eq!(r["input"].as_array().unwrap().iter().map(|i| i["type"].as_str().unwrap()).collect::<Vec<_>>(), ["function_call_output", "message"]);
    assert_eq!(r["input"][1]["content"][2]["detail"], "high");
}

#[test]
fn everybody_is_told_in_their_own_way_how_long_to_think() {
    let of = |format, depth, least: &str, effort: &str| {
        let r = Manner { depth, least: least.into(), ..Manner::new(format) }.head(&json!({"model": "m", "reasoning": {"effort": effort}}));
        ["reasoning_effort", "reasoning", "thinking", "enable_thinking", "output_config"].iter().filter_map(|k| Some(format!("{k} {}", r.get(*k)?))).collect::<Vec<_>>().join(" ")
    };
    use {Depth::*, Format::*};
    for (format, depth, least, little, much) in [
        (Chat, Silent, "", "", ""),
        (Chat, Effort, "none", "reasoning_effort \"none\"", "reasoning_effort \"high\""),
        (Chat, Effort, "low", "reasoning_effort \"low\"", "reasoning_effort \"high\""),
        (Chat, Thinking, "", "thinking {\"type\":\"disabled\"}", "thinking {\"type\":\"enabled\"}"),
        (Chat, Enable, "", "enable_thinking false", "enable_thinking true"),
        (Chat, Reasoning, "none", "reasoning {\"effort\":\"none\"}", "reasoning {\"effort\":\"high\"}"),
        (Responses, Reasoning, "low", "reasoning {\"effort\":\"low\"}", "reasoning {\"effort\":\"high\"}"),
        (Messages, Effort, "low", "output_config {\"effort\":\"low\"}", "output_config {\"effort\":\"high\"}"),
        (Messages, Thinking, "", "thinking {\"type\":\"disabled\"}", "thinking {\"type\":\"adaptive\"}"),
    ] {
        assert_eq!((of(format, depth, least, "none"), of(format, depth, least, "high"), of(format, depth, least, "")), (little.into(), much.into(), String::new()), "{format:?} {depth:?}");
    }
}

#[test]
fn what_is_not_taken_is_left_out() {
    let chat = Manner { depth: Depth::Effort, least: "none".into(), ..Manner::new(Format::Chat) };
    // it says what it minds
    let next = chat.yielding("tool_choice 'required' is not supported").unwrap();
    assert_eq!((next.without.len(), next.with(Extra::Forced), next.depth), (1, false, Depth::Effort));
    assert_eq!(chat.yielding("Unknown parameter: reasoning_effort").unwrap().depth, Depth::Silent);
    assert!(!chat.yielding("reasoning_content is not allowed").unwrap().with(Extra::Thoughts));
    // it does not: one after the other, and then there is an end
    let (mut m, mut n) = (chat, 0);
    while let Some(next) = m.yielding("bad request") {
        assert_ne!(next, m);
        (m, n) = (next, n + 1);
    }
    assert_eq!((n, m.depth), (5, Depth::Silent));
}

#[test]
fn whoever_turns_down_how_long_to_think_is_told_to_think_little() {
    let chat = Manner { depth: Depth::Effort, least: "none".into(), ..Manner::new(Format::Chat) };
    let of = |m: &Manner| m.head(&json!({"model": "m", "reasoning": {"effort": "high"}, "input": []}))["reasoning_effort"].clone();
    let calm = chat.after("reasoning_effort must be one of none, low").unwrap();
    assert_eq!((of(&chat), of(&calm)), (json!("high"), json!("none")));
    // if that is no help either, nothing is said about it
    assert_eq!(of(&calm.after("unknown field reasoning_effort").unwrap()), Value::Null);
    // anything else has nothing to do with it, and it is not remembered for the next time
    assert!(!chat.after("tool_choice is not supported").unwrap().turned_down);
    assert!(!serde_json::from_value::<Manner>(json!(calm)).unwrap().turned_down);
}

#[test]
fn an_answer_in_chat_completions() {
    let events = [
        chat(json!({"role": "assistant", "content": null, "reasoning_content": "Let"})),
        chat(json!({"reasoning_content": " me"})),
        chat(json!({"tool_calls": [{"index": 0, "id": "a", "type": "function", "function": {"name": "act", "arguments": ""}, "extra_content": {"google": {"thought_signature": "sig"}}}]})),
        chat(json!({"tool_calls": [{"index": 0, "function": {"arguments": "{\"steps\":"}}]})),
        chat(json!({"tool_calls": [{"index": 0, "id": "", "function": {"name": "", "arguments": "[]}"}}]})),
        chat(json!({"tool_calls": [{"index": 1, "id": "b", "type": "function", "function": {"name": "done", "arguments": "{}"}}]})),
        stopped("tool_calls"),
        json!({"id": "same", "choices": [], "usage": {"prompt_tokens": 100, "completion_tokens": 9, "prompt_tokens_details": {"cached_tokens": 80}, "completion_tokens_details": {"reasoning_tokens": 4}, "cost": 0.01}}),
    ];
    let mut r = Reading::new(Format::Chat);
    let mut out = told(&mut r, &events);
    out.extend(r.line(b"data: [DONE]\n"));
    assert_eq!(kinds(&out), ["reasoning_text.delta", "reasoning_text.delta", "output_item.added", "function_call_arguments.delta", "function_call_arguments.delta", "function_call_arguments.done", "output_item.added", "function_call_arguments.delta", "function_call_arguments.done", "completed"]);
    assert_eq!(calls(&out), [("act".into(), "{\"steps\":[]}".into()), ("done".into(), "{}".into())]);
    let end = &out.last().unwrap()["response"];
    assert_eq!(end["usage"], json!({"input_tokens": 100, "input_tokens_details": {"cached_tokens": 80, "cache_write_tokens": 0}, "output_tokens": 9, "output_tokens_details": {"reasoning_tokens": 4}, "cost": 0.01}));
    // everything that came goes back, the sign on the call as well
    assert_eq!(end["kept"], json!([{"role": "assistant", "content": "", "reasoning_content": "Let me", "tool_calls": [
        {"id": "a", "type": "function", "function": {"name": "act", "arguments": "{\"steps\":[]}"}, "extra_content": {"google": {"thought_signature": "sig"}}},
        {"id": "b", "type": "function", "function": {"name": "done", "arguments": "{}"}}]}]));
    assert!(r.end().is_empty() && r.take(&stopped("stop")).is_empty(), "that was all");
    let quiet = Manner { without: [Extra::Thoughts].into(), ..Manner::new(Format::Chat) }.kept(&end["kept"]);
    assert!(quiet[0].get("reasoning_content").is_none() && quiet[0]["tool_calls"].is_array());
}

#[test]
fn calls_that_are_told_in_odd_ways() {
    let call = |index: Option<u64>, id: &str, name: &str, args: Value| {
        let mut c = json!({"id": id, "type": "function", "function": {"name": name, "arguments": args}});
        if let Some(i) = index {
            c["index"] = json!(i);
        }
        chat(json!({"tool_calls": [c]}))
    };
    let two = [("act".to_string(), "{\"a\":1}".to_string()), ("done".to_string(), "{}".to_string())];
    for (what, events) in [
        ("all have the same number", vec![call(Some(0), "a", "act", json!("{\"a\":1}")), call(Some(0), "b", "done", json!("{}"))]),
        ("no numbers", vec![call(None, "a", "act", json!("{\"a\"")), call(None, "a", "", json!(":1}")), call(None, "b", "done", json!("{}"))]),
        ("name and id again and again", vec![call(Some(0), "a", "act", json!("{\"a\"")), call(Some(0), "a", "act", json!(":1}")), call(Some(1), "b", "done", json!(""))]),
        ("another id with every piece", vec![call(Some(0), "a", "act", json!("{\"a\"")), call(Some(0), "z", "act", json!(":1}")), call(Some(1), "b", "done", json!("{}"))]),
        ("no ids, and arguments that are not written down", vec![call(Some(0), "", "act", json!({"a": 1})), call(Some(1), "", "done", json!({}))]),
    ] {
        let mut r = Reading::new(Format::Chat);
        let mut out = told(&mut r, &events);
        out.extend(told(&mut r, &[stopped("stop")]));
        out.extend(r.end());
        assert_eq!(calls(&out), two, "{what}");
        let kept = out.last().unwrap()["response"]["kept"][0]["tool_calls"].as_array().unwrap().clone();
        let ids: BTreeSet<_> = kept.iter().map(|c| c["id"].as_str().unwrap().to_string()).collect();
        assert!(ids.len() == 2 && !ids.contains(""), "{what}: {ids:?}");
        assert!(kept.iter().all(|c| c.get("index").is_none()));
    }
}

#[test]
fn thoughts_with_a_number_are_put_together() {
    let mut r = Reading::new(Format::Chat);
    let part = |t: Value| chat(json!({"reasoning": "x", "reasoning_details": [t]}));
    let mut out = told(&mut r, &[
        part(json!({"type": "reasoning.text", "text": "I ", "index": 0})),
        part(json!({"type": "reasoning.text", "text": "see", "index": 0})),
        part(json!({"type": "reasoning.text", "signature": "s", "index": 0})),
        part(json!({"type": "reasoning.encrypted", "data": "d", "index": 1})),
        chat(json!({"content": "好"})),
        stopped("stop"),
    ]);
    out.extend(r.end());
    let end = &out.last().unwrap()["response"];
    assert_eq!(end["kept"][0]["reasoning_details"], json!([{"type": "reasoning.text", "text": "I see", "index": 0, "signature": "s"}, {"type": "reasoning.encrypted", "data": "d", "index": 1}]));
    assert_eq!((&end["said"], end["output"][0]["content"][0]["text"].as_str()), (&json!("好"), Some("好")));
}

#[test]
fn an_answer_in_messages() {
    let begin = |i: u64, b: Value| json!({"type": "content_block_start", "index": i, "content_block": b});
    let piece = |i: u64, d: Value| json!({"type": "content_block_delta", "index": i, "delta": d});
    let stop = |i: u64| json!({"type": "content_block_stop", "index": i});
    let events = [
        json!({"type": "message_start", "message": {"id": "m", "usage": {"input_tokens": 5, "cache_read_input_tokens": 100, "cache_creation_input_tokens": 20, "output_tokens": 1}}}),
        begin(0, json!({"type": "thinking", "thinking": "", "signature": ""})),
        json!({"type": "ping"}),
        piece(0, json!({"type": "signature_delta", "signature": "Eq"})),
        stop(0),
        begin(1, json!({"type": "tool_use", "id": "t1", "name": "act", "input": {}})),
        piece(1, json!({"type": "input_json_delta", "partial_json": "{\"steps\":["})),
        piece(1, json!({"type": "input_json_delta", "partial_json": "]}"})),
        stop(1),
        begin(2, json!({"type": "tool_use", "id": "t2", "name": "done", "input": {}})),
        stop(2),
        json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 30, "output_tokens_details": {"thinking_tokens": 12}}}),
        json!({"type": "message_stop"}),
    ];
    let out = told(&mut Reading::new(Format::Messages), &events);
    assert_eq!(calls(&out), [("act".into(), "{\"steps\":[]}".into()), ("done".into(), "{}".into())]);
    let end = &out.last().unwrap()["response"];
    assert_eq!(end["usage"], json!({"input_tokens": 125, "input_tokens_details": {"cached_tokens": 100, "cache_write_tokens": 20}, "output_tokens": 30, "output_tokens_details": {"reasoning_tokens": 12}}));
    assert_eq!(end["kept"], json!([{"role": "assistant", "content": [{"type": "thinking", "thinking": "", "signature": "Eq"}, {"type": "tool_use", "id": "t1", "name": "act", "input": {"steps": []}}, {"type": "tool_use", "id": "t2", "name": "done", "input": {}}]}]));
    // broken arguments go back as an object
    let out = told(&mut Reading::new(Format::Messages), &[begin(0, json!({"type": "tool_use", "id": "a", "name": "act", "input": {}})), piece(0, json!({"type": "input_json_delta", "partial_json": "{\"steps\":[}"})), stop(0), json!({"type": "message_stop"})]);
    assert_eq!(out.last().unwrap()["response"]["kept"][0]["content"][0]["input"], json!({"INVALID_JSON": "{\"steps\":[}"}));
}

#[test]
fn an_answer_in_responses() {
    let call = json!({"type": "function_call", "id": "fc", "call_id": "c", "name": "act", "arguments": "{\"steps\":[]}"});
    let output = json!([{"type": "reasoning", "id": "rs_1", "summary": []}, {"type": "reasoning", "id": "rs_2", "summary": [], "encrypted_content": "x"}, call]);
    let events = [
        json!({"type": "response.created", "response": {"id": "r"}}),
        json!({"type": "response.output_item.added", "item": {"type": "function_call", "id": "fc", "call_id": "c", "name": "act"}}),
        json!({"type": "response.function_call_arguments.delta", "item_id": "fc", "delta": "{\"steps\":[]}"}),
        json!({"type": "response.completed", "response": {"id": "r", "output": output, "usage": {"input_tokens": 3}, "error": null}}),
    ];
    let out = told(&mut Reading::new(Format::Responses), &events);
    assert_eq!(calls(&out), [("act".into(), "{\"steps\":[]}".into())], "that they are complete is said even if the service does not say so");
    let end = &out.last().unwrap()["response"];
    // the first thought is only a number of something nobody has stored
    assert_eq!((&end["kept"], &end["origin"], &end["usage"]["input_tokens"]), (&json!([output[1], call]), &json!("r"), &json!(3)));
}

#[test]
fn a_call_that_was_written_down_counts() {
    let step = "{\"do\":\"click\",\"x\":1,\"y\":2}";
    let steps = format!("{{\"steps\":[{step}]}}");
    for text in [
        format!("<tool_call>\n{{\"name\": \"act\", \"arguments\": {steps}}}\n</tool_call>"),
        format!("```json\n{steps}\n```"),
        format!("[{step}]"),
        step.to_string(),
        format!("<think>hm {{}}</think>\n{steps}"),
        json!({"name": "act", "parameters": steps}).to_string(),
    ] {
        let mut r = Reading::new(Format::Chat);
        let mut out = told(&mut r, &[chat(json!({"content": text})), stopped("stop")]);
        out.extend(r.end());
        assert_eq!(calls(&out), [("act".into(), steps.clone())], "{text}");
        let id = out[0]["item"]["call_id"].as_str().unwrap();
        assert!(id.starts_with(WRITTEN) && out.last().unwrap()["response"].get("said").is_none());
    }
    // these are for the user
    for text in ["我点了 [1] 这里", "用 {\"steps\": []} 就行", "{\"price\": 3}", "好的"] {
        let mut r = Reading::new(Format::Chat);
        told(&mut r, &[chat(json!({"content": text})), stopped("stop")]);
        let out = r.end();
        assert_eq!((out.len(), &out[0]["response"]["said"]), (1, &json!(text)));
    }
}

#[test]
fn an_answer_that_breaks_off_is_an_error() {
    let end = |events: &[Value]| {
        let mut r = Reading::new(Format::Chat);
        let mut out = told(&mut r, events);
        out.extend(r.end());
        out.last().unwrap()["type"].as_str().unwrap().to_string()
    };
    let half = chat(json!({"tool_calls": [{"index": 0, "id": "a", "function": {"name": "act", "arguments": "{\"st"}}]}));
    let whole = chat(json!({"tool_calls": [{"index": 0, "id": "a", "function": {"name": "act", "arguments": "{}"}}]}));
    assert_eq!(end(&[half.clone()]), "error");
    assert_eq!(end(&[whole]), "response.completed", "it only has not said that this was all");
    assert_eq!(end(&[half, stopped("length")]), "response.incomplete");
    assert_eq!(end(&[stopped("content_filter")]), "response.failed");
    assert_eq!(end(&[chat(json!({"content": "a"})), json!({"error": {"message": "overloaded", "code": 429}, "choices": [{"finish_reason": "error"}]})]), "error");
    assert_eq!(kinds(&Reading::new(Format::Messages).take(&json!({"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}))), ["error"]);
    assert_eq!(kinds(&Reading::new(Format::Messages).end()), ["error"]);
}

async fn all(r: reqwest::Response, format: Format) -> Result<Vec<Value>> {
    let (mut a, mut out) = (Answering::new(r, format), vec![]);
    while let Some(e) = a.next().await? {
        out.push(e);
    }
    Ok(out)
}

/// A whole conversation of two questions over HTTP, in every language, as a stream and in one piece.
#[tokio::test]
async fn it_goes_there_and_back() {
    let chat_whole = json!({"choices": [{"message": {"role": "assistant", "content": null, "tool_calls": [{"id": "a", "type": "function", "function": {"name": "act", "arguments": "{}"}}]}, "finish_reason": "tool_calls"}], "usage": {"prompt_tokens": 1}});
    let messages_whole = json!({"type": "message", "content": [{"type": "tool_use", "id": "a", "name": "act", "input": {}}], "stop_reason": "tool_use", "usage": {"input_tokens": 1}});
    let responses_whole = json!({"id": "r", "status": "completed", "error": null, "output": [{"type": "function_call", "id": "f", "call_id": "a", "name": "act", "arguments": "{}"}], "usage": {"input_tokens": 1}});
    let chat_stream = format!(": hello\r\n\r\ndata:{}\r\n\r\ndata: {}\r\n\r\ndata: [DONE]\r\n\r\n", chat(json!({"tool_calls": [{"index": 0, "id": "a", "function": {"name": "act", "arguments": "{}"}}]})), stopped("tool_calls"));
    let messages_stream = stream(&[json!({"type": "content_block_start", "index": 0, "content_block": {"type": "tool_use", "id": "a", "name": "act", "input": {}}}), json!({"type": "content_block_stop", "index": 0}), json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}}), json!({"type": "message_stop"})]);
    let responses_stream = stream(&[json!({"type": "response.output_item.added", "item": {"type": "function_call", "id": "f", "call_id": "a", "name": "act"}}), json!({"type": "response.completed", "response": responses_whole})]);
    let http = crate::vision::client().unwrap();
    let key = HeaderValue::from_static("Bearer secret");
    for (format, text, kind) in [
        (Format::Chat, chat_whole.to_string(), "application/json"),
        (Format::Chat, chat_stream, "text/event-stream"),
        (Format::Messages, messages_whole.to_string(), "application/json"),
        (Format::Messages, messages_stream, "text/event-stream"),
        (Format::Responses, responses_whole.to_string(), "application/json"),
        (Format::Responses, responses_stream, "text/event-stream"),
    ] {
        let (url, got) = service(move |_| (200, kind, text.clone())).await;
        let (m, address) = (Manner::new(format), addresses(&format!("{url}/v1")).unwrap().into_iter().find(|a| a.0 == format).unwrap().1);
        let first = m.post(&http, &address, Some(&key), &Talk::begin(), m.whole(&question()).to_string().into()).await.unwrap();
        let out = all(first, format).await.unwrap();
        assert_eq!(calls(&out), [("act".into(), "{}".into())], "{format:?} {kind}");
        let mut next = m.whole(&question());
        next[format.field()].as_array_mut().unwrap().extend(m.kept(&out.last().unwrap()["response"]["kept"]));
        m.post(&http, &address, Some(&key), &Talk::begin(), next.to_string().into()).await.unwrap();
        let got = got.lock().unwrap().clone();
        assert!(got[0].path.ends_with(format.path()) && got[1].body.to_string().starts_with(&got[0].body[format.field()].to_string()[..1].replace('[', "{")), "{}", got[0].path);
        assert_eq!((got[0].head.contains("x-api-key: secret"), got[0].head.contains("authorization: bearer secret")), (format == Format::Messages, format != Format::Messages));
        let back = got[1].body[format.field()].as_array().unwrap().last().unwrap().to_string();
        assert!(back.contains("\"act\"") && back.contains("\"a\""), "{back}");
    }
    let (url, _) = service(|_| (200, "text/html", "<html>welcome</html>".into())).await;
    let r = Manner::new(Format::Chat).post(&http, &url, None, &Talk::begin(), "{}".into()).await.unwrap();
    assert!(all(r, Format::Chat).await.is_err(), "a web page is no answer");
}

#[tokio::test]
async fn opencode_is_told_which_conversation_it_is_and_nobody_else_is() {
    let (one, other) = (Talk::begin(), Talk::begin());
    let number = |t: &Talk, a: &str| t.papers(a).get("x-opencode-session").map(|v| v.to_str().unwrap().to_string());
    for a in ["https://opencode.ai/zen/go/v1/chat/completions", "https://OpenCode.ai/inference/go/v1/models", "wss://opencode.ai/x", "https://eu.opencode.ai/v1"] {
        let n = number(&one, a).unwrap();
        assert!(n.len() == 32 && n.chars().all(|c| c.is_ascii_hexdigit()), "{n}");
        assert_eq!((number(&one, a), number(&other, a) == Some(n.clone())), (Some(n), false));
        assert_eq!(one.papers(a)["user-agent"], concat!("SayHand/", env!("CARGO_PKG_VERSION")));
        assert_eq!(one.papers(a).len(), 2);
    }
    for a in ["https://api.deepseek.com/v1", "https://notopencode.ai/v1", "https://opencode.ai.example.com/v1", "https://example.com/opencode.ai/v1", "https://example.com/?a=opencode.ai", "http://127.0.0.1:1234/v1", "opencode.ai", ""] {
        assert!(one.papers(a).is_empty(), "{a}");
    }
    // what arrives at anybody else has not changed by a letter
    let (url, got) = service(|_| (200, "application/json", "{}".into())).await;
    let http = crate::vision::client().unwrap();
    let key = HeaderValue::from_static("Bearer secret");
    Manner::new(Format::Chat).post(&http, &format!("{url}/v1/chat/completions"), Some(&key), &one, "{}".into()).await.unwrap();
    let head = got.lock().unwrap()[0].head.clone();
    let mut lines: Vec<_> = head.lines().skip(1).map(|l| l.split(':').next().unwrap()).collect();
    lines.sort();
    assert_eq!(lines, ["accept", "authorization", "content-length", "content-type", "host"], "{head}");
}
