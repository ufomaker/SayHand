//! The Responses API itself, as others offer it. Little has to be turned into anything, but not everybody takes all of it, and what the service
//! does not store has to come along sealed.
use super::{End, Extra, Manner, New, Part, alive, number};
use serde_json::{Value, json};

pub fn head(b: &Value, m: &Manner) -> Value {
    let mut out = json!({"model": b["model"]});
    if b["stream"] == true {
        out["stream"] = json!(true);
    }
    if m.with(Extra::Unstored) {
        out["store"] = json!(false);
    }
    if m.with(Extra::Sealed) {
        out["include"] = json!(["reasoning.encrypted_content"]);
    }
    if let Some(s) = b["instructions"].as_str().filter(|s| !s.is_empty()) {
        out["instructions"] = json!(s);
    }
    if let Some(tools) = b["tools"].as_array().filter(|t| !t.is_empty()) {
        // whoever does not know "strict" may turn it down, and what is written wrong is put right anyway
        let one = |t: &Value| json!({"type": "function", "name": t["name"], "description": t["description"], "parameters": t["parameters"], "strict": false});
        out["tools"] = tools.iter().map(one).collect();
        if b["tool_choice"] == "required" && m.with(Extra::Forced) {
            out["tool_choice"] = json!("required");
        }
        if b["parallel_tool_calls"].is_boolean() && m.with(Extra::Several) {
            out["parallel_tool_calls"] = b["parallel_tool_calls"].clone();
        }
    }
    out
}

pub fn said(input: &Value) -> Vec<Value> {
    let New { results, parts } = New::of(input);
    let mut out: Vec<Value> = results.iter().map(|(id, what)| json!({"type": "function_call_output", "call_id": id, "output": what})).collect();
    if !parts.is_empty() {
        let one = |p: &Part| match p {
            Part::Text(t) => json!({"type": "input_text", "text": t}),
            // "original" is a word only OpenAI knows
            Part::Picture(url) => json!({"type": "input_image", "image_url": url, "detail": "high"}),
        };
        out.push(json!({"type": "message", "role": "user", "content": parts.iter().map(one).collect::<Vec<_>>()}));
    }
    out
}

#[derive(Default)]
pub struct Reading {
    /// Arguments of calls that were told without ever being complete: name, id of the item, id of the call.
    open: Vec<String>,
}

impl Reading {
    pub fn take(&mut self, e: &Value) -> Vec<Value> {
        let kind = e["type"].as_str().unwrap_or("");
        match kind {
            "response.output_item.added" if e["item"]["type"] == "function_call" => self.open.push(e["item"]["id"].as_str().unwrap_or("").into()),
            "response.function_call_arguments.done" => self.open.retain(|i| e["item_id"] != i.as_str()),
            "response.completed" | "response.incomplete" | "response.failed" => {
                let mut out = if kind == "response.completed" { self.missing(&e["response"]) } else { vec![] };
                out.extend(end(&e["response"], kind));
                return out;
            }
            k if k.starts_with("response.") || k == "error" => {}
            _ => return alive(),
        }
        vec![e.clone()]
    }

    /// Not everybody says that the arguments are complete.
    fn missing(&mut self, r: &Value) -> Vec<Value> {
        let open = std::mem::take(&mut self.open);
        let calls = r["output"].as_array().into_iter().flatten().filter(|i| i["type"] == "function_call");
        calls.filter(|c| c["id"].as_str().is_some_and(|i| open.iter().any(|o| o == i))).map(|c| super::done(c["id"].as_str().unwrap_or(""), c["arguments"].as_str().unwrap_or("{}"))).collect()
    }

    pub fn at_once(&mut self, v: &Value) -> Vec<Value> {
        if !v["output"].is_array() {
            return vec![json!({"type": "error", "message": "回答的不是 API"})];
        }
        let mut out = vec![];
        for c in v["output"].as_array().into_iter().flatten().filter(|i| i["type"] == "function_call") {
            let item = c["id"].as_str().or(c["call_id"].as_str()).unwrap_or("");
            out.push(super::begun(item, c["call_id"].as_str().unwrap_or(""), c["name"].as_str().unwrap_or("")));
            out.push(super::done(item, c["arguments"].as_str().unwrap_or("{}")));
        }
        let kind = match v["status"].as_str() {
            Some("incomplete") => "response.incomplete",
            Some("failed" | "cancelled") => "response.failed",
            _ => "response.completed",
        };
        out.extend(end(v, kind));
        out
    }
}

/// `r`: the response in the last event.
fn end(r: &Value, kind: &str) -> Vec<Value> {
    let output = || r["output"].as_array().into_iter().flatten();
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let calls = output().filter(|i| i["type"] == "function_call").map(|c| (s(&c["name"]), s(&c["call_id"]), s(&c["arguments"]))).collect();
    let text = output().filter(|i| i["type"] == "message").flat_map(|i| i["content"].as_array().into_iter().flatten()).filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n");
    // a thought that is only a number stands for something the service would have to have stored
    let there = |v: &Value| v.as_str().is_some_and(|s| !s.is_empty()) || v.as_array().is_some_and(|a| !a.is_empty());
    let kept = output().filter(|i| i["type"] != "reasoning" || there(&i["encrypted_content"]) || there(&i["content"])).cloned().collect();
    let why = || {
        let e = &r["error"];
        let e = if e.is_null() { &r["incomplete_details"]["reason"] } else { e };
        e["message"].as_str().or(e.as_str()).map_or_else(|| e.to_string(), String::from)
    };
    let bad = match kind {
        "response.incomplete" => Some(("response.incomplete", why())),
        "response.failed" => Some(("response.failed", why())),
        _ => None,
    };
    let mut out = End { id: format!("resp_{}", number()), calls, text, kept, usage: r["usage"].clone(), bad }.told();
    if let Some(last) = out.last_mut() {
        // the one by which the service knows it, for those who keep a line open
        last["response"]["origin"] = r["id"].clone();
        if r["error"]["code"].is_string() {
            last["response"]["error"]["code"] = r["error"]["code"].clone();
        }
    }
    out
}
