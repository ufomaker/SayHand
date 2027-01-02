//! Transcription by a service nobody here knows. The user enters an address, a key and a model; how this service wants to be told what was said
//! is found out by trying, with a sentence that Windows reads aloud, so that it is known what has to come back.
//!
//! There are six ways. A form with the recording in it is by far the most common one (OpenAI, Groq, SiliconFlow, whisper on this computer).
//! Some have their model for speech answer in a chat, which is also how any model that can listen may be used. One writes the recording into a
//! question of its own (Qwen on the Token Plan). And two let the sound come while it is still being said.
use crate::audio::{self, RATE};
use crate::auth::Auth;
use crate::config::Lang;
use crate::key::Safe;
pub use crate::offers::for_speech as offers;
use crate::offers::{alike, models};
use crate::probe::{Refusal, keep_in, kept_in, meaning, seconds};
use crate::transcriber::{self, wav};
use crate::ui::t;
use crate::wire::{self, BadAddress, Talk};
use anyhow::{Context, Result};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures_util::{SinkExt, StreamExt};
use reqwest::header::HeaderValue;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::{self, Message, client::IntoClientRequest, handshake::client::Request};

/// Every model for speech works with this one inside, and some take nothing else.
pub const PLAIN_RATE: u32 = 16000;
const PATIENCE: Duration = Duration::from_secs(20);
/// Sound is sent in pieces of this length where it is sent bit by bit.
pub const BIT: usize = PLAIN_RATE as usize / 5;

/// How a service is told what was said.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// A form with the recording as a file.
    Form,
    /// A message with nothing but the recording in it, to a model that does nothing else (Alibaba).
    Message,
    /// A model that can listen is asked to write it down.
    Asked,
    /// Over an open line, as OpenAI has it.
    Line,
    /// Over an open line, as Alibaba has it.
    AliLine,
    /// The recording in a question of its own, as Qwen on the Token Plan has it.
    QwenNative,
}

/// What was found out about the service.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Heard {
    pub address: String,
    pub way: Way,
    /// From the end of the sentence to its words.
    pub ms: u64,
}

impl Heard {
    /// The line, if the sound goes over one.
    pub fn open(&self, model: &str) -> Option<Open> {
        matches!(self.way, Way::Line | Way::AliLine).then(|| Open { way: self.way, address: self.address.clone(), model: model.trim().into() })
    }

    /// What came of it, for whoever has asked for it.
    pub fn text(&self) -> String {
        let s = seconds(self.ms);
        match self.way {
            Way::Line | Way::AliLine => t(format!("可以用，边说边出字，说完再等约 {s} 秒"), format!("It works while you speak, and is done {s} s after")),
            _ => t(format!("可以用，说完约 {s} 秒出字"), format!("It works, the words come {s} s after you finish")),
        }
    }
}

const HEARS: &str = "hear";

/// Keep how to work with the service the user has entered.
pub fn keep(heard: &Heard, url: &str, model: &str) -> Result<()> {
    keep_in(Safe::usual().context("找不到用户文件夹")?.folder(), HEARS, url, model, heard)
}

pub fn kept(url: &str, model: &str) -> Option<Heard> {
    kept_in(Safe::usual()?.folder(), HEARS, url, model)
}

// ---- where ----

const FORM: &str = "audio/transcriptions";
const CHAT: &str = "chat/completions";
const LINE: &str = "realtime";
/// Qwen on the Token Plan: only this host together with this model goes to its own place.
const QWEN_HOST: &str = "token-plan.maas.qianwenaiapi.com";
const QWEN_ASR: &str = "qwen-audio-3.0-asr-flash";
const QWEN_GENERATION: &str = "api/v1/services/aigc/multimodal-generation/generation";

/// Where a service may have to be asked, and how, the likeliest first.
fn places(written: &str, model: &str) -> Result<Vec<(Way, String)>, BadAddress> {
    let written = written.trim();
    // the rules are the same for a line
    let line = written.strip_prefix("wss://").map(|r| format!("https://{r}")).or(written.strip_prefix("ws://").map(|r| format!("http://{r}")));
    let plain = line.as_deref().unwrap_or(written);
    let full = plain.split(['?', '#']).next().unwrap_or(plain).trim_end_matches('/');
    let said = [FORM, "tools/asr", LINE].into_iter().find(|p| full.ends_with(&format!("/{p}")));
    let chat = full.ends_with(CHAT);
    let bare = said.map_or(plain, |p| full.trim_end_matches(p));
    let (base, _) = wire::base(bare)?;
    let host = base.host_str().unwrap_or("").to_string();
    // Qwen on the Token Plan has a place of its own; only this model goes there, and nothing else is tried
    if host.eq_ignore_ascii_case(QWEN_HOST) && model.trim().eq_ignore_ascii_case(QWEN_ASR) {
        return Ok(vec![(Way::QwenNative, format!("{}/{QWEN_GENERATION}", base.origin().ascii_serialization()))]);
    }
    let ali = host.ends_with("aliyuncs.com");
    let roots = wire::roots(&base);
    let under = |way: Way, path: &str| roots.iter().map(|r| (way, wire::under(r, path))).collect::<Vec<_>>();
    let mut open = if ali {
        // it lies beside the usual address, not below it
        vec![(Way::AliLine, format!("{}/api-ws/v1/{LINE}", base.origin().ascii_serialization()))]
    } else {
        under(Way::Line, LINE)
    };
    for (_, a) in &mut open {
        *a = a.replacen("http", "ws", 1);
    }
    let messages = if ali { [Way::Message, Way::Asked] } else { [Way::Asked, Way::Message] };
    let messages = messages.into_iter().flat_map(|w| under(w, CHAT));
    Ok(match said {
        Some(LINE) => open,
        None if line.is_some() => open,
        Some(p) => vec![(Way::Form, wire::under(&base, p))],
        None if chat => messages.collect(),
        None => {
            // DeepSeek has its form in a place of its own
            let own = if host == "api.deepseek.com" { Some((Way::Form, format!("{}/v1/tools/asr", base.origin().ascii_serialization()))) } else { None };
            let forms: Vec<_> = own.into_iter().chain(under(Way::Form, FORM)).collect();
            let low = model.to_lowercase();
            if ["realtime", "streaming", "live"].iter().any(|w| low.contains(w)) {
                open.into_iter().chain(forms).chain(messages).collect()
            } else if ali {
                messages.chain(forms).chain(open).collect()
            } else {
                forms.into_iter().chain(messages).chain(open).collect()
            }
        }
    })
}

// ---- a whole recording ----

const WRITE_DOWN: &str = "把这段录音里说的话逐字写下来。只写说了什么，不翻译，不回答，不加别的。一句话都没有，就什么也不写。";

/// Status and body of what came back.
pub type Came = (reqwest::StatusCode, String);

/// Ask once. `sound` is as it comes from the microphone. `languages`: what is likely to be spoken; empty: zh and en.
pub async fn ask(http: &reqwest::Client, way: Way, address: &str, model: &str, auth: Option<&HeaderValue>, languages: &[String], sound: &[i16]) -> Result<Came> {
    let file = wav(&audio::at_rate(sound, PLAIN_RATE), PLAIN_RATE);
    // every recording stands for itself
    let mut r = http.post(address).headers(Talk::begin().papers(address));
    if let Some(a) = auth {
        r = r.header("Authorization", a);
    }
    let r = match way {
        Way::Form => r.header("Content-Type", transcriber::FORM).body(transcriber::form(&[("model", model)], &file)),
        Way::Message => {
            let data = format!("data:audio/wav;base64,{}", BASE64.encode(file));
            r.json(&json!({"model": model, "stream": false, "messages": [{"role": "user", "content": [{"type": "input_audio", "input_audio": {"data": data}}]}]}))
        }
        Way::Asked => {
            let sound = json!({"type": "input_audio", "input_audio": {"data": BASE64.encode(file), "format": "wav"}});
            r.json(&json!({"model": model, "stream": false, "messages": [{"role": "user", "content": [{"type": "text", "text": WRITE_DOWN}, sound]}]}))
        }
        Way::QwenNative => {
            let data = format!("data:audio/wav;base64,{}", BASE64.encode(file));
            let mut hints: Vec<&str> = languages.iter().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
            if hints.is_empty() {
                hints = vec!["zh", "en"];
            }
            r.json(&json!({"model": model, "input": {"messages": [{"role": "user", "content": [{"type": "input_audio", "input_audio": {"data": data}}]}]}, "parameters": {"format": "wav", "sample_rate": PLAIN_RATE, "language_hints": hints}}))
        }
        Way::Line | Way::AliLine => anyhow::bail!("a line is no question"),
    };
    let r = r.send().await?;
    Ok((r.status(), r.text().await?))
}

/// The words in an answer, whichever way it was asked for.
pub fn words(answer: &Value) -> Option<String> {
    let content = &answer["choices"][0]["message"]["content"];
    let parts = || Some(content.as_array()?.iter().filter_map(|p| p["text"].as_str()).collect::<String>());
    // Qwen on the Token Plan puts the words in output.text, and at the top level too
    let native = answer["output"]["text"].as_str().map(str::trim).filter(|s| !s.is_empty());
    let text = native.or(answer["text"].as_str()).or(content.as_str()).map(String::from).or_else(parts).or_else(|| answer["result"]["text"].as_str().map(String::from));
    // whoever has heard nothing may say so without a text
    let empty = || answer["choices"][0]["message"].is_object().then(String::new);
    Some(crate::wire::without_thoughts(&text.or_else(empty)?).trim().into())
}

// ---- an open line ----

/// One that takes the sound bit by bit.
#[derive(Clone, Debug)]
pub struct Open {
    pub way: Way,
    pub address: String,
    pub model: String,
}

/// What an event over the line is about.
#[derive(Debug, PartialEq)]
pub enum Told {
    /// All the words up to here.
    SoFar(String),
    /// The last ones came. This is the whole sentence.
    All(String),
    /// The sentence is this one from now on.
    Item(String),
    Failed(String),
    Nothing,
}

impl Open {
    /// The sound has to have so many samples a second.
    pub fn rate(&self) -> u32 {
        if self.way == Way::AliLine { PLAIN_RATE } else { RATE }
    }

    /// One sentence is all that a line is good for there: it takes no more than a minute of sound.
    pub fn once(&self) -> bool {
        self.way == Way::AliLine
    }

    pub fn request(&self, auth: Option<&HeaderValue>) -> Result<Request> {
        let more = if self.way == Way::AliLine { format!("model={}", self.model.trim()) } else { "intent=transcription".into() };
        let mut r = format!("{}?{more}", self.address).into_client_request()?;
        r.headers_mut().extend(Talk::begin().papers(&self.address));
        if let Some(a) = auth {
            r.headers_mut().insert("Authorization", a.clone());
        }
        if self.way == Way::AliLine {
            r.headers_mut().insert("OpenAI-Beta", HeaderValue::from_static("realtime=v1"));
        }
        Ok(r)
    }

    /// The first thing that is said over it. `more`: what else the model is to know.
    pub fn opening(&self, more: Value) -> Value {
        if self.way == Way::AliLine {
            return json!({"type": "session.update", "session": {"modalities": ["text"], "input_audio_format": "pcm", "sample_rate": self.rate(), "turn_detection": null}});
        }
        let mut writes = json!({"model": self.model});
        writes.as_object_mut().expect("object").extend(more.as_object().cloned().unwrap_or_default());
        let input = json!({"format": {"type": "audio/pcm", "rate": self.rate()}, "transcription": writes, "turn_detection": null});
        json!({"type": "session.update", "session": {"type": "transcription", "audio": {"input": input}}})
    }

    /// A piece of sound, as it goes over the line.
    pub fn sound(&self, sound: &[i16]) -> Value {
        let bytes: Vec<u8> = sound.iter().flat_map(|s| s.to_le_bytes()).collect();
        json!({"type": "input_audio_buffer.append", "audio": BASE64.encode(bytes)})
    }

    /// `words`: those of the sentence so far.
    pub fn told(&self, e: &Value, words: &mut String) -> Told {
        let s = |k: &str| e[k].as_str().unwrap_or("");
        match s("type") {
            "conversation.item.input_audio_transcription.delta" => {
                *words += s("delta");
                Told::SoFar(words.trim_start().into())
            }
            // what is certain, and what may still become something else
            "conversation.item.input_audio_transcription.text" => {
                *words = format!("{}{}", s("text"), s("stash"));
                Told::SoFar(words.trim_start().into())
            }
            "input_audio_buffer.committed" => Told::Item(s("item_id").into()),
            "conversation.item.input_audio_transcription.completed" => Told::All(s("transcript").trim().into()),
            "conversation.item.input_audio_transcription.failed" | "error" => {
                let e = &e["error"];
                Told::Failed(e["message"].as_str().map_or_else(|| e.to_string(), String::from))
            }
            _ => Told::Nothing,
        }
    }

    /// A whole sentence at once: the words, and how long they took from its end.
    async fn say(&self, auth: Option<&HeaderValue>, sound: &[i16]) -> Result<(String, u64), Refusal> {
        let broken = |e: tungstenite::Error| Refusal::Other(format!("{e:#}"));
        let request = self.request(auth).map_err(|e| Refusal::Other(format!("{e:#}")))?;
        let (mut ws, _) = crate::proxy::connect(request).await.map_err(|e| match e {
            tungstenite::Error::Http(r) => {
                let text = r.body().as_deref().map(String::from_utf8_lossy).unwrap_or_default();
                meaning(r.status().as_u16(), &text).unwrap_or(Refusal::NotAnApi)
            }
            tungstenite::Error::Io(_) => Refusal::Unreachable,
            _ => Refusal::NotAnApi,
        })?;
        let say = |v: Value| Message::text(v.to_string());
        ws.send(say(self.opening(json!({})))).await.map_err(broken)?;
        for bit in audio::at_rate(sound, self.rate()).chunks(BIT) {
            ws.send(say(self.sound(bit))).await.map_err(broken)?;
        }
        ws.send(say(json!({"type": "input_audio_buffer.commit"}))).await.map_err(broken)?;
        let (t0, mut words) = (Instant::now(), String::new());
        while let Some(m) = ws.next().await {
            let v = match m.map_err(broken)? {
                Message::Text(t) => serde_json::from_str(&t).unwrap_or(Value::Null),
                Message::Close(c) => {
                    let why = c.map(|c| c.reason.to_string()).unwrap_or_default();
                    return Err(meaning(400, &why).unwrap_or(Refusal::Other(why)));
                }
                _ => continue,
            };
            match self.told(&v, &mut words) {
                Told::All(text) => return Ok((text, t0.elapsed().as_millis() as u64)),
                Told::Failed(e) => return Err(meaning(400, &e).unwrap_or(Refusal::Other(e))),
                _ => {}
            }
        }
        Err(Refusal::NotAnApi)
    }
}

// ---- trying ----

/// A sentence that is known, and that everybody understands.
#[derive(Clone)]
struct Sentence {
    sound: Vec<i16>,
    /// Empty: it is no sentence, only a noise.
    text: &'static str,
}

const SENTENCES: [(Lang, &str, &str); 2] = [(Lang::Zh, "zh", "请帮我打开记事本"), (Lang::En, "en", "Please open the notepad")];

/// Read aloud by Windows, in the language of the user if there is a voice for it.
fn sentence(lang: Lang) -> Sentence {
    let mut all = SENTENCES;
    all.sort_by_key(|s| s.0 != lang);
    let read = all.into_iter().find_map(|(_, voice, text)| {
        let sound = spoken(voice, text).ok()?;
        transcriber::speaks(&sound).then_some(Sentence { sound, text })
    });
    read.unwrap_or_else(|| Sentence { sound: (0..RATE).map(|i| ((i as f64 * 0.05).sin() * 6000.0) as i16).collect(), text: "" })
}

#[cfg(windows)]
fn spoken(voice: &str, text: &str) -> Result<Vec<i16>> {
    use windows::Media::SpeechSynthesis::SpeechSynthesizer;
    use windows::Storage::Streams::DataReader;
    let reader = SpeechSynthesizer::new()?;
    let voices = SpeechSynthesizer::AllVoices()?;
    let fits = |i: &u32| voices.GetAt(*i).and_then(|v| v.Language()).is_ok_and(|l| l.to_string_lossy().starts_with(voice));
    let i = (0..voices.Size()?).find(fits).context("no voice")?;
    reader.SetVoice(&voices.GetAt(i)?)?;
    let stream = reader.SynthesizeTextToStreamAsync(&text.into())?.join()?;
    let n = u32::try_from(stream.Size()?)?;
    let data = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    data.LoadAsync(n)?.join()?;
    let mut bytes = vec![0; n as usize];
    data.ReadBytes(&mut bytes)?;
    Ok(audio::wav_chunks(&bytes)?.concat())
}

#[cfg(not(windows))]
#[allow(dead_code)]
fn spoken(_voice: &str, _text: &str) -> Result<Vec<i16>> {
    anyhow::bail!("SpeechSynthesizer test helper is Windows-only")
}

/// At least half of what was said came back, in this order. Some write other characters for the same words.
fn same(said: &str, written: &str) -> bool {
    let bare = |s: &str| s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect::<Vec<_>>();
    let (a, b) = (bare(said), bare(written));
    let mut row = vec![0; b.len() + 1];
    for x in &a {
        let mut before = 0;
        for (j, y) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if x == y { before + 1 } else { above.max(row[j]) };
            before = above;
        }
    }
    row[b.len()] * 2 >= a.len()
}

/// Whether this service can write down what is said, and how it wants to be asked. Nothing goes on after this future is dropped.
pub async fn probe(http: &reqwest::Client, written: &str, model: &str, auth: Option<&Auth>) -> Result<Heard, Refusal> {
    let lang = t(Lang::Zh, Lang::En);
    let s = tokio::task::spawn_blocking(move || sentence(lang)).await.map_err(|e| Refusal::Other(e.to_string()))?;
    tried(http, written, model, auth, &s).await
}

async fn tried(http: &reqwest::Client, written: &str, model: &str, auth: Option<&Auth>, s: &Sentence) -> Result<Heard, Refusal> {
    let model = model.trim();
    let header = match auth {
        Some(a) => a.header().await.ok(),
        None => None,
    };
    let redact = |r: Refusal| match (r, auth) {
        (Refusal::Other(e), Some(a)) => Refusal::Other(a.redact(&e)),
        (Refusal::Key(e), Some(a)) => Refusal::Key(a.redact(&e)),
        (r, _) => r,
    };
    let mut worst = Refusal::NotAnApi;
    for (way, address) in places(written, model).map_err(Refusal::Address)? {
        let went = tokio::time::timeout(PATIENCE, one(http, way, &address, model, header.as_ref(), &[], &s.sound)).await;
        let r = match went.unwrap_or_else(|_| Err(Refusal::Other(t("回答超时", "the answer took too long").into()))) {
            Ok((text, ms)) if s.text.is_empty() || same(s.text, &text) => return Ok(Heard { address, way, ms }),
            Ok(_) => Refusal::Deaf,
            Err(r) => redact(r),
        };
        if matches!(r, Refusal::Unreachable | Refusal::Money) {
            return Err(r);
        }
        if r.weight() > worst.weight() {
            worst = r;
        }
    }
    if worst == Refusal::NoModel(vec![]) {
        let all = models(http, written, auth).await;
        // it is there, only that it does something else
        worst = if all.iter().any(|m| m == model) { Refusal::Deaf } else { Refusal::NoModel(alike(model, &all)) };
    }
    Err(worst)
}

/// The words, and how long they took.
async fn one(http: &reqwest::Client, way: Way, address: &str, model: &str, auth: Option<&HeaderValue>, languages: &[String], sound: &[i16]) -> Result<(String, u64), Refusal> {
    if matches!(way, Way::Line | Way::AliLine) {
        return Open { way, address: address.into(), model: model.into() }.say(auth, sound).await;
    }
    let t0 = Instant::now();
    let mut again = true;
    loop {
        let (status, text) = match ask(http, way, address, model, auth, languages, sound).await {
            Ok(r) => r,
            Err(e) if e.downcast_ref::<reqwest::Error>().is_some_and(|e| e.is_connect()) => return Err(Refusal::Unreachable),
            Err(e) => return Err(Refusal::Other(format!("{e:#}"))),
        };
        if status.is_success() {
            let words = serde_json::from_str(&text).ok().as_ref().and_then(words).ok_or(Refusal::NotAnApi)?;
            return Ok((words, t0.elapsed().as_millis() as u64));
        }
        match meaning(status.as_u16(), &text).unwrap_or(Refusal::Other(text)) {
            Refusal::Busy if std::mem::take(&mut again) => tokio::time::sleep(Duration::from_secs(2)).await,
            r => return Err(r),
        }
    }
}

#[cfg(test)]
#[path = "hearing_tests.rs"]
mod tests;
