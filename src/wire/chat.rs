//! OpenAI's older language, Chat Completions. Nearly everybody speaks it, and nearly everybody adds something: thoughts under different names,
//! a sign on a call without which it is turned down later. So an answer is put together with everything that is in it, known or not, and goes
//! back that way.
use super::{End, Extra, Manner, New, Part, begun, done, more, number, object};
use serde_json::{Map, Value, json};

pub fn head(b: &Value, m: &Manner) -> Value {
    let mut out = json!({"model": b["model"]});
    if b["stream"] == true {
        out["stream"] = json!(true);
        if m.with(Extra::Counts) {
            out["stream_options"] = json!({"include_usage": true});
        }
    }
    if let Some(tools) = b["tools"].as_array().filter(|t| !t.is_empty()) {
        let one = |t: &Value| json!({"type": "function", "function": {"name": t["name"], "description": t["description"], "parameters": t["parameters"]}});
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
    // what became of the calls has to come right after them
    let mut out: Vec<Value> = results.iter().map(|(id, what)| json!({"role": "tool", "tool_call_id": id, "content": what})).collect();
    if parts.is_empty() {
        return out;
    }
    let content = if parts.iter().all(|p| matches!(p, Part::Text(_))) {
        // not everybody takes a list where a text will do
        json!(parts.iter().filter_map(|p| if let Part::Text(t) = p { Some(t.as_str()) } else { None }).collect::<Vec<_>>().join("\n"))
    } else {
        let one = |p: &Part| match p {
            Part::Text(t) => json!({"type": "text", "text": t}),
            Part::Picture(url) => json!({"type": "image_url", "image_url": {"url": url}}),
        };
        parts.iter().map(one).collect()
    };
    out.push(json!({"role": "user", "content": content}));
    out
}

pub struct Reading {
    id: String,
    /// The answer as it has to go back. Everything that has come is in it.
    message: Map<String, Value>,
    /// Of each call: the id of the item, how it was told, and whether it is complete.
    calls: Vec<Call>,
    usage: Value,
    stop: Option<String>,
}

#[derive(Default)]
struct Call {
    told: bool,
    done: bool,
}

impl Default for Reading {
    fn default() -> Self {
        let mut message = Map::new();
        message.insert("role".into(), json!("assistant"));
        message.insert("content".into(), json!(""));
        Self { id: format!("chat_{}", number()), message, calls: vec![], usage: Value::Null, stop: None }
    }
}

/// These come in pieces. Everything else comes whole, some of it again and again.
const GROWING: [&str; 9] = ["content", "reasoning_content", "reasoning", "refusal", "arguments", "text", "summary", "data", "thinking"];

/// Put a piece to what is there already.
fn grow(whole: &mut Value, piece: &Value, name: &str) {
    match (whole, piece) {
        (_, Value::Null) => {}
        (Value::String(a), Value::String(b)) => {
            if GROWING.contains(&name) {
                a.push_str(b);
            } else if !b.is_empty() {
                *a = b.clone();
            }
        }
        (Value::Object(a), Value::Object(b)) => {
            for (k, v) in b {
                match a.get_mut(k) {
                    Some(old) => grow(old, v, k),
                    None if v.is_null() => {}
                    None => drop(a.insert(k.clone(), v.clone())),
                }
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            for v in b {
                // a piece of what is there says so by its number and its kind
                let same = |o: &&mut Value| v["index"].is_u64() && o["index"] == v["index"] && o["type"] == v["type"];
                match a.iter_mut().find(same) {
                    Some(old) => grow(old, v, ""),
                    None => a.push(v.clone()),
                }
            }
        }
        (a, b) => *a = b.clone(),
    }
}

impl Reading {
    fn item(&self, n: usize) -> String {
        format!("{}_{n}", self.id)
    }

    fn made(&self) -> &[Value] {
        self.message.get("tool_calls").and_then(Value::as_array).map_or(&[], Vec::as_slice)
    }

    /// Which call this is a piece of. None: a new one.
    fn whose(&self, piece: &Value) -> Option<usize> {
        let all = self.made();
        let id = piece["id"].as_str().filter(|i| !i.is_empty());
        let n = match piece["index"].as_u64() {
            Some(i) => all.iter().rposition(|c| c["index"] == i)?,
            None => match id {
                Some(id) => return all.iter().position(|c| c["id"] == id),
                None => all.len().checked_sub(1)?,
            },
        };
        // some give every call the same number
        let whole = |a: &Value| a.as_str().is_some_and(|a| serde_json::from_str::<Value>(a).is_ok_and(|v| v.is_object()));
        let another = id.is_some_and(|id| all[n]["id"] != id) && piece["function"]["name"].as_str().is_some_and(|n| !n.is_empty()) && whole(&all[n]["function"]["arguments"]);
        (!another).then_some(n)
    }

    fn call(&mut self, piece: &Value) -> Vec<Value> {
        let mut piece = piece.clone();
        // some give the arguments as they are and not written down
        if piece["function"]["arguments"].is_object() {
            piece["function"]["arguments"] = json!(piece["function"]["arguments"].to_string());
        }
        let (whose, mut out) = (self.whose(&piece), vec![]);
        let all = self.message.entry("tool_calls").or_insert_with(|| json!([])).as_array_mut().expect("a list of ours");
        let n = match whose {
            Some(n) => {
                grow(&mut all[n], &piece, "");
                n
            }
            None => {
                all.push(piece.clone());
                self.calls.push(Call::default());
                all.len() - 1
            }
        };
        if all[n]["id"].as_str().is_none_or(str::is_empty) {
            all[n]["id"] = json!(format!("call_{}_{n}", self.id));
        }
        // the ones before it are complete
        for i in 0..n {
            out.extend(self.finish(i));
        }
        let (c, item) = (self.made()[n].clone(), self.item(n));
        let Some(name) = c["function"]["name"].as_str().filter(|n| !n.is_empty()) else { return out };
        let args = if self.calls[n].told {
            piece["function"]["arguments"].as_str().unwrap_or("")
        } else {
            self.calls[n].told = true;
            out.push(begun(&item, c["id"].as_str().unwrap_or(""), name));
            c["function"]["arguments"].as_str().unwrap_or("")
        };
        if !args.is_empty() {
            out.push(more(&item, args));
        }
        out
    }

    /// All of this call is there.
    fn finish(&mut self, n: usize) -> Option<Value> {
        if !self.calls[n].told || std::mem::replace(&mut self.calls[n].done, true) {
            return None;
        }
        Some(done(&self.item(n), arguments(&self.made()[n])))
    }

    pub fn take(&mut self, v: &Value) -> Vec<Value> {
        let choice = &v["choices"][0];
        if let Some(u) = [&v["usage"], &choice["usage"]].into_iter().find(|u| u.is_object()) {
            self.usage = usage(u);
        }
        let mut out = vec![];
        for (k, piece) in choice["delta"].as_object().into_iter().flatten() {
            if k == "tool_calls" {
                piece.as_array().into_iter().flatten().for_each(|p| out.extend(self.call(p)));
                continue;
            }
            if let Some(t) = piece.as_str().filter(|t| !t.is_empty() && matches!(k.as_str(), "reasoning_content" | "reasoning")) {
                out.push(json!({"type": "response.reasoning_text.delta", "delta": t}));
            }
            match self.message.get_mut(k) {
                Some(old) => grow(old, piece, k),
                None if piece.is_null() => {}
                None => drop(self.message.insert(k.clone(), piece.clone())),
            }
        }
        if let Some(s) = choice["finish_reason"].as_str().filter(|s| !s.is_empty()) {
            self.stop = Some(s.into());
            for n in 0..self.calls.len() {
                out.extend(self.finish(n));
            }
        }
        // how many tokens it took comes after that, so it is not the end yet
        if out.is_empty() { super::alive() } else { out }
    }

    pub fn at_once(&mut self, v: &Value) -> Vec<Value> {
        let mut v = v.clone();
        let Some(choice) = v["choices"].get_mut(0).filter(|c| c["message"].is_object()) else { return vec![json!({"type": "error", "message": "回答的不是 API"})] };
        choice["delta"] = choice["message"].take();
        for (i, c) in choice["delta"]["tool_calls"].as_array_mut().into_iter().flatten().enumerate() {
            c["index"] = json!(i);
        }
        let mut out: Vec<Value> = self.take(&v).into_iter().filter(|e| e["type"] != "alive").collect();
        out.extend(self.end());
        out
    }

    pub fn end(&mut self) -> Vec<Value> {
        let mut out: Vec<Value> = (0..self.calls.len()).filter_map(|n| self.finish(n)).collect();
        let whole = self.made().iter().all(|c| object(arguments(c)).get("INVALID_JSON").is_none());
        let bad = match self.stop.as_deref() {
            Some("stop" | "tool_calls" | "function_call" | "end_turn" | "eos") => None,
            Some(s @ ("length" | "max_tokens")) => Some(("response.incomplete", s.to_string())),
            Some(s) => Some(("response.failed", s.to_string())),
            // some never say why they have ended
            None if whole && !self.calls.is_empty() => None,
            None => return vec![super::cut_off()],
        };
        let calls = self.made().iter().map(|c| (c["function"]["name"].as_str().unwrap_or("").into(), c["id"].as_str().unwrap_or("").into(), arguments(c).into())).collect();
        let text = self.message["content"].as_str().unwrap_or("").to_string();
        let mut kept = std::mem::take(&mut self.message);
        for c in kept.get_mut("tool_calls").and_then(Value::as_array_mut).into_iter().flatten() {
            c.as_object_mut().map(|c| c.remove("index"));
            c["type"] = json!("function");
            // broken ones would be turned down with the next question
            c["function"]["arguments"] = json!(match arguments(c) {
                a if object(a).get("INVALID_JSON").is_none() => a.to_string(),
                a => object(a).to_string(),
            });
        }
        let end = End { id: self.id.clone(), calls, text, kept: vec![Value::Object(kept)], usage: self.usage.take(), bad };
        out.extend(end.told());
        out
    }
}

fn arguments(call: &Value) -> &str {
    call["function"]["arguments"].as_str().filter(|a| !a.trim().is_empty()).unwrap_or("{}")
}

/// `cost`: what it has cost in USD, which OpenRouter tells.
fn usage(u: &Value) -> Value {
    let n = |v: &Value| v.as_u64();
    let (p, c) = (&u["prompt_tokens_details"], &u["completion_tokens_details"]);
    let cached = [&p["cached_tokens"], &u["prompt_cache_hit_tokens"], &u["cached_tokens"]].into_iter().find_map(n).unwrap_or(0);
    let mut out = json!({"input_tokens": n(&u["prompt_tokens"]).unwrap_or(0), "input_tokens_details": {"cached_tokens": cached, "cache_write_tokens": n(&p["cache_write_tokens"]).unwrap_or(0)},
        "output_tokens": n(&u["completion_tokens"]).unwrap_or(0), "output_tokens_details": {"reasoning_tokens": n(&c["reasoning_tokens"]).unwrap_or(0)}});
    if u["cost"].is_number() {
        out["cost"] = u["cost"].clone();
    }
    out
}
