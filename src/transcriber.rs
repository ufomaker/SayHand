//! Turns a recording into text, for whoever has no model that listens all the time: a piece of speech between two pauses, or the whole of it.
//!
//! Two services are known: `request` and `text` below say how they are asked and where in the answer the words are. For any other one, and
//! for a program on this computer, `hearing` finds that out.
use crate::audio::{RATE, peak};
use crate::config::{Api, Transcribe, at};
use crate::key::Key;
use crate::ledger::Ledger;
use crate::log::Log;
use crate::level_meter::VOICE;
use crate::hearing::Heard;
use crate::write_along::{Along, Writer};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// DeepSeek takes at most 120 seconds at a time. What is longer goes in pieces of at most this many samples.
const PIECE: usize = 110 * RATE as usize;
/// The same for a service nobody here knows.
const SHORT: usize = 50 * RATE as usize;
/// A piece ends at the quietest place within so much of its end.
const SEARCH: usize = 20 * RATE as usize;
/// As quiet for this long: a pause between two words.
const PAUSE: usize = RATE as usize * 3 / 10;
/// A fiftieth of a second, the finest anything is looked at.
const GRAIN: usize = RATE as usize / 50;
/// So many grains have to be loud enough before anybody has said anything.
const WORDS: usize = 5;
const AGAIN: Duration = Duration::from_millis(600);

/// Quieter than this is always quiet, whatever the room is like.
const QUIET: f32 = 0.015;

/// Upload and reply share one deadline. At 128 kbit/s, one second of 24 kHz PCM takes three seconds to send.
fn patience(samples: usize, retry: bool) -> Duration {
    const MAX_WAIT: Duration = Duration::from_secs(40);
    // After a piece timed out, the whole recording gets just one chance. Give it the full deadline.
    if !retry {
        return MAX_WAIT;
    }
    Duration::from_secs_f64(15.0 + 3.0 * samples as f64 / RATE as f64).min(MAX_WAIT)
}

/// Scoped to this recording or piece, even when its chunks are sent concurrently.
struct Attempts {
    retry: bool,
    timed_out: AtomicBool,
}

/// Something was said, and nobody has spoken for this long at the end.
pub fn over(sound: &[i16], long: Duration) -> bool {
    let grains: Vec<f32> = sound.chunks_exact(GRAIN).map(peak).collect();
    let mut all = grains.clone();
    all.sort_unstable_by(f32::total_cmp);
    let at = |share: usize| all.get(all.len() * share / 100).copied().unwrap_or(0.0);
    // a little more than the noise of the room, and far less than the voice
    let quiet = (3.0 * at(10)).min(0.15 * at(95)).max(QUIET);
    let silent = grains.iter().rev().take_while(|p| **p < quiet).count();
    silent * 20 >= long.as_millis() as usize && grains.iter().filter(|p| **p >= quiet).count() >= WORDS
}

/// Whether there is anything in it but noise.
pub fn speaks(sound: &[i16]) -> bool {
    sound.chunks(GRAIN).filter(|g| peak(g) >= VOICE).count() >= WORDS
}

/// Pieces that are short enough, cut where nobody is speaking. Together they are the whole.
fn pieces(mut sound: &[i16], longest: usize) -> Vec<&[i16]> {
    let mut out = vec![];
    while sound.len() > longest {
        let loud: Vec<u64> = sound[longest - SEARCH..longest].chunks_exact(GRAIN).map(|g| g.iter().map(|&x| x.unsigned_abs() as u64).sum()).collect();
        let n = PAUSE / GRAIN;
        let quiet = (0..=loud.len() - n).min_by_key(|&i| loud[i..i + n].iter().sum::<u64>()).expect("the search is longer than a pause");
        let (piece, rest) = sound.split_at(longest - SEARCH + (quiet + n / 2) * GRAIN);
        out.push(piece);
        sound = rest;
    }
    out.push(sound);
    out
}

/// What was written down of each piece, in one. Only between words of letters there has to be a space.
pub fn join(all: &[String]) -> String {
    all.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).fold(String::new(), |mut out, s| {
        let letters = |c: Option<char>| c.is_some_and(|c| c.is_ascii() && !c.is_whitespace());
        if letters(out.chars().last()) && letters(s.chars().next()) {
            out.push(' ');
        }
        out + s
    })
}

pub fn wav(sound: &[i16], rate: u32) -> Vec<u8> {
    let len = (sound.len() * 2) as u32;
    let mut b = Vec::with_capacity(44 + len as usize);
    b.extend(b"RIFF");
    b.extend((36 + len).to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    // plain samples, one channel
    b.extend([1u16, 1].iter().flat_map(|v| v.to_le_bytes()));
    b.extend([rate, rate * 2].iter().flat_map(|v| v.to_le_bytes()));
    b.extend([2u16, 16].iter().flat_map(|v| v.to_le_bytes()));
    b.extend(b"data");
    b.extend(len.to_le_bytes());
    b.extend(sound.iter().flat_map(|s| s.to_le_bytes()));
    b
}

const BOUNDARY: &str = "----form-7d1f0c52a94be36880";
/// The kind of body that `form` makes.
pub const FORM: &str = "multipart/form-data; boundary=----form-7d1f0c52a94be36880";

/// A form with these fields and the recording as its file.
pub fn form(fields: &[(&str, &str)], file: &[u8]) -> Vec<u8> {
    let mut b = vec![];
    for (name, value) in fields {
        // a line break would end the field too early
        let value = value.replace(['\r', '\n'], " ");
        b.extend(format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes());
    }
    b.extend(format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\n").as_bytes());
    b.extend(file);
    b.extend(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());
    b
}

/// Where this service is asked, and the fields that go along with the recording.
fn request(to: &Transcribe) -> (String, Vec<(&str, &str)>) {
    match to.api {
        Api::OpenAi | Api::Custom => {
            let mut fields = vec![("model", to.model.as_str())];
            fields.extend(to.languages.iter().map(|l| ("languages[]", l.as_str())));
            fields.extend(to.keywords.iter().map(|k| ("keywords[]", k.as_str())));
            (at(&to.url, "audio/transcriptions"), fields)
        }
        // nothing can be chosen there
        Api::DeepSeek => (at(&to.url, "v1/tools/asr"), vec![]),
    }
}

/// The words in the answer.
fn text(answer: &Value) -> Option<String> {
    Some(answer["text"].as_str()?.trim().into())
}

/// After so many failures in a row, and no success, nobody writes along any more: whatever stands between us and OpenAI does not let it through.
const HOPELESS: u32 = 2;

pub struct Transcriber {
    http: reqwest::Client,
    key: Key,
    to: Transcribe,
    /// How the service wants to be asked that the user has brought along.
    own: Option<Heard>,
    along: OnceLock<Along>,
    failures: AtomicU32,
}

impl Transcriber {
    pub fn new(to: Transcribe, key: Key) -> Result<Self> {
        Ok(Self { http: crate::vision::client()?, key, to, own: None, along: OnceLock::new(), failures: AtomicU32::new(0) })
    }

    pub fn by(self, own: Option<Heard>) -> Self {
        Self { own, ..self }
    }

    /// The line on which the words come while they are being said, if there is one.
    fn line(&self, ledger: &Ledger) -> Option<&Along> {
        let by = self.writer(ledger)?;
        Some(self.along.get_or_init(|| Along::new(by)))
    }

    fn writer(&self, ledger: &Ledger) -> Option<Writer> {
        match self.own.as_ref().and_then(|h| h.open(&self.to.model)) {
            Some(line) => Some(Writer { line, more: json!({}), usd_per_hour: self.to.usd_per_hour, key: self.key.clone(), ledger: ledger.clone() }),
            None => (!self.to.streaming_model.is_empty()).then(|| Writer::new(self.to.clone(), self.key.clone(), ledger.clone())),
        }
    }

    /// Whoever takes the sound as it comes, one sentence after another over the same line, and sends the words back while they are being said.
    pub fn word_by_word(&self, ledger: &Ledger) -> Option<Writer> {
        self.writer(ledger).filter(|w| !w.line.once() && self.failures.load(Ordering::Relaxed) < HOPELESS)
    }

    pub fn api(&self) -> crate::config::Api {
        self.to.api
    }

    /// Who does it.
    pub fn name(&self) -> String {
        format!("{} {}", self.to.api.name(), self.to.model)
    }

    /// Whoever writes down what is said while it is being said; None: there is only this one, who needs the pauses.
    pub fn along(&self, ledger: &Ledger) -> Option<&Along> {
        self.line(ledger).filter(|_| self.failures.load(Ordering::Relaxed) < HOPELESS)
    }

    pub fn went_along(&self, well: bool) {
        // one that has worked before is only gone for a moment
        match well {
            true => self.failures.store(0, Ordering::Relaxed),
            false => drop(self.failures.fetch_add(1, Ordering::Relaxed)),
        }
    }

    /// Open the connection ahead of the first recording.
    pub async fn warm(&self) {
        let there = match &self.own {
            Some(h) => h.address.strip_prefix("ws").map_or_else(|| h.address.clone(), |rest| format!("http{rest}")),
            None => at(&self.to.url, "models"),
        };
        let papers = crate::wire::Talk::begin().papers(&there);
        let _ = self.http.get(there).headers(papers).send().await;
    }

    /// All that was said, in one text. An error means that nothing of it is known, however many pieces came through.
    pub async fn write_down(&self, sound: &[i16], ledger: &Ledger, log: &Log, retry: bool) -> Result<String> {
        let attempts = Attempts { retry, timed_out: AtomicBool::new(false) };
        let t0 = Instant::now();
        let all = pieces(sound, self.longest());
        let n = all.len();
        let went = futures_util::future::try_join_all(all.into_iter().map(|p| self.one(p, ledger, &attempts))).await;
        let ms = t0.elapsed().as_millis() as u64;
        let seconds = sound.len() as f64 / RATE as f64;
        match went {
            Ok(t) => {
                let t = join(&t);
                log.ev("written_down", json!({"ms": ms, "seconds": seconds, "pieces": n, "by": self.name(), "text": log.private(&t)}));
                Ok(t)
            }
            Err(e) => {
                let e = self.key.redact(&format!("{e:#}"));
                log.ev("not_written_down", json!({"ms": ms, "seconds": seconds, "pieces": n, "by": self.name(), "error": e}));
                bail!("{e}")
            }
        }
    }

    /// What was said between two pauses. On failure, report whether any attempt timed out.
    pub async fn piece(&self, sound: &[i16], ledger: &Ledger) -> Result<String, (String, bool)> {
        let attempts = Attempts { retry: true, timed_out: AtomicBool::new(false) };
        // whoever whispers makes no pauses
        let all = pieces(sound, self.longest()).into_iter().map(|p| self.one(p, ledger, &attempts));
        futures_util::future::try_join_all(all).await.map(|t| join(&t)).map_err(|e| (self.key.redact(&format!("{e:#}")), attempts.timed_out.load(Ordering::Relaxed)))
    }

    /// So many samples at a time.
    fn longest(&self) -> usize {
        match &self.own {
            // Alibaba takes a minute over a line and ten megabytes in a message; some take five megabytes, or 30 seconds without a word
            Some(_) => SHORT,
            None => PIECE,
        }
    }

    async fn one(&self, sound: &[i16], ledger: &Ledger, attempts: &Attempts) -> Result<String> {
        if self.own.as_ref().is_some_and(|h| h.open(&self.to.model).is_some())
            && let Some(line) = self.line(ledger)
        {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let _ = tx.send(sound.to_vec());
            drop(tx);
            return Ok(line.write(rx, |_| ()).await?.text);
        }
        let (url, fields) = request(&self.to);
        let body = bytes::Bytes::from(if self.own.is_none() { form(&fields, &wav(sound, RATE)) } else { vec![] });
        let ask = async || -> Result<(reqwest::StatusCode, String)> {
            if let Some(h) = &self.own {
                let key = self.key.bearer();
                return crate::hearing::ask(&self.http, h.way, &h.address, &self.to.model, Some(&key), &self.to.languages, sound).await;
            }
            let r = self.http.post(&url).header("Authorization", self.key.bearer()).header("Content-Type", FORM).body(body.clone()).send().await?;
            Ok((r.status(), r.text().await.context("回答中断")?))
        };
        let attempt = async || {
            let result = tokio::time::timeout(patience(sound.len(), attempts.retry), ask()).await.context("请求超时").and_then(|r| r);
            if let Err(e) = &result
                && (e.is::<tokio::time::error::Elapsed>() || e.downcast_ref::<reqwest::Error>().is_some_and(reqwest::Error::is_timeout))
            {
                attempts.timed_out.store(true, Ordering::Relaxed);
            }
            result
        };
        let mut got = attempt().await;
        // a busy service or a lost connection may be over in a moment; anything else would only fail again
        if attempts.retry && got.as_ref().map_or(true, |(s, _)| s.is_server_error() || s.as_u16() == 429) {
            tokio::time::sleep(AGAIN).await;
            got = attempt().await;
        }
        let (status, answer) = got?;
        if !status.is_success() {
            bail!("HTTP {status}: {}", answer.chars().take(300).collect::<String>());
        }
        let seconds = sound.len() as f64 / RATE as f64;
        ledger.charge("transcribe", seconds / 3600.0 * self.to.usd_per_hour, json!({"model": self.name(), "seconds": seconds}));
        let words = if self.own.is_some() { crate::hearing::words } else { text };
        serde_json::from_str(&answer).ok().as_ref().and_then(words).context("响应中没有文字")
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::config::{Budget, Price};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::mpsc;

    const S: usize = RATE as usize;

    /// Someone speaking for this long.
    pub fn speech(seconds: f64) -> Vec<i16> {
        (0..(seconds * S as f64) as usize).map(|i| ((i as f64 * 0.05).sin() * 9000.0) as i16).collect()
    }

    /// What was sent: its head, the fields before the file, and the samples of the file.
    pub struct Sent {
        pub head: String,
        pub fields: String,
        pub samples: Vec<i16>,
    }

    /// Answers recordings with what `reply` makes of their number, their first sample and how many samples there are: status and body.
    pub async fn stand_in(reply: impl Fn(usize, &Sent) -> (u16, String) + Send + Sync + 'static) -> (String, mpsc::UnboundedReceiver<Sent>) {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", server.local_addr().unwrap());
        let ((tx, rx), reply) = (mpsc::unbounded_channel(), std::sync::Arc::new((reply, std::sync::atomic::AtomicUsize::new(0))));
        tokio::spawn(async move {
            while let Ok((mut s, _)) = server.accept().await {
                let (tx, reply) = (tx.clone(), reply.clone());
                tokio::spawn(async move {
                    let mut b = vec![];
                    let find = |b: &[u8], what: &[u8]| b.windows(what.len()).position(|w| w == what);
                    let head = loop {
                        if s.read_buf(&mut b).await.unwrap_or(0) == 0 {
                            return;
                        }
                        if let Some(p) = find(&b, b"\r\n\r\n") {
                            break String::from_utf8_lossy(&b[..p]).to_lowercase();
                        }
                    };
                    let len: usize = head.lines().find_map(|l| l.strip_prefix("content-length: ")).map_or(0, |v| v.trim().parse().unwrap());
                    let whole = head.len() + 4 + len;
                    while b.len() < whole {
                        if s.read_buf(&mut b).await.unwrap_or(0) == 0 {
                            return;
                        }
                    }
                    let body = &b[head.len() + 4..];
                    let answer = if let Some(p) = find(body, b"RIFF") {
                        let end = body.len() - format!("\r\n--{BOUNDARY}--\r\n").len();
                        assert_eq!(u32::from_le_bytes(body[p + 40..p + 44].try_into().unwrap()) as usize, end - p - 44, "the file says how long it is");
                        let samples = body[p + 44..end].as_chunks::<2>().0.iter().map(|c| i16::from_le_bytes(*c)).collect();
                        let sent = Sent { head, fields: String::from_utf8_lossy(&body[..p]).into(), samples };
                        let r = reply.0(reply.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst), &sent);
                        let _ = tx.send(sent);
                        r
                    } else {
                        (200, "{}".into())
                    };
                    // Status zero keeps the connection open until the client times out.
                    if answer.0 == 0 {
                        let _ = s.read(&mut [0]).await;
                        return;
                    }
                    let _ = s.write_all(format!("HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", answer.0, answer.1.len(), answer.1).as_bytes()).await;
                });
            }
        });
        (url, rx)
    }

    pub fn to(api: Api, url: &str) -> Transcribe {
        Transcribe { api, model: "m1".into(), url: url.into(), key_env: String::new(), languages: vec!["zh".into(), "en".into()], keywords: vec!["记事本".into()], usd_per_hour: 3.6, streaming_model: String::new(), streaming_delay: "low".into(), streaming_usd_per_hour: 3.6 }
    }

    struct Desk {
        dir: std::path::PathBuf,
        ledger: Ledger,
        log: Log,
    }

    impl Drop for Desk {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn desk(name: &str) -> Desk {
        let dir = std::env::temp_dir().join(format!("sayhand-transcriber-{name}-{}", std::process::id()));
        let log = Log::open(&dir, false).unwrap();
        Desk { ledger: Ledger::open(&dir.join("costs.jsonl"), Budget::default(), Price::default()).unwrap(), log, dir }
    }

    #[test]
    fn uploads_get_more_time_for_longer_recordings() {
        assert_eq!(patience(S, true), Duration::from_secs(18));
        assert_eq!(patience(8 * S, true), Duration::from_secs(39));
        assert_eq!(patience(90 * S, true), Duration::from_secs(40));
    }

    #[test]
    fn the_single_fallback_after_a_timeout_gets_the_full_deadline() {
        assert_eq!(patience(S, false), Duration::from_secs(40));
        assert_eq!(patience(90 * S, false), Duration::from_secs(40));
    }

    #[test]
    fn long_speech_is_cut_in_the_pauses_and_nothing_is_lost() {
        assert_eq!(pieces(&speech(110.0), PIECE).len(), 1);
        // pauses of half a second after 60, 105 and 200 seconds
        let mut s = speech(251.0);
        for at in [60, 105, 200] {
            s[at * S..at * S + S / 2].fill(3);
        }
        let all = pieces(&s, PIECE);
        assert_eq!(all.concat(), s, "every sample, in order");
        let mut ends: Vec<_> = all.iter().scan(0, |n, p| { *n += p.len(); Some(*n as f64 / S as f64) }).collect();
        assert_eq!(ends.pop(), Some(251.0));
        assert!((ends[0] - 105.25).abs() < 0.2 && (ends[1] - 200.25).abs() < 0.2 && ends.len() == 2, "{ends:?}");
        // nobody ever pauses: it still fits
        assert!(pieces(&speech(400.0), PIECE).iter().all(|p| p.len() <= PIECE && p.len() >= PIECE - SEARCH || p.len() < PIECE));
    }

    #[test]
    fn it_is_known_when_somebody_has_finished() {
        let hum = |s: f64, loud: i16| (0..(s * S as f64) as usize).map(|i| if i % 2 == 0 { loud } else { -loud }).collect::<Vec<_>>();
        let ms = Duration::from_millis;
        for noise in [0, 150, 700] {
            let sound = [speech(1.0), hum(0.5, noise), speech(1.0)].concat();
            assert!(!over(&sound, ms(300)), "noise {noise}: in the middle of a word");
            assert!(over(&[sound, hum(0.32, noise)].concat(), ms(300)), "noise {noise}");
        }
        assert!(!over(&hum(3.0, 150), ms(300)) && !over(&[], ms(300)), "nothing was said");
    }

    #[test]
    fn noise_is_no_speech() {
        assert!(!speaks(&[]) && !speaks(&vec![0; S]) && !speaks(&vec![100; S]) && speaks(&speech(0.4)));
        let mut knock = vec![0; S];
        knock[5000..5400].fill(20000);
        assert!(!speaks(&knock));
    }

    #[test]
    fn pieces_are_put_together_as_they_are_written() {
        let j = |v: &[&str]| join(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(j(&["打开记事本，", " 然后写 hello", "world。", "", "好了"]), "打开记事本，然后写 hello world。好了");
    }

    #[tokio::test]
    async fn a_service_of_the_users_own_is_asked_in_its_own_way() {
        use crate::hearing::Way;
        use crate::wire::tests::service;
        let (url, asked) = service(|_| (200, "application/json", json!({"choices": [{"message": {"content": "打开记事本。"}}]}).to_string())).await;
        let d = desk("own");
        let own = Heard { address: format!("{url}/v1/chat/completions"), way: Way::Message, ms: 300 };
        let t = Transcriber::new(to(Api::Custom, &format!("{url}/v1")), Key::fake("k")).unwrap().by(Some(own));
        assert!(t.along(&d.ledger).is_none(), "it writes nothing down before all of it is there");
        assert_eq!(t.write_down(&speech(1.0), &d.ledger, &d.log, true).await.unwrap(), "打开记事本。");
        // whatever is longer goes in shorter pieces than to a service that is known
        t.write_down(&speech(70.0), &d.ledger, &d.log, true).await.unwrap();
        let asked = asked.lock().unwrap();
        assert!(asked.len() == 3 && asked.iter().all(|a| a.path == "/v1/chat/completions" && a.body["model"] == "m1"), "{}", asked.len());
        assert!(asked[0].body["messages"].to_string().contains("input_audio"));
    }

    #[tokio::test]
    async fn the_token_plan_hears_in_its_own_way() {
        use crate::hearing::Way;
        use crate::wire::tests::service;
        let (url, asked) = service(|_| (200, "application/json", json!({"output": {"text": "请帮我打开记事本。"}, "usage": {"duration": 1}}).to_string())).await;
        let d = desk("qwen");
        let own = Heard { address: format!("{url}/api/v1/services/aigc/multimodal-generation/generation"), way: Way::QwenNative, ms: 300 };
        let t = Transcriber::new(to(Api::Custom, &format!("{url}/compatible-mode/v1")), Key::fake("k")).unwrap().by(Some(own));
        assert!(t.along(&d.ledger).is_none(), "it writes nothing down before all of it is there");
        assert_eq!(t.write_down(&speech(1.0), &d.ledger, &d.log, true).await.unwrap(), "请帮我打开记事本。");
        let asked = asked.lock().unwrap();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].path, "/api/v1/services/aigc/multimodal-generation/generation");
        assert!(asked[0].head.contains("content-type: application/json"), "{}", asked[0].head);
        assert_eq!(asked[0].body["parameters"]["language_hints"], json!(["zh", "en"]), "what is set as likely spoken goes along");
        assert!(asked[0].body["input"]["messages"][0]["content"][0]["input_audio"]["data"].as_str().unwrap().starts_with("data:audio/wav;base64,"));
    }

    #[tokio::test]
    async fn the_token_plan_gets_a_second_chance_and_a_refusal_is_told_without_the_key() {
        use crate::hearing::Way;
        use crate::wire::tests::service;
        let d = desk("qwen-busy");
        let n = std::sync::atomic::AtomicUsize::new(0);
        let (url, asked) = service(move |_| {
            if n.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 { (503, "text/plain", "busy".into()) } else { (200, "application/json", json!({"output": {"text": "好"}}).to_string()) }
        })
        .await;
        let own = Heard { address: format!("{url}/api/v1/services/aigc/multimodal-generation/generation"), way: Way::QwenNative, ms: 300 };
        let t = Transcriber::new(to(Api::Custom, &format!("{url}/compatible-mode/v1")), Key::fake("k")).unwrap().by(Some(own));
        assert_eq!(t.write_down(&speech(1.0), &d.ledger, &d.log, true).await.unwrap(), "好");
        assert_eq!(asked.lock().unwrap().len(), 2, "asked again after the busy answer");
        let (url, _) = service(|_| (401, "application/json", json!({"error": {"message": "bad key secret-key"}}).to_string())).await;
        let own = Heard { address: format!("{url}/api/v1/services/aigc/multimodal-generation/generation"), way: Way::QwenNative, ms: 300 };
        let t = Transcriber::new(to(Api::Custom, &url), Key::fake("secret-key")).unwrap().by(Some(own));
        let e = format!("{:#}", t.write_down(&speech(1.0), &d.ledger, &d.log, true).await.unwrap_err());
        assert!(e.contains("401") && e.contains("[key]") && !e.contains("secret-key"), "{e}");
    }

    #[tokio::test]
    async fn deepseek_gets_only_the_recording() {
        let d = desk("deepseek");
        let (url, mut got) = stand_in(|_, _| (200, r#"{"request_id":"1","text":" 打开记事本。 ","duration_ms":1000}"#.into())).await;
        let s = Transcriber::new(to(Api::DeepSeek, &url), Key::fake("secret-key")).unwrap();
        let sound = speech(1.0);
        assert_eq!(s.write_down(&sound, &d.ledger, &d.log, true).await.unwrap(), "打开记事本。");
        let q = got.recv().await.unwrap();
        assert!(q.head.starts_with("post /v1/tools/asr ") && q.head.contains("authorization: bearer secret-key"), "{}", q.head);
        assert_eq!((q.fields.matches("form-data").count(), q.samples), (1, sound), "{}", q.fields);
        assert!((d.ledger.spent().0 - 0.001).abs() < 1e-9 && d.ledger.model() == 0.0, "booked by the second, and not as the provider's");
    }

    #[tokio::test]
    async fn openai_is_told_what_to_expect() {
        let d = desk("openai");
        let (url, mut got) = stand_in(|_, _| (200, r#"{"text":"打开记事本"}"#.into())).await;
        let s = Transcriber::new(to(Api::OpenAi, &url), Key::fake("k")).unwrap();
        assert_eq!(s.write_down(&speech(1.0), &d.ledger, &d.log, true).await.unwrap(), "打开记事本");
        let q = got.recv().await.unwrap();
        assert!(q.head.starts_with("post /audio/transcriptions "), "{}", q.head);
        for part in ["name=\"model\"\r\n\r\nm1\r\n", "name=\"languages[]\"\r\n\r\nzh\r\n", "name=\"languages[]\"\r\n\r\nen\r\n", "name=\"keywords[]\"\r\n\r\n记事本\r\n"] {
            assert!(q.fields.contains(part), "{part}: {}", q.fields);
        }
    }

    #[tokio::test]
    async fn four_minutes_come_back_in_order() {
        let d = desk("long");
        // the first piece takes longest to come back; each is known by its first sample
        let (url, _got) = stand_in(|_, q| (200, json!({"text": format!("第{}段。", q.samples[0])}).to_string())).await;
        let mut sound = vec![0i16; 0];
        for n in 1..=3 {
            sound.extend(std::iter::repeat_n(n, S / 4));
            sound.extend(speech(100.0));
            sound.extend(std::iter::repeat_n(0, S / 4));
        }
        // so that each piece begins with its number: the cut lies in the middle of the quiet place
        let first: Vec<i16> = pieces(&sound, PIECE).iter().map(|p| p[0]).collect();
        let s = Transcriber::new(to(Api::DeepSeek, &url), Key::fake("k")).unwrap();
        let t = s.write_down(&sound, &d.ledger, &d.log, true).await.unwrap();
        assert_eq!(t, first.iter().map(|n| format!("第{n}段。")).collect::<String>());
        assert_eq!(first.len(), 3);
        assert!((d.ledger.spent().0 - sound.len() as f64 / S as f64 / 1000.0).abs() < 1e-6);
    }

    #[tokio::test]
    async fn a_busy_service_gets_a_second_chance_and_a_refusal_is_told_without_the_key() {
        let d = desk("busy");
        let (url, _got) = stand_in(|n, _| if n == 0 { (503, "busy".into()) } else { (200, r#"{"text":"好"}"#.into()) }).await;
        let s = Transcriber::new(to(Api::DeepSeek, &url), Key::fake("k")).unwrap();
        assert_eq!(s.write_down(&speech(1.0), &d.ledger, &d.log, true).await.unwrap(), "好");
        let (url, mut got) = stand_in(|_, _| (401, "bad key secret-key".into())).await;
        let s = Transcriber::new(to(Api::DeepSeek, &url), Key::fake("secret-key")).unwrap();
        let e = format!("{:#}", s.write_down(&speech(1.0), &d.ledger, &d.log, true).await.unwrap_err());
        assert!(e.contains("401") && e.contains("[key]") && !e.contains("secret-key"), "{e}");
        assert!(got.recv().await.is_some() && got.try_recv().is_err(), "asked once");
    }
}
