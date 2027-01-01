//! What becomes of the sound and of the letters; the times are those measured with the real service.
use super::*;
use crate::config::Budget;
use crate::transcriber::tests::speech;
use crate::voice::tests::noise;

const ROOM: i16 = 40;
const RESPOND: Duration = Duration::from_millis(300);

fn names(all: &[ListenEv]) -> Vec<&'static str> {
    all.iter().map(|e| match e {
        ListenEv::Up { .. } => "up",
        ListenEv::Words { .. } => "words",
        ListenEv::Coming(true) => "…",
        ListenEv::Coming(false) => "quiet",
        ListenEv::Pause(_) => "|",
        ListenEv::Closed => "closed",
        ListenEv::Down { error: None } => "over",
        _ => "?",
    }).collect()
}

/// A session in which nothing is late. `letters`: when they come, and up to where in the sound they go, both in ms. Back comes what is said
/// about it, and when.
fn told(sound: &[i16], letters: &[(u64, u64)]) -> Vec<(u64, &'static str)> {
    told_after(RESPOND, sound, letters)
}

fn told_after(respond: Duration, sound: &[i16], letters: &[(u64, u64)]) -> Vec<(u64, &'static str)> {
    let t0 = Instant::now();
    let (mut ear, mut out, ms) = (Ear::new(t0, respond), vec![], Duration::from_millis);
    let mut letters = VecDeque::from(letters.to_vec());
    for (i, c) in sound.chunks_exact(CHUNK).enumerate() {
        // 40 ms are there once they are over
        let (from, to) = (i as u64 * 40, (i as u64 + 1) * 40);
        ear.sound(c, t0 + ms(to), true);
        for at in (from + 1..=to).step_by(10) {
            while let Some(l) = letters.pop_front_if(|l| l.0 <= at) {
                ear.letters(l.1, t0 + ms(at));
            }
            out.extend(names(&ear.news(t0 + ms(at))).into_iter().map(|n| (at, n)));
        }
    }
    out
}

fn when(all: &[(u64, &'static str)], what: &str) -> Vec<u64> {
    all.iter().filter(|a| a.1 == what).map(|a| a.0).collect()
}

#[test]
fn it_is_known_when_nothing_more_can_follow() {
    // spoken from 0.4 to 1.4 s
    let sound = [noise(0.4, ROOM), speech(1.0), noise(3.0, ROOM)].concat();
    // the last word was written down when 1.85 s had been heard, and is here at 2.3 s
    let all = told(&sound, &[(1200, 800), (2300, 1850)]);
    let (quiet, pause, closed) = (when(&all, "quiet"), when(&all, "|"), when(&all, "closed"));
    assert!(quiet == pause && quiet.len() == 1 && (2400..2460).contains(&quiet[0]), "{all:?}");
    assert!(closed.len() == 1 && (2660..2760).contains(&closed[0]), "{all:?}");
    // letters that go only up to the end of the voice may not be the last ones, so they are waited for as long as it can take
    let all = told(&sound, &[(1200, 800), (1700, 1400)]);
    assert!((2460..2560).contains(&when(&all, "|")[0]), "{all:?}");
    // a cough
    let all = told(&sound, &[]);
    assert_eq!((when(&all, "|").len(), when(&all, "closed").len()), (0, 1), "{all:?}");
    assert!((2860..2960).contains(&when(&all, "quiet")[0]), "{all:?}");
}

#[test]
fn whoever_wants_to_be_waited_for_is() {
    // spoken from 0.4 to 1.4 s, and again from 2.4 s on: with two seconds that was no end
    let sound = [noise(0.4, ROOM), speech(1.0), noise(1.0, ROOM), speech(1.0), noise(4.0, ROOM)].concat();
    let letters = [(2300, 1850), (4300, 3850)];
    let pause = |ms| when(&told_after(Duration::from_millis(ms), &sound, &letters), "|");
    assert_eq!((pause(200), pause(300).len()), (pause(300), 2), "sooner than Live writes it down nobody can be");
    let late = pause(2000);
    assert!(late.len() == 1 && (5400..5500).contains(&late[0]), "{late:?}");
}

#[test]
fn a_last_word_that_comes_late_is_a_reason_to_look_again() {
    let sound = [noise(0.4, ROOM), speech(1.0), noise(3.0, ROOM)].concat();
    let all = told(&sound, &[(2300, 1750), (2600, 2000)]);
    assert_eq!(all.iter().map(|a| a.1).collect::<Vec<_>>(), ["…", "quiet", "|", "…", "quiet", "|", "closed"], "{all:?}");
}

#[test]
fn a_short_stop_is_no_end() {
    // 0.3 s between two halves, and the first of them is written down while the second is being said
    let sound = [noise(0.4, ROOM), speech(1.0), noise(0.3, ROOM), speech(1.0), noise(3.0, ROOM)].concat();
    let all = told(&sound, &[(2300, 1850), (3600, 3150)]);
    let pause = when(&all, "|");
    assert!(pause.len() == 1 && (3680..3780).contains(&pause[0]), "{all:?}");
}

#[test]
fn letters_count_also_if_nobody_was_noticed() {
    let all = told(&noise(4.0, ROOM), &[(1000, 500), (1200, 700)]);
    let pause = when(&all, "|");
    assert!(pause.len() == 1 && (1680..1780).contains(&pause[0]), "half a second after the last of them: {all:?}");
    assert_eq!(all.last().unwrap().1, "closed");
}

/// What was said before the session was there goes to Live at once, and it still listens no faster than people speak.
#[test]
fn what_had_to_wait_is_waited_for() {
    let (t0, ms) = (Instant::now(), Duration::from_millis);
    let mut ear = Ear::new(t0, RESPOND);
    // two seconds of it, spoken until 0.4 s before the session began
    let sound = [noise(0.4, ROOM), speech(1.2), noise(0.4, ROOM)].concat();
    let all: Vec<_> = sound.chunks_exact(CHUNK).collect();
    for (i, c) in all.iter().enumerate() {
        ear.sound(c, t0 - ms((all.len() - 1 - i) as u64 * 40), true);
    }
    let _ = ear.news(t0);
    assert!(ear.news(t0 + ms(1600 + 800)).is_empty(), "Live has heard the end of it only after 1.6 s");
    ear.letters(1600 + 450, t0 + ms(1600 + 900));
    assert_eq!(names(&ear.news(t0 + ms(1600 + 900 + 130))), ["quiet", "|"]);
}

#[test]
fn what_had_to_wait_is_made_up_for_in_the_pauses() {
    let (talk, still) = (vec![5000i16; CHUNK], vec![40i16; CHUNK]);
    let mut late = Late { chunks: 20, quiet: 0 };
    let mut heard = |c: &Vec<i16>, n: usize| (0..n).filter(|_| !late.leaves_out(c)).count();
    assert_eq!(heard(&talk, 30), 30, "nothing that is said is left out");
    assert_eq!(heard(&still, 4), 4, "nor is a short pause");
    assert_eq!((heard(&talk, 10), heard(&still, 15)), (10, 5));
    assert_eq!((heard(&talk, 10), heard(&still, 30)), (10, 20), "and then it has caught up");
    assert_eq!(heard(&still, 100), 100);
}

/// A whole session against a stand-in on this PC.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_from_the_first_word_to_the_bill() {
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", server.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let (s, _) = server.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(s).await.unwrap();
        let (mut asked, mut heard, mut others) = (Value::Null, 0, vec![]);
        while let Some(Ok(m)) = ws.next().await {
            let Message::Text(t) = m else { continue };
            let e: Value = serde_json::from_str(&t).unwrap();
            let mut say = vec![];
            match e["type"].as_str().unwrap() {
                "session.start" => {
                    asked = e["session"].clone();
                    // whoever speaks already has to wait for that
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    say.push(json!({"type": "session.started"}));
                }
                "session.input_audio.append" => {
                    heard += 40;
                    if heard == 1200 {
                        say.push(json!({"type": "session.input_transcript.delta", "event_id": "a", "delta": "打开", "end_ms": 1000}));
                        say.push(json!({"type": "session.delegation.created", "delegation": {"id": "d"}}));
                    }
                    if heard == 2200 {
                        say.push(json!({"type": "session.input_transcript.delta", "event_id": "b", "delta": "记事本", "end_ms": 1900}));
                    }
                }
                "session.close" => {
                    say.push(json!({"type": "session.closed", "usage": {"seconds": 60.0}}));
                    others.push("close".to_string());
                }
                kind => others.push(kind.to_string()),
            }
            for v in say {
                ws.send(Message::text(v.to_string())).await.unwrap();
            }
        }
        (asked, others)
    });
    let dir = std::env::temp_dir().join(format!("sayhand-listener-{}", std::process::id()));
    let log = Log::open(&dir, true).unwrap();
    let ledger = Ledger::open(&dir.join("costs.jsonl"), Budget { daily_usd: 1.0, total_usd: 0.0, ..Default::default() }, Default::default()).unwrap();
    let ((tx, rx), (out, mut got)) = (mpsc::unbounded_channel(), mpsc::unbounded_channel());
    let live = Arc::new(Listener { model: "live".into(), url, key: Key::fake("secret-key") });
    let run = tokio::spawn(live.listen(rx, RESPOND, ledger.clone(), log, move |e| drop(out.send(e))));
    // as a microphone does, however late somebody comes to it
    let mut clock = tokio::time::interval(Duration::from_millis(40));
    for c in [noise(0.4, ROOM), speech(1.0), noise(1.8, ROOM)].concat().chunks_exact(CHUNK) {
        clock.tick().await;
        tx.send(c.to_vec()).unwrap();
    }
    drop(tx);
    run.await.unwrap();
    let mut all = vec![];
    while let Some(e) = got.recv().await {
        all.push(e);
    }
    let words: String = all.iter().filter_map(|e| if let ListenEv::Words { text, .. } = e { Some(text.as_str()) } else { None }).collect();
    assert_eq!(words, "打开记事本");
    assert_eq!(names(&all), ["up", "…", "words", "words", "quiet", "|", "closed", "over"]);
    let (asked, others) = peer.await.unwrap();
    assert!(asked["triggers"].is_null() && asked["audio"]["format"]["rate"] == RATE && !asked.to_string().contains("secret"), "it is asked nothing: {asked}");
    assert_eq!(others, ["session.thinking.append", "close"]);
    assert!((ledger.spent().0 - LIVE_PER_MIN).abs() < 1e-6, "the minute the server has counted: {:?}", ledger.spent());
    let _ = std::fs::remove_dir_all(&dir);
}
