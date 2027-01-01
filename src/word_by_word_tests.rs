//! An open microphone, where the words come while they are being said: what goes over the line, when a sentence is taken for all of
//! it, and what is done with the words.
use super::*;
use crate::config::Api;
use crate::transcriber::{Transcriber, tests as service};
use crate::voice::tests::noise;
use crate::write_along::Writer;
use super::super::word_by_word;
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio_tungstenite::tungstenite::Message;

/// What a line answers to one sentence: letters this many ms after its first sound, letters this many ms after its end, and the word that it is
/// complete. `None` instead of the last: the line breaks.
#[derive(Clone)]
struct Sentence {
    during: Vec<(u64, &'static str)>,
    after: Vec<(u64, &'static str)>,
    all: Option<(u64, &'static str)>,
}

fn sentence(during: &[(u64, &'static str)], after: &[(u64, &'static str)], all: (u64, &'static str)) -> Sentence {
    Sentence { during: during.to_vec(), after: after.to_vec(), all: Some(all) }
}

/// Stands in for OpenAI. `says`: what each line answers, one after the other. With more names than `names` it refuses the session. Gets back
/// what was sent: the settings, and how many samples every sentence had.
async fn pretend(says: Vec<Vec<Sentence>>, names: usize) -> (String, mpsc::UnboundedReceiver<Value>) {
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", server.local_addr().unwrap());
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        for n in 0.. {
            let Ok((s, _)) = server.accept().await else { return };
            let (tx, mut says) = (tx.clone(), VecDeque::from(says.get(n).cloned().unwrap_or_default()));
            tokio::spawn(async move {
                let ws = tokio_tungstenite::accept_async(s).await.unwrap();
                let (mut to, mut from) = ws.split();
                let (out, mut outs) = mpsc::unbounded_channel::<(Instant, Option<Value>)>();
                tokio::spawn(async move {
                    let mut all: Vec<(Instant, Option<Value>)> = vec![];
                    loop {
                        all.sort_by_key(|a| a.0);
                        let first = all.first().map(|a| a.0);
                        tokio::select! {
                            o = outs.recv() => match o { Some(o) => all.push(o), None => return },
                            _ = tokio::time::sleep_until(first.unwrap_or_else(Instant::now).into()), if first.is_some() => match all.remove(0).1 {
                                Some(v) => drop(to.send(Message::text(v.to_string())).await),
                                None => return drop(to.close().await),
                            },
                        }
                    }
                });
                let (mut samples, mut n) = (0, 0);
                let say = |at: Instant, v: Option<Value>| drop(out.send((at, v)));
                while let Some(Ok(m)) = from.next().await {
                    let Message::Text(t) = m else { continue };
                    let (e, now): (Value, _) = (serde_json::from_str(&t).unwrap(), Instant::now());
                    let ms = Duration::from_millis;
                    let delta = |n: i32, d: &str| Some(json!({"type": "conversation.item.input_audio_transcription.delta", "item_id": format!("i{n}"), "delta": d}));
                    match e["type"].as_str().unwrap() {
                        "input_audio_buffer.append" => {
                            if samples == 0 && let Some(s) = says.front() {
                                s.during.iter().for_each(|d| say(now + ms(d.0), delta(n, d.1)));
                            }
                            samples += base64::engine::general_purpose::STANDARD.decode(e["audio"].as_str().unwrap()).unwrap().len() / 2;
                        }
                        "input_audio_buffer.commit" => {
                            let _ = tx.send(json!({"sentence": samples}));
                            say(now, Some(json!({"type": "input_audio_buffer.committed", "item_id": format!("i{n}")})));
                            if let Some(s) = says.pop_front() {
                                s.after.iter().for_each(|d| say(now + ms(d.0), delta(n, d.1)));
                                match s.all {
                                    Some((at, t)) => say(now + ms(at), Some(json!({"type": "conversation.item.input_audio_transcription.completed", "item_id": format!("i{n}"), "transcript": t}))),
                                    None => say(now + ms(1), None),
                                }
                            }
                            (samples, n) = (0, n + 1);
                        }
                        _ => {
                            let many = e["session"]["audio"]["input"]["transcription"]["keywords"].as_array().map_or(0, Vec::len);
                            let _ = tx.send(e);
                            say(now, Some(if many > names { json!({"type": "error", "error": {"message": "too many keywords"}}) } else { json!({"type": "session.updated"}) }));
                        }
                    }
                }
            });
        }
    });
    (url, rx)
}

/// What came of the sound, and how many ms after it began.
type Told = Vec<(u64, String)>;

struct Ear {
    dir: std::path::PathBuf,
    ledger: Ledger,
    log: Log,
    by: Arc<Transcriber>,
}

impl Drop for Ear {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn ear(name: &str, url: &str) -> Ear {
    let dir = std::env::temp_dir().join(format!("sayhand-letters-{name}-{}", std::process::id()));
    let log = Log::open(&dir, false).unwrap();
    let ledger = Ledger::open(&dir.join("costs.jsonl"), Budget::default(), Default::default()).unwrap();
    let to = crate::config::Transcribe { streaming_model: "m-live".into(), ..service::to(Api::OpenAi, url) };
    Ear { by: Arc::new(Transcriber::new(to, Key::fake("secret-key")).unwrap()), ledger, log, dir }
}

impl Ear {
    fn writer(&self) -> Writer {
        self.by.word_by_word(&self.ledger).unwrap()
    }

    /// At the pace at which it is spoken.
    async fn hears(&self, sound: Vec<i16>) -> Told {
        self.hears_after(Duration::from_millis(300), sound).await
    }

    async fn hears_after(&self, respond: Duration, sound: Vec<i16>) -> Told {
        let ((tx, rx), out, t0) = (mpsc::unbounded_channel(), std::sync::Mutex::new(vec![]), Instant::now());
        let listens = word_by_word::listen(self.by.clone(), self.writer(), rx, respond, self.ledger.clone(), self.log.clone(), |e| {
            let what = match e {
                ListenEv::Words { text, .. } => text,
                ListenEv::Coming(more) => if more { "…".into() } else { return },
                ListenEv::Pause(_) => "|".into(),
                ListenEv::Closed => "closed".into(),
                ListenEv::Letters(on) => format!("letters {on}"),
                ListenEv::Warn(_) => "warned".into(),
                _ => return,
            };
            out.lock().unwrap().push((t0.elapsed().as_millis() as u64, what));
        });
        let speaks = async move {
            for (i, c) in sound.chunks_exact(audio::CHUNK).enumerate() {
                tokio::time::sleep_until((t0 + Duration::from_millis(40) * i as u32).into()).await;
                tx.send(c.to_vec()).unwrap();
            }
        };
        tokio::join!(listens, speaks);
        out.into_inner().unwrap()
    }
}

fn words(t: &Told) -> Vec<&str> {
    t.iter().map(|t| t.1.as_str()).collect()
}

fn quiet(seconds: f64) -> Vec<i16> {
    noise(seconds, 60)
}

#[tokio::test]
async fn words_come_while_they_are_said_and_silence_is_never_sent() {
    let says = vec![sentence(&[(400, "打开")], &[(20, "浏览器")], (500, "打开浏览器。")), sentence(&[], &[(10, "停"), (400, "一下")], (700, "停一下"))];
    let (url, mut sent) = pretend(vec![says], 9).await;
    let e = ear("words", &url);
    // from 1.0 to 2.0 s and from 4.0 to 4.6 s
    let told = e.hears([quiet(1.0), service::speech(1.0), quiet(2.0), service::speech(0.6), quiet(1.6)].concat()).await;
    assert_eq!(words(&told), ["…", "打开", "浏览器", "|", "closed", "…", "停", "|", "…", "一下", "|", "closed"], "{told:?}");
    let at = |i: usize| told[i].0;
    assert!((1000..1300).contains(&at(0)) && at(1) < 2000, "the first word is there before the last one is spoken: {told:?}");
    assert!((2200..2550).contains(&at(3)), "a fifth of a second of silence, and a moment for the last letters: {told:?}");
    assert!(at(4) >= at(3) + 200, "nobody has waited for the word that it is complete: {told:?}");
    let session = sent.recv().await.unwrap();
    let to = &session["session"]["audio"]["input"]["transcription"];
    assert!(to["model"] == "m-live" && to["keywords"][0] == "记事本", "{session}");
    let long: Vec<f64> = std::iter::from_fn(|| sent.try_recv().ok()).filter_map(|v| v["sentence"].as_f64()).map(|s| s / audio::RATE as f64).collect();
    assert!(long.len() == 2 && (1.2..1.7).contains(&long[0]) && (0.8..1.3).contains(&long[1]), "only what was said, and a little around it: {long:?}");
    let costs = std::fs::read_to_string(e.dir.join("costs.jsonl")).unwrap();
    assert_eq!(costs.matches("m-live").count(), 2, "{costs}");
}

#[tokio::test]
async fn whoever_wants_to_be_waited_for_is() {
    // two sentences with 0.8 s between them
    let says = || vec![sentence(&[], &[(20, "打开")], (200, "打开")), sentence(&[], &[(20, "浏览器")], (200, "浏览器"))];
    for (ms, pauses, from) in [(300, 2, 3650), (1500, 1, 4850)] {
        let (url, _sent) = pretend(vec![says()], 9).await;
        let told = ear(&format!("waits-{ms}"), &url).hears_after(Duration::from_millis(ms), [quiet(1.0), service::speech(1.0), quiet(0.8), service::speech(0.6), quiet(2.4)].concat()).await;
        let at: Vec<u64> = told.iter().filter(|t| t.1 == "|").map(|t| t.0).collect();
        assert!(at.len() == pauses && (from..from + 400).contains(at.last().unwrap()), "{ms} ms: {told:?}");
    }
}

/// A word begins more softly than anything that is noticed, also after a short pause: what was silent in it goes along with what follows.
#[tokio::test]
async fn after_a_short_pause_the_silence_before_the_next_word_goes_along() {
    let says = vec![sentence(&[], &[(10, "打开")], (200, "打开")), sentence(&[], &[(10, "浏览器")], (200, "浏览器"))];
    let (url, mut sent) = pretend(vec![says], 9).await;
    let e = ear("short-pause", &url);
    let told = e.hears([quiet(1.0), service::speech(1.0), quiet(0.24), service::speech(1.0), quiet(1.6)].concat()).await;
    assert_eq!(words(&told).into_iter().filter(|w| !matches!(*w, "…" | "|" | "closed")).collect::<Vec<_>>(), ["打开", "浏览器"], "{told:?}");
    let long: Vec<f64> = std::iter::from_fn(|| sent.try_recv().ok()).filter_map(|v| v["sentence"].as_f64()).map(|s| s / audio::RATE as f64).collect();
    // 0.2 s of silence on each side; without the pause only the last 0.08 s of it came before the word
    assert!(long.len() == 2 && (1.32..1.45).contains(&long[1]), "{long:?}");
}

#[tokio::test]
async fn a_line_that_breaks_loses_no_word_and_brings_none_twice() {
    let broken = Sentence { during: vec![(300, "打开")], after: vec![], all: None };
    let (url, mut sent) = pretend(vec![vec![broken], vec![sentence(&[], &[(10, "打开"), (30, "浏览器")], (200, "打开浏览器"))]], 9).await;
    let e = ear("breaks", &url);
    let told = e.hears([quiet(0.6), service::speech(1.0), quiet(1.6)].concat()).await;
    assert_eq!(words(&told).into_iter().filter(|w| !matches!(*w, "…" | "|")).collect::<Vec<_>>(), ["打开", "浏览器", "closed"], "{told:?}");
    let all: Vec<_> = std::iter::from_fn(|| sent.try_recv().ok()).filter_map(|v| v["sentence"].as_u64()).collect();
    assert!(all.len() == 2 && all[0] == all[1], "all of it once more: {all:?}");
}

#[tokio::test]
async fn names_that_are_refused_are_left_out() {
    let (url, mut sent) = pretend(vec![vec![], vec![sentence(&[], &[(10, "你好")], (100, "你好"))]], 0).await;
    let e = ear("names", &url);
    let told = e.hears([quiet(1.0), service::speech(0.6), quiet(1.0)].concat()).await;
    assert_eq!(words(&told), ["…", "你好", "|", "closed"], "{told:?}");
    let names = |v: Value| v["session"]["audio"]["input"]["transcription"]["keywords"].is_array();
    assert!(names(sent.recv().await.unwrap()) && !names(sent.recv().await.unwrap()));
}

#[tokio::test]
async fn where_no_line_gets_through_it_is_written_down_at_the_pauses() {
    // it answers questions, but knows nothing of lines
    let (url, _sent) = service::stand_in(|_, _| (200, json!({"text": "打开浏览器。"}).to_string())).await;
    let e = ear("no-line", &url);
    let told = e.hears([quiet(0.4), service::speech(1.0), quiet(2.0), service::speech(0.6), quiet(1.2)].concat()).await;
    let w = words(&told);
    assert!(w.contains(&"letters false") && w.iter().filter(|w| **w == "打开浏览器。").count() == 2, "{told:?}");
}

/// Everything that is heard is written down along, and a model of OpenAI is at work.
fn open(name: &str) -> Rig {
    let mut r = rig(name);
    let to = crate::config::Transcribe { streaming_model: "m-live".into(), ..service::to(Api::OpenAi, "http://127.0.0.1:9/") };
    r.a.hearing = Hearing::Open(Ears::Writer(Arc::new(Transcriber::new(to, Key::fake("k")).unwrap())));
    r.a.letters = true;
    r.a.deaf_until -= Duration::from_secs(60);
    r
}

fn nothing_to_do() -> Action {
    Action::Wait { on: WaitFor::User }
}

impl Rig {
    /// A sentence, bit by bit; it began half a second ago.
    fn letters(&mut self, bits: &[&str]) -> Instant {
        let now = Instant::now();
        let began = now - Duration::from_millis(500);
        self.a.on_listen(ListenEv::Coming(true));
        for b in bits {
            self.a.on_listen(ListenEv::Words { text: b.to_string(), began, ended: now, more: true });
            self.a.on_tick();
        }
        now
    }
    fn pause(&mut self, ended: Instant) {
        self.a.on_listen(ListenEv::Coming(false));
        self.a.on_listen(ListenEv::Pause(ended));
        self.a.on_tick();
    }
    /// What is in the log of this run.
    fn kept(&self) -> String {
        std::fs::read_to_string(std::fs::read_dir(&self.dir).unwrap().filter_map(|f| f.ok()).map(|f| f.path()).find(|p| p.extension().is_some_and(|e| e == "jsonl") && !p.ends_with("costs.jsonl")).unwrap()).unwrap()
    }
    /// All of a sentence and the pause after it, a while after the last one.
    fn sentence(&mut self, text: &str) {
        self.a.task.last_heard -= Duration::from_secs(2);
        let ended = self.letters(&[text]);
        self.pause(ended);
        self.a.on_listen(ListenEv::Closed);
    }
}

#[tokio::test]
async fn the_model_is_asked_at_the_pause_and_again_if_a_word_comes_late() {
    let mut r = open("letters-ask");
    let ended = r.letters(&["打开", "浏览"]);
    assert_eq!((r.asked(), r.a.task.heard.as_str()), (None, "打开浏览"), "not with every letter");
    r.pause(ended);
    assert_eq!((r.asked(), looking(&r)), (Some("speech"), 1), "nobody waits any longer");
    r.a.on_tick();
    assert_eq!(looking(&r), 1);
    let first = r.flight();
    r.a.on_listen(ListenEv::Coming(true));
    r.a.on_listen(ListenEv::Words { text: "器".into(), began: ended - Duration::from_millis(500), ended, more: true });
    r.pause(ended);
    assert_eq!((r.a.task.heard.as_str(), looking(&r)), ("打开浏览器", 2));
    let id = r.flight();
    assert_ne!(id, first);
    r.answers(id, vec![Action::OpenApp { name: "Google Chrome".into() }]);
    assert_eq!(r.presses().len(), 1);
    r.answers(first, vec![nothing_to_do()]);
    // two sentences do not run into one another
    let mut r = open("letters-two");
    let ended = r.letters(&["打开浏览器"]);
    r.pause(ended);
    r.a.on_listen(ListenEv::Words { text: "查一下天气".into(), began: ended + Duration::from_millis(300), ended: ended + Duration::from_millis(900), more: true });
    assert_eq!(r.a.task.heard, "打开浏览器，查一下天气");
}

#[tokio::test]
async fn among_people_who_talk_to_each_other_it_is_asked_less_often() {
    let mut r = open("letters-talk");
    let works = |r: &Rig| r.a.bar().is_some_and(|b| b.stop);
    for (i, s) in ["他昨天就到了", "我妈说的", "真的假的"].into_iter().enumerate() {
        r.sentence(s);
        assert_eq!(r.asked(), Some("speech"), "{i}");
        assert!(works(&r), "whoever has asked for something sees that it was heard");
        let id = r.flight();
        r.answers(id, vec![nothing_to_do()]);
        assert!(r.a.among_others() == (i == 2), "one answer like that also comes after half a sentence");
    }
    assert!(!r.a.task.engaged);
    r.sentence("那明天再说吧");
    assert_eq!(r.asked(), None);
    r.silence(800);
    assert_eq!(r.asked(), Some("silence"), "but every sentence is seen by the model");
    assert!(!works(&r), "nothing comes and goes on the screen with the talk of others");
    let id = r.flight();
    r.answers(id, vec![Action::OpenApp { name: "记事本".into() }]);
    assert!(!r.a.among_others() && r.presses().len() == 1);
    // as if nothing had been
    r.done(true);
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    r.sentence("再打开计算器");
    assert_eq!(r.asked(), Some("speech"));
    let id = r.flight();
    r.answers(id, vec![nothing_to_do()]);
    let kept = r.kept();
    assert_eq!(kept.matches("\"nothing_to_do\"").count(), 4, "it can be counted afterwards");
}

/// 这个按钮按下去，就是把上面的图放大的意思吗: with a short pause in the middle there used to be two answers within two seconds.
#[tokio::test]
async fn half_a_sentence_gets_no_answer_while_the_rest_is_being_said() {
    let reply = |text: &str| Action::Reply { near: None, look: Look::default(), stay: Stay::Long, text: text.into(), finished: true };
    let shown = |r: &Rig| r.a.ink.watch.seen().marks.len();
    let mut r = open("letters-half");
    let ended = r.letters(&["这个按钮按下去"]);
    r.pause(ended);
    let first = r.flight();
    r.letters(&["，就是把"]);
    r.a.on_model(first, (1920, 1080), ModelEv::Growing { action: reply("是") });
    assert!(r.a.marking.is_none(), "not a letter of it");
    r.answers(first, vec![reply("是，会变大")]);
    assert!(shown(&r) == 0 && r.a.task.finished.is_none() && r.kept().contains("half_a_sentence"));
    let ended = r.letters(&["上面的图放大的意思吗"]);
    r.pause(ended);
    let id = r.flight();
    r.answers(id, vec![reply("是的，图会放大一倍")]);
    assert_eq!(shown(&r), 1, "and to all of it there is one");
    // The last word is written down late, but nobody speaks any more: the answer does not wait, and the model hears in which order that was
    let mut r = open("letters-tail");
    let ended = r.letters(&["这张图还没有存下来"]);
    r.pause(ended);
    let id = r.flight();
    let ended = r.letters(&["对吧"]);
    r.pause(ended);
    r.answers(id, vec![reply("存下来了")]);
    assert_eq!(shown(&r), 1);
    let t = &r.a.task;
    let told = t.story(&t.lines(true, |_, _| false));
    assert!(told.contains(&format!("{TAIL} ，对吧")) && !told.contains("Since then"), "{told}");
}

/// Whoever says something else while the question is on the screen has not said yes, no matter whom it was for: nothing is sent, and the model
/// reads what it was. If it was only talk, it asks once more.
#[tokio::test]
async fn talk_sends_nothing_and_the_model_may_ask_again() {
    let mut r = open("letters-confirm");
    for s in ["他说得对", "这一条也是", "这个是真的"] {
        r.sentence(s);
        let id = r.flight();
        r.answers(id, vec![nothing_to_do()]);
    }
    assert!(r.a.among_others());
    r.sentence("把这封信发出去");
    r.silence(800);
    let send = || vec![Action::AskConfirm { what: "发送邮件".into(), then: vec![Action::Click { x: 300, y: 100 }] }];
    let id = r.flight();
    r.answers(id, send());
    assert!(r.a.confirm.is_some() && !r.a.among_others(), "whoever is asked has been talking to us");
    r.sentence("发送以后对方就能看到了");
    r.silence(1000);
    assert!(r.a.confirm.is_none() && r.presses().is_empty() && r.asked() == Some("speech"));
    let id = r.flight();
    r.answers(id, send());
    assert!(r.a.confirm.is_some() && r.presses().is_empty());
    r.sentence("确认");
    r.silence(1000);
    assert_eq!(r.presses(), ["click(300, 100)"]);
}

/// A few remarks with nothing to do in them, right after something was done, and then what is wanted.
#[tokio::test]
async fn what_is_wanted_after_a_few_remarks_is_not_lost() {
    let mut r = open("letters-remarks");
    r.sentence("打开第一条");
    let id = r.flight();
    r.answers(id, vec![Action::Click { x: 100, y: 100 }]);
    r.done(true);
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    assert!(r.a.task.finished.is_some() && r.a.stands_by());
    r.presses();
    for s in ["他说得对", "这一条也是", "这个是真的"] {
        r.sentence(s);
        let id = r.flight();
        r.answers(id, vec![nothing_to_do()]);
    }
    assert!(r.a.among_others());
    // it is over, nobody stands by for it any more, and it is not cleared away yet
    (r.a.task.finished, r.a.task.vain) = (Some(Instant::now()), (IN_VAIN, r.a.task.heard.len()));
    r.sentence("给它加上标签");
    r.silence(800);
    assert_eq!(r.asked(), Some("silence"));
    let id = r.flight();
    r.answers(id, vec![Action::Click { x: 300, y: 100 }]);
    assert_eq!(r.presses().len(), 1);
    // the answer to half a sentence says nothing about the whole of it
    let mut r = open("letters-half");
    for _ in 0..3 {
        r.a.task.last_heard -= Duration::from_secs(2);
        let ended = r.letters(&["翻到"]);
        r.pause(ended);
        let id = r.flight();
        r.letters(&["最下面"]);
        r.answers(id, vec![nothing_to_do()]);
        r.a.drop_flights(|_| true);
    }
    assert!(!r.a.among_others());
    // what is done in the middle of a sentence shows as well that it is for us
    let mut r = open("letters-middle");
    for s in ["他说得对", "这一条也是"] {
        r.sentence(s);
        let id = r.flight();
        r.answers(id, vec![nothing_to_do()]);
    }
    r.a.task.last_heard -= Duration::from_secs(2);
    r.letters(&["打开第一条，然后"]);
    r.a.ask(Reason::Meanwhile);
    let id = r.flight();
    r.answers(id, vec![Action::Click { x: 100, y: 100 }]);
    r.done(true);
    r.a.drop_flights(|_| true);
    r.sentence("这个是真的");
    let id = r.flight();
    r.answers(id, vec![nothing_to_do()]);
    assert!(!r.a.among_others(), "counted from the beginning again");
}

/// 好了，继续刚才那个: whoever breathes after the first two letters has not ended anything.
#[tokio::test]
async fn that_will_do_is_for_the_model_to_understand() {
    let mut r = open("letters-over");
    r.sentence("把模型修好");
    let id = r.flight();
    r.answers(id, vec![Action::Click { x: 100, y: 100 }]);
    r.done(true);
    let id = r.flight();
    r.answers(id, vec![Action::Done]);
    let task = r.a.task.id;
    r.sentence("好了");
    r.silence(600);
    assert_eq!(r.a.task.id, task, "nobody ends it because of these letters");
    assert_eq!(r.asked(), Some("speech"));
    let ended = r.letters(&["继续刚才那个"]);
    r.pause(ended);
    assert!(r.a.task.id == task && r.a.task.heard.ends_with("好了，继续刚才那个"), "{}", r.a.task.heard);
    let id = r.flight();
    assert_eq!(r.a.flights[&id].known.heard, r.a.task.heard.len(), "the model hears both");
    r.answers(id, vec![Action::Click { x: 300, y: 100 }]);
    assert!(r.a.task.finished.is_none(), "and it goes on");
}

#[tokio::test]
async fn a_yes_counts_only_when_no_letter_can_follow() {
    let ask = |name: &str| {
        let mut r = open(name);
        r.sentence("把这条发给他");
        let id = r.flight();
        r.answers(id, vec![Action::AskConfirm { what: "发送消息".into(), then: vec![click(100, 100)] }]);
        assert!(r.a.confirm.is_some());
        r.a.task.last_heard -= Duration::from_secs(3);
        r
    };
    let mut r = ask("letters-yes");
    let ended = r.letters(&["确认"]);
    r.pause(ended);
    r.silence(600);
    assert!(r.a.confirm.is_some() && r.presses().is_empty(), "it may still go on: 确认一下再发");
    r.a.on_listen(ListenEv::Closed);
    r.a.on_tick();
    assert!(r.a.confirm.is_none());
    assert_eq!(r.presses(), ["click(100, 100)"]);
    // all else is for the model to understand
    let mut r = ask("letters-no");
    let ended = r.letters(&["不要"]);
    r.pause(ended);
    r.a.on_listen(ListenEv::Closed);
    r.silence(1000);
    assert!(r.a.confirm.is_none() && r.presses().is_empty() && r.asked() == Some("speech"));
}

#[tokio::test]
async fn the_hand_goes_on_while_new_words_are_asked_about() {
    let mut r = open("letters-row");
    r.sentence("把这三个都点一遍");
    let id = r.flight();
    r.answers(id, vec![click(100, 100), click(300, 100), click(500, 100)]);
    assert_eq!(r.presses(), ["click(100, 100)"]);
    r.sentence("帮我打开记事本");
    assert_eq!(r.asked(), Some("in between"), "at once, beside the row");
    r.hands_done(true);
    assert_eq!(r.presses(), ["click(300, 100)"], "nothing stands still");
    let id = r.flight();
    r.answers(id, vec![Action::OpenApp { name: "记事本".into() }]);
    r.hands_done(true);
    assert_eq!(r.presses(), ["open_app(\"记事本\")"]);
}

/// From the microphone to the question, with everything in between as it is in the program.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fraction_of_a_second_after_the_voice_the_model_is_asked() {
    let (url, _sent) = pretend(vec![vec![sentence(&[(400, "打开")], &[(20, "浏览器")], (500, "打开浏览器。"))]], 9).await;
    let mut r = open("letters-whole");
    let to = crate::config::Transcribe { streaming_model: "m-live".into(), ..service::to(Api::OpenAi, &url) };
    r.a.hearing = Hearing::Open(Ears::Writer(Arc::new(Transcriber::new(to, Key::fake("k")).unwrap())));
    r.a.letters = false;
    let (tx, rx) = mpsc::unbounded_channel();
    r.a.open_ears(1, rx);
    assert!(r.a.word_by_word());
    // nobody films a screen here, so there is only the picture from before
    r.a.fresh = None;
    let t0 = Instant::now();
    tokio::spawn(async move {
        // the voice is over after 2 s
        for (i, c) in [quiet(1.0), service::speech(1.0), quiet(3.0)].concat().chunks_exact(audio::CHUNK).enumerate() {
            tokio::time::sleep_until((t0 + Duration::from_millis(40) * i as u32).into()).await;
            let _ = tx.send(c.to_vec());
        }
    });
    let mut asked = None;
    while t0.elapsed() < Duration::from_secs(4) {
        tokio::time::sleep(Duration::from_millis(5)).await;
        while let Ok(e) = r._ev.try_recv() {
            r.a.on(e);
        }
        r.a.on_tick();
        if asked.is_none() && r.asked().is_some() {
            asked = Some((t0.elapsed().as_millis() as u64, r.a.task.heard.clone(), looking(&r)));
        }
    }
    let (at, heard, in_flight) = asked.unwrap_or_else(|| panic!("nobody was asked: {}", r.kept()));
    assert_eq!((heard.as_str(), in_flight), ("打开浏览器", 1), "at {at} ms");
    assert!((2200..2700).contains(&at), "{at}");
    assert!(r.a.written, "and later on it is certain");
}

#[tokio::test]
async fn the_words_are_written_along_and_the_model_is_told_so() {
    let dir = std::env::temp_dir().join(format!("sayhand-letters-file-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let read = |s: &str| {
        std::fs::write(dir.join("settings.toml"), s).unwrap();
        crate::config::Config::load(&dir.join("settings.toml"), None, None).unwrap()
    };
    let c = read("[hear]\nby = \"openai\"\nalways = true\n[live]\nmodel = \"\"");
    assert!(c.duplex().is_none() && !c.whole());
    let by = Transcriber::new(c.transcriber().unwrap().unwrap(), Key::fake("k")).unwrap();
    let r = rig("letters-config");
    assert!(by.word_by_word(&r.a.ledger).is_some());
    let deepseek = read("[hear]\nby = \"deepseek\"\nalways = true");
    assert!(!deepseek.whole() && Transcriber::new(deepseek.transcriber().unwrap().unwrap(), Key::fake("k")).unwrap().word_by_word(&r.a.ledger).is_none(), "that one needs the pauses");
    let held = read("[hear]\nby = \"openai\"\nalways = false\n[live]\nmodel = \"\"");
    assert!(held.whole());
    let live = read("[hear]\nby = \"openai\"\nalways = true");
    assert!(live.duplex().is_some() && !live.whole());
    let p = crate::prompts::Prompts::of(Api::OpenAi);
    // whoever writes it down, the model is told the same
    assert_eq!(p.main(Case::of(&c)), p.main(Case::of(&live)));
    assert_ne!(p.main(Case::of(&c)), p.main(Case::of(&held)));
}
