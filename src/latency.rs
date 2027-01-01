//! How long the two models take at the moment, for a user who wants to know: whoever is at work from a question to its answer, and whoever
//! writes down what is said from a voice to its letters. Both are asked in the same way as at work, and only when the user says so.
use crate::agent::{Ears, ListenEv};
use crate::config::{Api, Config};
use crate::conversation::Line;
use crate::ledger::Ledger;
use crate::log::Log;
use crate::prompts::Case;
use crate::trouble::Trouble;
use crate::ui::t;
use crate::vision::{Vision, client};
use crate::voice::{Cut, Gate};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

/// An answer that is not there by then is of no use to anybody.
const ANSWER: Duration = Duration::from_secs(60);
/// The microphone is open by then, and whoever listens is there.
const READY: Duration = Duration::from_secs(12);
/// Nobody says anything any more.
const NOBODY: Duration = Duration::from_secs(8);
/// Longer than anybody speaks without a pause.
const SPEAKING: Duration = Duration::from_secs(30);
/// So long after a voice its words are there, or they never come.
const WORDS: Duration = Duration::from_secs(10);
/// Whoever writes at the pauses takes this for one. It is as short as it can be, for how long the user wants to be waited for is no matter here.
const PAUSE: Duration = Duration::from_millis(200);

/// How long whoever is at work takes to answer a short question without a picture, in seconds.
pub async fn work(cfg: &Config) -> Result<Value, String> {
    tokio::time::timeout(ANSWER, there_and_back(cfg)).await.unwrap_or_else(|_| bail!("请求超时")).map_err(|e| why(&e, cfg.provider.api))
}

async fn there_and_back(cfg: &Config) -> Result<Value> {
    let http = client()?;
    let auth = crate::authorize(cfg).await?;
    let service = crate::own_service(cfg, &auth, &http).await?;
    let ledger = ledger(cfg)?.on_plan(auth.plan().is_some());
    let hold = ledger.hold(&cfg.provider.model, &cfg.provider.tier, 0).with_context(|| Trouble::Budget.text())?;
    let line = service.map(|s| Line::telling_all(cfg.provider.clone(), auth.clone(), Log::none(), http.clone()).at_service(Some(s)));
    let v = Vision { http, auth, provider: cfg.provider.clone(), quality: cfg.screen.jpeg_quality, prompts: Default::default(), case: Case::default(), line };
    let took = v.there_and_back(hold).await.map_err(|e| anyhow!(v.auth.redact(&format!("{e:#}"))))?;
    Ok(json!({"total": seconds(took)}))
}

/// How long it takes until the first letters of what is said are there, counted from the beginning of the voice, and until all of them are,
/// counted from its end. Whoever writes only at the pauses has no first letters. `mic`: every sound of it. `step`: "speak" when the user is
/// to say something, "write" when they have.
pub async fn hear(cfg: &Config, mic: UnboundedReceiver<Vec<i16>>, step: impl Fn(&str)) -> Result<Value, String> {
    let api = if cfg.duplex().is_some() { Api::OpenAi } else { cfg.transcriber().ok().flatten().map_or(Api::OpenAi, |t| t.api) };
    let heard = async {
        let Some(ears) = crate::hearing(cfg, &client()?).await?.ears() else { bail!(t("没有选择听写模型", "No transcription model is selected")) };
        said(ears, mic, ledger(cfg)?, step).await
    };
    heard.await.map_err(|e| why(&e, api))
}

async fn said(ears: Ears, mut mic: UnboundedReceiver<Vec<i16>>, ledger: Ledger, step: impl Fn(&str)) -> Result<Value> {
    let _aside = Aside::begin();
    let ((to, sound), (on, mut news)) = (unbounded_channel(), unbounded_channel());
    let mut letters = ears.listen(sound, PAUSE, ledger, Log::none(), move |e| drop(on.send((Instant::now(), e))));
    // a second look at the sound, only to say what is waited for
    let (mut gate, mut until) = (Gate::along(), Instant::now() + READY);
    let (mut open, mut up, mut ready, mut spoke) = (false, false, false, false);
    let (mut first, mut last) = (None, None);
    loop {
        tokio::select! {
            c = mic.recv() => {
                let c = c.with_context(|| Trouble::NoMic.text())?;
                for cut in gate.hear(&c) {
                    match cut {
                        Cut::Begun | Cut::On => (spoke, until) = (true, Instant::now() + SPEAKING),
                        // it is no longer than `PAUSE` until then
                        Cut::Try(..) => {
                            until = Instant::now() + WORDS;
                            step("write");
                        }
                        Cut::Stands => {}
                    }
                }
                open = true;
                let _ = to.send(c);
            }
            Some((now, e)) = news.recv() => match e {
                ListenEv::Up { .. } => up = true,
                ListenEv::Letters(on) => letters = on,
                ListenEv::Words { ended, .. } if !letters => return Ok(json!({"whole": seconds(now - ended)})),
                ListenEv::Words { began, .. } => {
                    first.get_or_insert(now - began);
                    last = Some(now);
                }
                ListenEv::Pause(ended) => if let (Some(first), Some(last)) = (first, last) {
                    return Ok(json!({"first": seconds(first), "whole": seconds(last.saturating_duration_since(ended))}));
                },
                ListenEv::Warn(why) => bail!(why),
                ListenEv::Down { error } => bail!(error.unwrap_or_else(|| "连接断开".into())),
                ListenEv::Coming(_) | ListenEv::Closed => {}
            },
            _ = tokio::time::sleep_until(until.into()) => bail!(match (ready, spoke) {
                (false, _) => "请求超时",
                (_, false) => t("没有听到声音", "Nothing was heard"),
                _ => t("没有识别出文字", "No words were recognized"),
            }),
        }
        if open && up && !ready {
            ready = true;
            if !spoke {
                until = Instant::now() + NOBODY;
                step("speak");
            }
        }
    }
}

/// It counts as what it is: money that was spent.
fn ledger(cfg: &Config) -> Result<Ledger> {
    Ledger::open(&Path::new(&cfg.log.dir).join("costs.jsonl"), cfg.budget.clone(), cfg.provider.price.clone())
}

/// As it is shown.
fn seconds(d: Duration) -> f64 {
    (d.as_secs_f64() * 100.0).round() / 100.0
}

/// Why it did not work, in a few words.
fn why(e: &anyhow::Error, api: Api) -> String {
    let all = format!("{e:#}");
    Trouble::of(&all, api).map_or_else(|| all.lines().next().unwrap_or_default().chars().take(80).collect(), Trouble::text)
}

// ---- what is said meanwhile ----

/// The microphone of whoever is at work stays open all the while. What is said from the first moment until the second is not for them.
static ASIDE: Mutex<Option<(Instant, Option<Instant>)>> = Mutex::new(None);

struct Aside;

impl Aside {
    fn begin() -> Self {
        *ASIDE.lock().unwrap() = Some((Instant::now(), None));
        Self
    }
}

impl Drop for Aside {
    fn drop(&mut self) {
        if let Some(a) = &mut *ASIDE.lock().unwrap() {
            a.1 = Some(Instant::now());
        }
    }
}

/// Somebody who began to speak then was only trying how long it takes to write that down.
pub fn was_aside(began: Instant) -> bool {
    ASIDE.lock().unwrap().is_some_and(|(from, to)| began >= from && to.is_none_or(|t| began < t))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::Auth;
    use crate::config::{Budget, FAST};
    use crate::key::Key;
    use crate::transcriber::{Transcriber, tests as scribe};
    use crate::voice::tests::noise;
    use crate::wire::tests::{service, stream};
    use std::sync::Arc;

    fn book(name: &str) -> (Ledger, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("sayhand-latency-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        (Ledger::open(&dir.join("costs.jsonl"), Budget::default(), Default::default()).unwrap(), dir)
    }

    /// Somebody who writes at the pauses and answers this hears the sound as a microphone brings it. Back comes what came of it, and what the
    /// user was told meanwhile.
    async fn heard(name: &str, sound: Vec<i16>, status: u16, body: &'static str) -> (Result<Value, String>, Vec<String>) {
        let (url, _sent) = scribe::stand_in(move |_, _| (status, body.into())).await;
        let by = Ears::Writer(Arc::new(Transcriber::new(scribe::to(Api::DeepSeek, &url), Key::fake("k")).unwrap()));
        let ((to, mic), (ledger, dir), steps) = (unbounded_channel(), book(name), Mutex::new(vec![]));
        tokio::spawn(async move {
            let mut clock = tokio::time::interval(Duration::from_millis(40));
            for c in sound.chunks_exact(crate::audio::CHUNK) {
                clock.tick().await;
                let _ = to.send(c.to_vec());
            }
        });
        let r = said(by, mic, ledger, |s| steps.lock().unwrap().push(s.to_string())).await;
        let _ = std::fs::remove_dir_all(dir);
        (r.map_err(|e| why(&e, Api::DeepSeek)), steps.into_inner().unwrap())
    }

    #[tokio::test]
    async fn it_is_counted_from_the_end_of_the_voice() {
        let sentence = || [noise(0.6, 20), scribe::speech(1.0), noise(3.0, 20)].concat();
        let before = Instant::now();
        let (times, steps) = heard("pauses", sentence(), 200, r#"{"text":"打开记事本"}"#).await;
        let times = times.unwrap();
        assert!((0.15..0.5).contains(&times["whole"].as_f64().unwrap()) && times.get("first").is_none(), "{times}");
        assert_eq!(steps, ["speak", "write"]);
        // it was for nobody else, and what is said from now on is again
        assert!(was_aside(before + Duration::from_secs(1)) && !was_aside(before) && !was_aside(Instant::now()));
        let (why, _) = heard("refused", sentence(), 401, "bad key").await;
        assert_eq!(why.unwrap_err(), "DeepSeek API Key 无效");
        // the microphone is gone at once
        assert_eq!(heard("no-mic", vec![], 200, "{}").await.0.unwrap_err(), "无法使用麦克风");
    }

    #[tokio::test]
    async fn the_model_is_asked_as_it_is_at_work() {
        let end = stream(&[json!({"type": "response.completed", "response": {"id": "r", "status": "completed", "output": [], "usage": {"input_tokens": 20, "output_tokens": 2}}})]);
        let (url, got) = service(move |_| (200, "text/event-stream", end.clone())).await;
        let (ledger, dir) = book("work");
        for (who, effort, tier) in [("openai", "low", json!(FAST)), ("deepseek", "high", Value::Null)] {
            let text = format!("[model]\nprovider = \"{who}\"\n[provider.{who}]\neffort = \"{effort}\"\nurl = \"{url}/v1\"\n");
            let provider = Config::of_text(&text).unwrap().provider;
            let hold = ledger.hold(&provider.model, "", 0).unwrap();
            let v = Vision { http: client().unwrap(), auth: Auth::Key(Key::fake("k")), provider, quality: 85, prompts: Default::default(), case: Case::default(), line: None };
            v.there_and_back(hold).await.unwrap();
            let q = got.lock().unwrap().last().unwrap().body.clone();
            assert_eq!((&q["reasoning"]["effort"], &q["service_tier"], &q["tools"]), (&json!(effort), &tier, &Value::Null), "{q}");
            assert!(!q.to_string().contains("image"), "{q}");
        }
        let costs = std::fs::read_to_string(dir.join("costs.jsonl")).unwrap();
        assert_eq!(costs.matches("\"latency\":true").count(), 2, "{costs}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
