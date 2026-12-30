//! Anthropic's language, Messages: Claude itself, and the addresses others offer for programs that are made for Claude.
use super::{End, Extra, LONGEST, Manner, New, Part, alive, begun, done, more, number, object};
use serde_json::{Map, Value, json};

pub fn head(b: &Value, m: &Manner) -> Value {
    let mut out = json!({"model": b["model"], "max_tokens": LONGEST});
    if b["stream"] == true {
        out["stream"] = json!(true);
    }
    let kept = m.with(Extra::Cache);
    if let Some(s) = b["instructions"].as_str().filter(|s| !s.is_empty()) {
        // up to here it is the same in every conversation, and the functions come before it
        out["system"] = if kept { json!([{"type": "text", "text": s, "cache_control": {"type": "ephemeral"}}]) } else { json!(s) };
    }
    if let Some(tools) = b["tools"].as_array().filter(|t| !t.is_empty()) {
        let one = |t: &Value| {
            let mut t = json!({"name": t["name"], "description": t["description"], "input_schema": t["parameters"]});
            if m.with(Extra::Eager) {
                t["eager_input_streaming"] = json!(true);
            }
            t
        };
        out["tools"] = tools.iter().map(one).collect();
        let forced = b["tool_choice"] == "required" && m.with(Extra::Forced);
        let one_only = b["parallel_tool_calls"] == false && m.with(Extra::Several);
        if forced || one_only {
            out["tool_choice"] = json!({"type": if forced { "any" } else { "auto" }});
        }
        if one_only {
            out["tool_choice"]["disable_parallel_tool_use"] = json!(true);
        }
        // a question with functions belongs to a conversation, and the next one will begin with the same words
        if kept {
            out["cache_control"] = json!({"type": "ephemeral"});
        }
    }
    out
}

/// All of it is one message: first what became of the calls, then everything else.
pub fn said(input: &Value) -> Vec<Value> {
    let New { results, parts } = New::of(input);
    let mut content: Vec<Value> = results.iter().map(|(id, what)| json!({"type": "tool_result", "tool_use_id": id, "content": what})).collect();
    content.extend(parts.iter().filter_map(|p| match p {
        Part::Text(t) => Some(json!({"type": "text", "text": t})),
        Part::Picture(url) => {
            let (kind, data) = url.strip_prefix("data:")?.split_once(";base64,")?;
            Some(json!({"type": "image", "source": {"type": "base64", "media_type": kind, "data": data}}))
        }
    }));
    if content.is_empty() { vec![] } else { vec![json!({"role": "user", "content": content})] }
}

pub struct Reading {
    id: String,
    usage: Map<String, Value>,
    /// Number, the block as it has to go back, and the arguments as they were written.
    blocks: Vec<(u64, Value, String)>,
    stop: Value,
}

impl Default for Reading {
    fn default() -> Self {
        Self { id: format!("msg_{}", number()), usage: Map::new(), blocks: vec![], stop: Value::Null }
    }
}

impl Reading {
    fn item(&self, n: u64) -> String {
        format!("{}_{n}", self.id)
    }

    pub fn take(&mut self, e: &Value) -> Vec<Value> {
        let index = e["index"].as_u64().unwrap_or(0);
        let item = self.item(index);
        match e["type"].as_str().unwrap_or("") {
            "message_start" => self.count(&e["message"]["usage"]),
            "content_block_start" => {
                let b = &e["content_block"];
                self.blocks.push((index, b.clone(), String::new()));
                if b["type"] == "tool_use" {
                    return vec![begun(&item, b["id"].as_str().unwrap_or(""), b["name"].as_str().unwrap_or(""))];
                }
            }
            "content_block_delta" => {
                let Some((_, block, args)) = self.blocks.iter_mut().find(|b| b.0 == index) else { return alive() };
                let d = &e["delta"];
                let mut add = |k: &str| {
                    let t = d[k].as_str().unwrap_or("");
                    block[k] = json!(format!("{}{t}", block[k].as_str().unwrap_or("")));
                    t.to_string()
                };
                match d["type"].as_str().unwrap_or("") {
                    "input_json_delta" => {
                        let t = d["partial_json"].as_str().unwrap_or("");
                        *args += t;
                        return vec![more(&item, t)];
                    }
                    "text_delta" => drop(add("text")),
                    "signature_delta" => drop(add("signature")),
                    "thinking_delta" => return vec![json!({"type": "response.reasoning_text.delta", "delta": add("thinking")})],
                    _ => {}
                }
            }
            "content_block_stop" => {
                let Some((_, block, args)) = self.blocks.iter_mut().find(|b| b.0 == index && b.1["type"] == "tool_use") else { return alive() };
                if args.trim().is_empty() {
                    *args = if block["input"].is_object() { block["input"].to_string() } else { "{}".into() };
                }
                block["input"] = object(args);
                return vec![done(&item, args)];
            }
            "message_delta" => {
                self.stop = e["delta"].clone();
                self.count(&e["usage"]);
            }
            "message_stop" => return self.end(),
            _ => {}
        }
        alive()
    }

    /// The numbers are those since the beginning, and the later ones count.
    fn count(&mut self, u: &Value) {
        self.usage.extend(u.as_object().into_iter().flatten().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k.clone(), v.clone())));
    }

    pub fn at_once(&mut self, v: &Value) -> Vec<Value> {
        let Some(content) = v["content"].as_array() else { return vec![json!({"type": "error", "message": "回答的不是 API"})] };
        self.count(&v["usage"]);
        self.stop = json!({"stop_reason": v["stop_reason"]});
        let mut out = vec![];
        for (i, b) in content.iter().enumerate() {
            out.extend(self.take(&json!({"type": "content_block_start", "index": i, "content_block": b})));
            out.extend(self.take(&json!({"type": "content_block_stop", "index": i})));
        }
        out.retain(|e| e["type"] != "alive");
        out.extend(self.end());
        out
    }

    fn end(&mut self) -> Vec<Value> {
        let bad = match self.stop["stop_reason"].as_str().unwrap_or("") {
            s @ ("max_tokens" | "model_context_window_exceeded") => Some(("response.incomplete", s.to_string())),
            s @ ("refusal" | "error") => Some(("response.failed", s.to_string())),
            _ => None,
        };
        let blocks = std::mem::take(&mut self.blocks);
        let calls = blocks.iter().filter(|b| b.1["type"] == "tool_use").map(|(_, b, args)| (b["name"].as_str().unwrap_or("").into(), b["id"].as_str().unwrap_or("").into(), args.clone())).collect();
        let text = blocks.iter().filter(|b| b.1["type"] == "text").filter_map(|b| b.1["text"].as_str()).map(str::trim).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n");
        // word for word, with the signs on its thoughts; only an empty text is turned down
        let content: Vec<Value> = blocks.into_iter().map(|b| b.1).filter(|b| b["type"] != "text" || b["text"].as_str().is_some_and(|t| !t.trim().is_empty())).collect();
        let kept = if content.is_empty() { vec![] } else { vec![json!({"role": "assistant", "content": content})] };
        End { id: self.id.clone(), calls, text, kept, usage: usage(&std::mem::take(&mut self.usage)), bad }.told()
    }
}

fn usage(u: &Map<String, Value>) -> Value {
    let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
    let (read, written) = (n("cache_read_input_tokens"), n("cache_creation_input_tokens"));
    let thought = u.get("output_tokens_details").and_then(|d| d["thinking_tokens"].as_u64()).unwrap_or(0);
    json!({"input_tokens": n("input_tokens") + read + written, "input_tokens_details": {"cached_tokens": read, "cache_write_tokens": written},
        "output_tokens": n("output_tokens"), "output_tokens_details": {"reasoning_tokens": thought}})
}
