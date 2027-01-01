//! Live macOS hardware acceptance test for M1 (hands and feet).
//! Run with: `cargo test m1_live_acceptance -- --ignored --nocapture`

use crate::action::Action;
use crate::annotate::Ink;
use crate::config::Speed;
use crate::displays::View;
use crate::executor::{Basis, Executor, Grip, Job, Kind, Next, Outcome};
use crate::frame::{FrameStore, Settle};
use crate::input::RealInput;
use crate::input_hook::{Core, GuardEv, Touch};
use crate::keys::Combo;
use crate::macos::{bridge, input as mac_input, keys as mac_keys, permissions, start_menu};
use crate::overlay::Tip;
use crate::pointer_lease::Lease;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn wait_for_frame(store: &FrameStore, after: Option<Instant>, timeout: Duration) -> Arc<crate::frame::Frame> {
    let t0 = Instant::now();
    loop {
        if let Some(f) = store.latest()
            && after.is_none_or(|t| f.at > t)
        {
            return f;
        }
        assert!(t0.elapsed() < timeout, "timed out waiting for ScreenCaptureKit frame");
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn non_blank_ratio(bgra: &[u8]) -> f64 {
    let mut non_zero = 0usize;
    let total = (bgra.len() / 4).max(1);
    for px in bgra.as_chunks::<4>().0.iter().step_by(17) {
        if px[0] > 4 || px[1] > 4 || px[2] > 4 {
            non_zero += 1;
        }
    }
    non_zero as f64 / (total.div_ceil(17)).max(1) as f64
}

fn textedit_running() -> bool {
    Command::new("pgrep")
        .args(["-x", "TextEdit"])
        .status()
        .is_ok_and(|s| s.success())
}

fn textedit_front_text() -> String {
    let out = Command::new("osascript")
        .args(["-e", r#"tell application "TextEdit" to get text of front document"#])
        .output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        Ok(o) => format!("<osascript err: {}>", String::from_utf8_lossy(&o.stderr).trim()),
        Err(e) => format!("<osascript spawn err: {e}>"),
    }
}

#[test]
#[ignore = "real-machine M1 acceptance: captures screen, opens TextEdit, injects input, tests takeover"]
fn m1_live_acceptance() {
    let out_dir = PathBuf::from(
        std::env::var("SAYHAND_M1_OUT")
            .unwrap_or_else(|_| "/Users/aplier/.gemini/antigravity/brain/40104198-da2a-49cd-8e0c-928768d90bf4/scratch".into()),
    );
    std::fs::create_dir_all(&out_dir).expect("create output dir");

    // 1. Permissions
    let perms = permissions::check();
    println!("[M1] permissions: {:?}", perms.format_lines());
    assert!(perms.screen_capture, "missing Screen Recording permission");
    assert!(perms.accessibility, "missing Accessibility permission");

    // 2. App scan & Chinese mapping (verify both 备忘录 and 文本编辑 without opening private Notes)
    let apps = start_menu::programs().expect("scan applications");
    println!("[M1] scanned {} apps", apps.len());
    assert!(apps.iter().any(|n| n == "备忘录" || n == "Notes"), "missing Notes");
    assert!(apps.iter().any(|n| n == "文本编辑" || n == "TextEdit"), "missing TextEdit");
    let notes_path = start_menu::resolve_app("备忘录").expect("resolve 备忘录");
    let textedit_path = start_menu::resolve_app("文本编辑").expect("resolve 文本编辑");
    println!("[M1] resolved 备忘录 -> {}", notes_path.display());
    println!("[M1] resolved 文本编辑 -> {}", textedit_path.display());
    assert!(notes_path.ends_with("Notes.app"));
    assert!(textedit_path.ends_with("TextEdit.app"));

    // 3. Displays & ScreenCaptureKit capture
    let all_displays = crate::displays::list();
    assert!(!all_displays.is_empty(), "no displays found");
    println!("[M1] displays: {:?}", all_displays);
    let view = Arc::new(View::new(all_displays.clone(), 0));
    let store = Arc::new(FrameStore::default());
    let _cap = crate::capture::start(store.clone(), 30, view.clone());

    let before = wait_for_frame(&store, None, Duration::from_secs(5));
    let active_d = all_displays[before.display];
    assert_eq!((before.w, before.h), (active_d.w, active_d.h), "frame size must match logical display points");
    let ratio = non_blank_ratio(&before.bgra);
    println!("[M1] before frame: {}x{} at ({}, {}) display={}, non_blank={:.3}", before.w, before.h, before.x, before.y, before.display, ratio);
    assert!(ratio > 0.05, "captured frame appears blank (ratio={ratio})");
    let before_png = out_dir.join("m1-before.png");
    before.save(&before_png).expect("save m1-before.png");
    println!("[M1] saved {}", before_png.display());

    // 4. CGEventTap listener + Executor (practice = false, real --execute path)
    let generation = Arc::new(AtomicU64::new(1));
    let events: Arc<Mutex<Vec<(Instant, GuardEv)>>> = Arc::new(Mutex::new(vec![]));
    let ev_sink = events.clone();
    let ink = Ink::unseen(|_| ());
    let lease = Arc::new(Lease::default());
    let core = Core::new(
        Combo::parse("ctrl+alt+shift+f9").unwrap(),
        Combo::parse("ctrl+alt+shift+enter").unwrap(),
        lease.clone(),
        ink.watch.clone(),
        Default::default(),
    );
    let _hooks = crate::input_hook::start(core, generation.clone(), move |g| {
        ev_sink.lock().unwrap().push((Instant::now(), g));
    })
    .expect("start CGEventTap");

    let next = Arc::new(Next::default());
    let exec = Executor {
        body: Box::new(RealInput::default()),
        tip: Tip::default(),
        marks: ink.watch.clone(),
        lease: lease.clone(),
        still: Duration::from_millis(50),
        patience: Duration::from_millis(500),
        store: store.clone(),
        speed: Speed::Fast,
        paces: crate::executor::Paces::from(&crate::config::Mouse::default()),
        settle: Settle {
            first: Duration::from_millis(350),
            quiet: Duration::from_millis(150),
            max: Duration::from_millis(1000),
        },
        stroke: Duration::from_millis(60),
        generation: generation.clone(),
        reserved: vec![],
        aimed: None,
        practice: false,
        last_press: Instant::now(),
        hurried: false,
        rested: false,
        drifted: false,
        notes: Default::default(),
        letter: 0,
        elsewhere: Box::new(|| false),
        half: false,
        behind: 0,
        next: next.clone(),
        follows: false,
        grip: Grip::default(),
        search: false,
        short: false,
        closer: None,
        look: None,
    };
    let (jtx, jrx) = channel();
    let (otx, orx) = channel::<Outcome>();
    let exec_thread = std::thread::spawn(move || exec.run(jrx, move |o| drop(otx.send(o))));

    let was_running = textedit_running();
    let gen_start = generation.load(Ordering::Relaxed);
    let mut step_id = 1usize;
    let run_step = |action: Action, gen_val: u64, step: &mut usize, follows: bool| -> Outcome {
        let frame = store.latest().expect("latest frame");
        let basis = Basis {
            frame,
            foreground: mac_input::real_foreground(),
            marks: ink.watch.rev(),
            insist: false,
            under: 0,
        };
        let id = *step;
        *step += 1;
        jtx.send(Job::Do { gen_: gen_val, step: id, action, basis, follows, look: None }).unwrap();
        orx.recv_timeout(Duration::from_secs(10)).expect("executor outcome")
    };

    // Open TextEdit via Executor + RealInput::open_app
    let o_open = run_step(Action::OpenApp { name: "文本编辑".into() }, gen_start, &mut step_id, false);
    println!("[M1] OpenApp(文本编辑) -> {:?}", o_open.kind);
    assert!(matches!(o_open.kind, Kind::Done { .. }), "OpenApp failed: {:?}", o_open.kind);
    // Verify TextEdit received focus before sending hotkeys/text.
    let t_focus = Instant::now();
    while t_focus.elapsed() < Duration::from_secs(3) {
        let title = mac_input::real_front_title();
        if title.contains("TextEdit") || title.contains("文本编辑") || title.contains("无标题") || title.contains("Untitled") {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let front_title = mac_input::real_front_title();
    println!("[M1] front title after OpenApp: {front_title:?}");

    // Ensure a fresh empty document window (handle optional Open dialog via Cmd+N)
    let o_new = run_step(Action::Hotkey { keys: "cmd+n".into() }, gen_start, &mut step_id, false);
    println!("[M1] Hotkey(cmd+n) -> {:?}", o_new.kind);
    std::thread::sleep(Duration::from_millis(500));

    // Type English + Chinese via Executor + CGEventKeyboardSetUnicodeString
    let probe_text = "SayHand M1 OK 你好世界";
    let o_type = run_step(Action::Type { text: probe_text.into() }, gen_start, &mut step_id, false);
    println!("[M1] Type -> {:?}", o_type.kind);
    assert!(matches!(o_type.kind, Kind::Done { .. }), "Type failed: {:?}", o_type.kind);

    std::thread::sleep(Duration::from_millis(600));
    let doc_text = textedit_front_text();
    println!("[M1] TextEdit front document text: {doc_text:?}");

    // Capture post-input frame from ScreenCaptureKit and save for visual inspection
    let t_mark = Instant::now();
    let after = wait_for_frame(&store, Some(t_mark - Duration::from_millis(200)), Duration::from_secs(3));
    let textedit_png = out_dir.join("m1-textedit.png");
    after.save(&textedit_png).expect("save m1-textedit.png");
    println!("[M1] saved {}", textedit_png.display());

    // Verify our own injected events NEVER triggered a false user takeover
    let gen_after_exec = generation.load(Ordering::Relaxed);
    println!("[M1] generation before={gen_start}, after executor={gen_after_exec}, events={:?}", events.lock().unwrap().iter().map(|(_, e)| e).collect::<Vec<_>>());
    assert_eq!(gen_after_exec, gen_start, "executor's own TAG_EXECUTOR events must not bump generation");

    // 5a. Real user takeover via untagged (tag = 0) benign key event (F20)
    events.lock().unwrap().clear();
    let gen_pre_takeover = generation.load(Ordering::Relaxed);
    let pause_frame = store.latest().unwrap();
    let t_pause = Instant::now();
    jtx.send(Job::Do {
        gen_: gen_pre_takeover,
        step: step_id,
        action: Action::Pause { ms: 3000 },
        basis: Basis { frame: pause_frame, foreground: mac_input::real_foreground(), marks: ink.watch.rev(), insist: false, under: 0 },
        follows: false,
        look: None,
    })
    .unwrap();
    step_id += 1;
    std::thread::sleep(Duration::from_millis(150));

    let kc_f20 = mac_keys::vk_to_macos(0x83).unwrap();
    let t_inject = Instant::now();
    unsafe {
        assert!(bridge::sh_post_key(kc_f20, true, false, 0, 0), "post untagged F20 down");
        assert!(bridge::sh_post_key(kc_f20, false, false, 0, 0), "post untagged F20 up");
    }
    let o_abort = orx.recv_timeout(Duration::from_secs(2)).expect("pause should abort immediately");
    let abort_elapsed = t_inject.elapsed();
    let pause_elapsed = t_pause.elapsed();
    println!(
        "[M1] takeover(F20) outcome={:?}, abort_latency={:?}, total_pause={:?}, gen {} -> {}, events={:?}",
        o_abort.kind,
        abort_elapsed,
        pause_elapsed,
        gen_pre_takeover,
        generation.load(Ordering::Relaxed),
        events.lock().unwrap().iter().map(|(_, e)| e).collect::<Vec<_>>()
    );
    assert!(matches!(o_abort.kind, Kind::Aborted { .. }), "expected Aborted, got {:?}", o_abort.kind);
    assert!(pause_elapsed < Duration::from_millis(1000), "abort took too long: {pause_elapsed:?}");
    assert!(generation.load(Ordering::Relaxed) > gen_pre_takeover);
    assert!(events.lock().unwrap().iter().any(|(_, e)| matches!(e, GuardEv::Takeover(Touch::Key, _))));

    // 5b. Real double-Esc emergency stop via untagged (tag = 0) Esc x2
    events.lock().unwrap().clear();
    let gen_pre_stop = generation.load(Ordering::Relaxed);
    let pause_frame2 = store.latest().unwrap();
    jtx.send(Job::Do {
        gen_: gen_pre_stop,
        step: step_id,
        action: Action::Pause { ms: 3000 },
        basis: Basis { frame: pause_frame2, foreground: mac_input::real_foreground(), marks: ink.watch.rev(), insist: false, under: 0 },
        follows: false,
        look: None,
    })
    .unwrap();
    std::thread::sleep(Duration::from_millis(150));

    let kc_esc = mac_keys::vk_to_macos(crate::keys::ESC).unwrap();
    let t_esc = Instant::now();
    unsafe {
        assert!(bridge::sh_post_key(kc_esc, true, false, 0, 0));
        assert!(bridge::sh_post_key(kc_esc, false, false, 0, 0));
        std::thread::sleep(Duration::from_millis(80));
        assert!(bridge::sh_post_key(kc_esc, true, false, 0, 0));
        assert!(bridge::sh_post_key(kc_esc, false, false, 0, 0));
    }
    let o_stop = orx.recv_timeout(Duration::from_secs(2)).expect("double-Esc should stop immediately");
    println!(
        "[M1] double-Esc outcome={:?}, latency={:?}, gen {} -> {}, events={:?}",
        o_stop.kind,
        t_esc.elapsed(),
        gen_pre_stop,
        generation.load(Ordering::Relaxed),
        events.lock().unwrap().iter().map(|(_, e)| e).collect::<Vec<_>>()
    );
    assert!(matches!(o_stop.kind, Kind::Aborted { .. }), "expected Aborted on double Esc, got {:?}", o_stop.kind);
    assert!(events.lock().unwrap().iter().any(|(_, e)| matches!(e, GuardEv::Stop)));

    // Clean up executor thread
    drop(jtx);
    let _ = exec_thread.join();

    // Clean up unsaved TextEdit test document
    let _ = Command::new("osascript")
        .args(["-e", r#"tell application "TextEdit" to close every document saving no"#])
        .status();
    if !was_running {
        let _ = Command::new("osascript")
            .args(["-e", r#"tell application "TextEdit" to quit saving no"#])
            .status();
    }

    // Assert TextEdit actually received both English and Chinese text
    assert!(doc_text.contains(probe_text), "TextEdit did not receive expected text! got: {doc_text:?}");
    println!("[M1] ALL LIVE ACCEPTANCE CHECKS PASSED");
}

#[cfg(any())] // v0.4.0 dropped live_rtc/webrtc
#[test]
#[ignore = "real-machine M2 acceptance: cpal mic, opus/webrtc Live, F8/Right-Option CGEventTap, and full voice-to-M1 closed loop"]
fn m2_live_voice_acceptance() {
    use crate::agent::{Agent, Ev, Hearing, Opts, Parts};
    use crate::audio::{self, AudioEv, CHUNK, RATE, Source};
    use crate::auth::Auth;
    use crate::config::{Api, Budget, Config, Price};
    use crate::frame_history::Pages;
    use crate::key::Key;
    use crate::ledger::Ledger;
    use crate::live_rtc;
    use crate::log::Log;
    use crate::prompts::{Case, Prompts};
    use crate::transcriber::{self, Transcriber};
    use crate::vision::Vision;
    use serde_json::json;
    use std::collections::VecDeque;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::mpsc as tokio_mpsc;

    let out_dir = PathBuf::from(
        std::env::var("SAYHAND_M2_OUT")
            .unwrap_or_else(|_| "/Users/aplier/.gemini/antigravity/brain/40104198-da2a-49cd-8e0c-928768d90bf4/scratch".into()),
    );
    std::fs::create_dir_all(&out_dir).expect("create output dir");
    let tmp_dir = std::env::temp_dir().join(format!("sayhand-m2-live-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).expect("create tmp dir");

    let perms = permissions::check();
    println!("[M2] permissions: {:?}", perms.format_lines());
    assert!(perms.microphone, "missing Microphone permission");
    assert!(perms.screen_capture, "missing Screen Recording permission");
    assert!(perms.accessibility, "missing Accessibility permission");

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio runtime");
    rt.block_on(async {
        // ---- Part A: Real cpal CoreAudio microphone capture ----
        let (mic_tx, mut mic_rx) = tokio_mpsc::unbounded_channel();
        let mic_opened = Arc::new(Mutex::new(None::<String>));
        let mic_max_level = Arc::new(Mutex::new(0.0f32));
        let mo = mic_opened.clone();
        let ml = mic_max_level.clone();
        let mic_cap = audio::start(&Source::Mic(String::new()), mic_tx, move |ev| match ev {
            AudioEv::Opened(info) => *mo.lock().unwrap() = Some(info.to_string()),
            AudioEv::Level(l) => {
                let mut g = ml.lock().unwrap();
                *g = g.max(l);
            }
            _ => {}
        })
        .expect("open real cpal microphone");

        let mut got_chunks = 0usize;
        let t_mic = Instant::now();
        while got_chunks < 15 && t_mic.elapsed() < Duration::from_secs(2) {
            if let Ok(Some(chunk)) = tokio::time::timeout(Duration::from_millis(200), mic_rx.recv()).await {
                assert_eq!(chunk.len(), CHUNK, "expected 960 samples per 40ms chunk");
                got_chunks += 1;
            }
        }
        drop(mic_cap);
        let opened_desc = mic_opened.lock().unwrap().clone().expect("AudioEv::Opened");
        let peak_lvl = *mic_max_level.lock().unwrap();
        println!("[M2] Part A cpal mic OK: {opened_desc}, chunks={got_chunks}, peak={peak_lvl:.4}");
        assert!(got_chunks >= 10, "expected >= 10 real mic chunks, got {got_chunks}");

        // ---- Part B: Real opus + openh264 + webrtc Live link with ScreenCaptureKit frame ----
        let all_displays = crate::displays::list();
        assert!(!all_displays.is_empty(), "no displays");
        let view = Arc::new(View::new(all_displays, 0));
        let store = Arc::new(FrameStore::default());
        let cap_b = crate::capture::start(store.clone(), 30, view.clone());
        let first_frame = wait_for_frame(&store, None, Duration::from_secs(5));
        println!("[M2] Part B SCK frame ready: {}x{}", first_frame.w, first_frame.h);

        let (rtc_url, mut rtc_got, _rtc_say) = live_rtc::tests::stand_in().await;
        let mut line = live_rtc::connect(&reqwest::Client::new(), &Key::fake("m2-live"), &rtc_url, json!({}), store.clone())
            .await
            .expect("live_rtc::connect");

        let tone: Vec<i16> = (0..CHUNK).map(|k| ((k as f64 * 0.18).sin() * 12000.0) as i16).collect();
        for _ in 0..15 {
            line.hear(&tone, 0).await.expect("line.hear opus");
        }
        line.send(json!({"type": "m2.ping", "ok": true})).await.expect("line.send datachannel");

        let (mut got_pic, mut got_sound, mut got_event) = (None, 0usize, false);
        let t_rtc = Instant::now();
        while t_rtc.elapsed() < Duration::from_secs(6) && (got_pic.is_none() || got_sound < 5 || !got_event) {
            match tokio::time::timeout(Duration::from_millis(500), rtc_got.recv()).await {
                Ok(Some(live_rtc::tests::Got::Picture(sz, _))) => got_pic = Some(sz),
                Ok(Some(live_rtc::tests::Got::Sound(_))) => got_sound += 1,
                Ok(Some(live_rtc::tests::Got::Event(v))) if v["type"] == "m2.ping" => got_event = true,
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(_) => {}
            }
        }
        drop(line);
        drop(cap_b);
        println!("[M2] Part B WebRTC/Opus/H264 OK: picture={got_pic:?}, opus_sound_packets={got_sound}, datachannel_event={got_event}");
        assert!(got_pic.is_some(), "expected decoded H.264 Picture from real ScreenCaptureKit frame");
        assert!(got_sound >= 5, "expected decoded Opus Sound packets, got {got_sound}");
        assert!(got_event, "expected DataChannel event roundtrip");

        // ---- Part C: Real CGEventTap push-to-talk hotkeys (F8 & Right Option) ----
        for (name, kc, is_mod, flags_down) in [
            ("f8", mac_keys::vk_to_macos(0x77).unwrap(), false, 0u64),
            ("right_option", mac_keys::vk_to_macos(crate::keys::RIGHT_ALT).unwrap(), true, mac_keys::FLAG_ALT | mac_keys::DEV_RALT),
        ] {
            let evs = Arc::new(Mutex::new(vec![]));
            let evs_sink = evs.clone();
            let core = Core::new(
                Combo::parse("ctrl+alt+shift+f9").unwrap(),
                Combo::parse("ctrl+alt+shift+enter").unwrap(),
                Default::default(),
                Ink::unseen(|_| ()).watch.clone(),
                Default::default(),
            )
            .talking_with(crate::keys::to_hold(name));
            let hooks = crate::input_hook::start(core, Arc::new(AtomicU64::new(1)), move |g| {
                evs_sink.lock().unwrap().push(g);
            })
            .expect("start CGEventTap for PTT");
            std::thread::sleep(Duration::from_millis(80));
            unsafe {
                assert!(bridge::sh_post_key(kc, true, is_mod, flags_down, 0), "post {name} down");
                std::thread::sleep(Duration::from_millis(120));
                assert!(bridge::sh_post_key(kc, false, is_mod, 0, 0), "post {name} up");
            }
            let t_wait = Instant::now();
            while t_wait.elapsed() < Duration::from_secs(1) {
                let list = evs.lock().unwrap();
                if list.contains(&GuardEv::Talk(true)) && list.contains(&GuardEv::Talk(false)) {
                    break;
                }
                drop(list);
                std::thread::sleep(Duration::from_millis(20));
            }
            drop(hooks);
            let got = evs.lock().unwrap().clone();
            println!("[M2] Part C PTT({name}) events: {got:?}");
            assert!(got.contains(&GuardEv::Talk(true)), "{name} missing Talk(true): {got:?}");
            assert!(got.contains(&GuardEv::Talk(false)), "{name} missing Talk(false): {got:?}");
        }

        // ---- Part D: Full voice instruction closed loop driving M1 RealInput (--execute) ----
        let wav_path = tmp_dir.join("voice-cmd.wav");
        let wav_bytes = transcriber::wav(&transcriber::tests::speech(1.1), crate::audio::RATE);
        std::fs::write(&wav_path, &wav_bytes).expect("write temp wav");

        let asr_samples = Arc::new(Mutex::new(0usize));
        let asr_samples_srv = asr_samples.clone();
        let (asr_url, _asr_rx) = transcriber::tests::stand_in(move |_, sent| {
            *asr_samples_srv.lock().unwrap() = sent.samples.len();
            (200, r#"{"text":"打开文本编辑，新建文档并输入语音测试成功"}"#.into())
        })
        .await;

        let vision_turns = Arc::new(AtomicU64::new(0));
        let vision_saw_text = Arc::new(Mutex::new(false));
        let vision_saw_img = Arc::new(Mutex::new(false));
        let v_turns = vision_turns.clone();
        let v_text = vision_saw_text.clone();
        let v_img = vision_saw_img.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let vision_url = format!("http://{}/v1", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let (v_turns, v_text, v_img) = (v_turns.clone(), v_text.clone(), v_img.clone());
                tokio::spawn(async move {
                    let mut buf = vec![];
                    let head_end = loop {
                        let n = sock.read_buf(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break p;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..head_end]).to_lowercase();
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0);
                    let total = head_end + 4 + len;
                    while buf.len() < total {
                        if sock.read_buf(&mut buf).await.unwrap_or(0) == 0 {
                            return;
                        }
                    }
                    let body = String::from_utf8_lossy(&buf[head_end + 4..total]);
                    let has_img = body.contains("data:image/jpeg;base64,");
                    if body.contains("打开文本编辑") {
                        *v_text.lock().unwrap() = true;
                    }
                    if has_img {
                        *v_img.lock().unwrap() = true;
                    }
                    let mut sse = String::new();
                    if has_img {
                        let turn = v_turns.fetch_add(1, Ordering::Relaxed);
                        let sse_call = |idx: u32, name: &str, args: serde_json::Value| {
                            let added = json!({
                                "type": "response.output_item.added",
                                "item": {"type": "function_call", "id": format!("fc_{turn}_{idx}"), "call_id": format!("call_{turn}_{idx}"), "name": name}
                            });
                            let done = json!({
                                "type": "response.function_call_arguments.done",
                                "item_id": format!("fc_{turn}_{idx}"),
                                "arguments": args.to_string()
                            });
                            format!("data: {added}\n\ndata: {done}\n\n")
                        };
                        if turn == 0 {
                            sse.push_str(&sse_call(0, "open_app", json!({"name": "文本编辑"})));
                            sse.push_str(&sse_call(1, "pause", json!({"ms": 900})));
                            sse.push_str(&sse_call(2, "hotkey", json!({"keys": "cmd+n"})));
                            sse.push_str(&sse_call(3, "pause", json!({"ms": 400})));
                            sse.push_str(&sse_call(4, "type_text", json!({"text": "SayHand M2 语音闭环 OK"})));
                        } else {
                            sse.push_str(&sse_call(0, "done", json!({})));
                        }
                    }
                    let completed = json!({
                        "type": "response.completed",
                        "response": {"service_tier": "default", "usage": {"input_tokens": 100, "output_tokens": 20}}
                    });
                    sse.push_str(&format!("data: {completed}\n\n"));
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{sse}",
                        sse.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let mut cfg = Config::default();
        cfg.provider.api = Api::OpenAi;
        cfg.provider.url = vision_url;
        cfg.provider.model = "m2-mock".into();
        cfg.provider.live = String::new();
        cfg.model.session = false;
        cfg.hotkeys.talk = "right_option".into();
        cfg.log.dir = tmp_dir.join("logs").to_string_lossy().into_owned();
        cfg.screen.first_change_ms = 250;
        cfg.screen.quiet_ms = 120;
        cfg.screen.max_settle_ms = 800;

        let log = Log::open(&tmp_dir.join("logs"), false).expect("open log");
        let ledger = Ledger::open(&tmp_dir.join("costs.jsonl"), Budget::default(), Price::default()).expect("open ledger");
        let asr_cfg = transcriber::tests::to(Api::OpenAi, &asr_url);
        let transcriber = Arc::new(Transcriber::new(asr_cfg, Key::fake("m2-asr")).expect("transcriber"));
        let hearing = Hearing::Held(Some(transcriber));
        let store_d = Arc::new(FrameStore::default());
        let view_d = Arc::new(View::new(crate::displays::list(), 0));
        let generation = Arc::new(AtomicU64::new(1));
        let (tx, rx) = tokio_mpsc::unbounded_channel();
        let ink = Ink::unseen(|_| ());
        let lease = Arc::new(Lease::default());
        let next = Arc::new(Next::default());
        let tip = Tip::default();

        let exec = Executor {
            body: Box::new(RealInput::default()),
            tip: tip.clone(),
            marks: ink.watch.clone(),
            lease: lease.clone(),
            still: Duration::from_millis(50),
            patience: Duration::from_millis(500),
            store: store_d.clone(),
            speed: Speed::Fast,
        paces: crate::executor::Paces::from(&crate::config::Mouse::default()),
            settle: Settle {
                first: Duration::from_millis(250),
                quiet: Duration::from_millis(120),
                max: Duration::from_millis(800),
            },
            stroke: Duration::from_millis(60),
            generation: generation.clone(),
            reserved: vec![],
            aimed: None,
            practice: false,
            last_press: Instant::now(),
            hurried: false,
            rested: false,
            drifted: false,
            notes: Default::default(),
            letter: 0,
            elsewhere: Box::new(|| false),
            half: false,
            behind: 0,
            next: next.clone(),
            follows: false,
            grip: Grip::default(),
            search: false,
            short: false,
            closer: None,
            look: None,
        };
        let (jtx, jrx) = channel();
        let htx = tx.clone();
        let exec_thread = std::thread::spawn(move || exec.run(jrx, move |o| drop(htx.send(Ev::Executed(o)))));

        let gtx = tx.clone();
        let core_d = Core::new(
            Combo::parse(&cfg.hotkeys.toggle).unwrap(),
            Combo::parse(&cfg.hotkeys.confirm).unwrap(),
            lease,
            ink.watch.clone(),
            Default::default(),
        )
        .talking_with(crate::keys::to_hold(&cfg.hotkeys.talk));
        let hooks_d = crate::input_hook::start(core_d, generation.clone(), move |g| drop(gtx.send(Ev::Guard(g))))
            .expect("start CGEventTap for closed loop");

        let case = Case {
            screens: false,
            small: false,
            parts: false,
            twice: false,
            precise: false,
            ahead: false,
            ask_first: false,
            elevated: false,
            whole: true,
            film: false,
            open_task: false,
            memory: false,
            records: false,
            english: false,
            short_wait: false,
            wipe_step: false,
            lines: false,
            words: false,
        };
        let vision = Arc::new(Vision {
            http: crate::vision::client().expect("http client"),
            auth: Auth::Key(Key::fake("m2-vision")),
            provider: cfg.provider.clone(),
            quality: 80,
            prompts: Arc::new(Prompts::default()),
            case,
            line: None,
        });
        let pages = Pages::start(store_d.clone(), mac_input::real_front_title);
        let opts = Opts {
            source: Source::Wav(wav_path.clone()),
            sim: None,
            execute: true,
            early_audio: false,
            once: None,
            autostart: false,
            mic: "MacBook Air麦克风".into(),
            touch: VecDeque::new(),
            say: VecDeque::new(),
        };
        let was_running = textedit_running();
        // Ensure a fresh document slate before testing voice-driven creation.
        if was_running {
            let _ = Command::new("osascript")
                .args(["-e", r#"tell application "TextEdit" to close every document saving no"#])
                .status();
        }
        let agent_tx = tx.clone();
        let agent = Agent::new(Parts {
            cfg,
            view: view_d,
            log,
            ledger,
            vision,
            store: store_d.clone(),
            pages,
            generation,
            next,
            tip,
            jobs: jtx,
            tx: agent_tx,
            ink,
            opts,
            hearing,
            memory: None,
        });
        let agent_task = tokio::spawn(agent.run(rx));

        // Drive the real closed loop by holding Right Option (untagged) for 1.2s while WAV plays
        let kc_ropt = mac_keys::vk_to_macos(crate::keys::RIGHT_ALT).unwrap();
        std::thread::sleep(Duration::from_millis(120));
        unsafe {
            assert!(bridge::sh_post_key(kc_ropt, true, true, mac_keys::FLAG_ALT | mac_keys::DEV_RALT, 0));
        }
        tokio::time::sleep(Duration::from_millis(1250)).await;
        unsafe {
            assert!(bridge::sh_post_key(kc_ropt, false, true, 0, 0));
        }

        let expected = "SayHand M2 语音闭环 OK";
        let t_loop = Instant::now();
        let mut doc_text = String::new();
        while t_loop.elapsed() < Duration::from_secs(15) {
            if vision_turns.load(Ordering::Relaxed) >= 2 {
                tokio::time::sleep(Duration::from_millis(400)).await;
                doc_text = textedit_front_text();
                if doc_text.contains(expected) {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        if doc_text.is_empty() {
            doc_text = textedit_front_text();
        }

        // Capture screenshot for visual verification
        let shot = wait_for_frame(&store_d, None, Duration::from_secs(3));
        let shot_path = out_dir.join("m2-voice-closed-loop.png");
        shot.save(&shot_path).expect("save m2-voice-closed-loop.png");
        println!("[M2] saved {}", shot_path.display());

        let got_samples = *asr_samples.lock().unwrap();
        let saw_txt = *vision_saw_text.lock().unwrap();
        let saw_img = *vision_saw_img.lock().unwrap();
        let turns = vision_turns.load(Ordering::Relaxed);
        println!("[M2] Part D closed-loop: asr_samples={got_samples}, vision_turns={turns}, saw_text={saw_txt}, saw_jpeg={saw_img}, TextEdit={doc_text:?}");

        // Clean shutdown
        let _ = tx.send(Ev::Leave);
        let _ = tokio::time::timeout(Duration::from_secs(3), agent_task).await;
        drop(hooks_d);
        let _ = exec_thread.join();

        let _ = Command::new("osascript")
            .args(["-e", r#"tell application "TextEdit" to close every document saving no"#])
            .status();
        if !was_running {
            let _ = Command::new("osascript")
                .args(["-e", r#"tell application "TextEdit" to quit saving no"#])
                .status();
        }
        let _ = std::fs::remove_dir_all(&tmp_dir);

        assert!(got_samples >= RATE as usize / 2, "ASR did not receive WAV audio: {got_samples}");
        assert!(saw_txt, "Vision did not receive transcribed Chinese command");
        assert!(saw_img, "Vision did not receive real ScreenCaptureKit JPEG screenshot");
        assert!(doc_text.contains(expected), "TextEdit did not receive expected text! got: {doc_text:?}");
        println!("[M2] ALL LIVE VOICE ACCEPTANCE CHECKS PASSED");
    });
}

#[test]
#[ignore = "real-machine M3 acceptance: runs `sayhand accept-m3` on macOS thread 0 (AppKit main thread)"]
fn m3_live_ui_acceptance() {
    let status = Command::new("cargo")
        .args(["run", "--quiet", "--", "accept-m3"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .status()
        .expect("spawn `cargo run -- accept-m3`");
    assert!(status.success(), "sayhand accept-m3 failed with status: {status}");
}

#[test]
#[ignore = "real-machine M4 acceptance: Keychain, CSPRNG/SHA256/RS256, POSIX flock, system proxy, DeepSeek & ChatGPT OAuth"]
fn m4_live_accounts_acceptance() {
    use crate::accounts::{Accounts, Who};
    use crate::auth::Auth;
    use crate::chatgpt;
    use crate::config::{Api, Budget, Config, Price};
    use crate::key::{Key, Safe};
    use crate::ledger::{Ledger, sum_up_for_test};
    use crate::log::{Log, in_use_for_test};
    use crate::macos::crypto_bridge;
    use crate::prompts::{Case, Home, Prompts};
    use crate::proxy::{self, Mode};
    use crate::vision::{Ask, ModelEv, Vision};
    use crate::wincrypt;
    use serde_json::json;
    use std::fs::OpenOptions;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let tmp_dir = std::env::temp_dir().join(format!("sayhand-m4-live-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).expect("create tmp dir");

    // ---- Part A: macOS Login Keychain + AES-256-CBC/HMAC-SHA256 + CSPRNG/SHA256/RS256 ----
    let probe_svc = format!("com.sayhand.m4-accept.{}", std::process::id());
    crypto_bridge::keychain_roundtrip_probe(&probe_svc).expect("Keychain SecItemAdd -> uncached SecItemCopyMatching -> SecItemDelete failed");
    let sha_hex: String = wincrypt::sha256(b"abc").iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(sha_hex, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_ne!(wincrypt::random::<32>(), wincrypt::random::<32>());
    let sealed = wincrypt::seal(b"m4-secret-value").expect("seal");
    assert!(!sealed.windows(6).any(|w| w == b"secret"));
    assert_eq!(wincrypt::unseal(&sealed).expect("unseal"), b"m4-secret-value");
    let empty_sealed = wincrypt::seal(b"").expect("seal empty");
    assert_eq!(wincrypt::unseal(&empty_sealed).expect("unseal empty"), b"");
    let mut tampered = sealed.clone();
    tampered[sealed.len() / 2] ^= 0x01;
    assert!(wincrypt::unseal(&tampered).is_err(), "tampered ciphertext must fail");
    let (n, e, sig) = crypto_bridge::rsa_generate_and_sign_test(b"m4-rs256-data").expect("rsa sign");
    assert!(wincrypt::rs256(&n, &e, b"m4-rs256-data", &sig));
    assert!(!wincrypt::rs256(&n, &e, b"m4-rs256-bad", &sig));
    println!("[M4] Part A Keychain + Crypto OK (probe={probe_svc})");

    // ---- Part B: POSIX flock across lock file, Ledger, and Log ----
    let lock_path = tmp_dir.join("excl.lock");
    let f1 = OpenOptions::new().write(true).create(true).truncate(false).open(&lock_path).unwrap();
    let f2 = OpenOptions::new().write(true).create(true).truncate(false).open(&lock_path).unwrap();
    assert!(crypto_bridge::try_flock(&f1, true).unwrap(), "f1 should acquire exclusive flock");
    assert!(!crypto_bridge::try_flock(&f2, true).unwrap(), "f2 must be blocked while f1 holds LOCK_EX");
    drop(f1);
    assert!(crypto_bridge::try_flock(&f2, true).unwrap(), "f2 should acquire after f1 drops");
    drop(f2);

    let ledger_path = tmp_dir.join("costs.jsonl");
    std::fs::write(&ledger_path, format!("{}\n", json!({"at": "2026-01-01T10:00:00.000", "kind": "model", "usd": 1.0}))).unwrap();
    let led = Ledger::open(&ledger_path, Budget::default(), Price::default()).unwrap();
    assert!(sum_up_for_test(&ledger_path, "2026-12-29").is_err(), "sum_up must fail while Ledger is open");
    drop(led);
    sum_up_for_test(&ledger_path, "2026-12-29").expect("sum_up must succeed after Ledger closes");

    let log_dir = tmp_dir.join("logs");
    let log = Log::open(&log_dir, false).unwrap();
    let log_file = std::fs::read_dir(&log_dir).unwrap().next().unwrap().unwrap().path();
    assert!(in_use_for_test(&log_file), "open Log file must report in_use");
    drop(log);
    assert!(!in_use_for_test(&log_file), "closed Log file must not report in_use");
    println!("[M4] Part B POSIX flock (file, Ledger, Log) OK");

    // ---- Part C: Real macOS System Proxy (SCDynamicStoreCopyProxies) ----
    let sys_proxy = crypto_bridge::system_proxy();
    println!("[M4] Part C live macOS system proxy: {sys_proxy:?}");
    proxy::set(Mode::System);
    let resolved_ext = proxy::resolve_for_test("https", "api.deepseek.com", Some(443));
    let resolved_local = proxy::resolve_for_test("https", "127.0.0.1", Some(8080));
    assert_eq!(resolved_local, None, "loopback must bypass system proxy");
    if sys_proxy.is_some() {
        assert!(resolved_ext.is_some(), "external HTTPS must route through detected macOS system proxy");
    }
    proxy::set(Mode::Direct);
    assert_eq!(proxy::resolve_for_test("https", "api.deepseek.com", Some(443)), None, "Mode::Direct must bypass system proxy");
    proxy::set(Mode::System);
    println!("[M4] Part C System Proxy routing OK (ext={resolved_ext:?})");

    // ---- Parts D & E: Async dual-channel account acceptance ----
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(async {
        // Part D: DeepSeek API mock server (connect / reject bad key / balance / Vision call / cut)
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ds_base = format!("http://{}/v1", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = vec![];
                    let head_end = loop {
                        let n = sock.read_buf(&mut buf).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break p;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                    let low = head.to_lowercase();
                    let first = head.lines().next().unwrap_or("");
                    let len: usize = low
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0);
                    let total = head_end + 4 + len;
                    while buf.len() < total {
                        if sock.read_buf(&mut buf).await.unwrap_or(0) == 0 {
                            return;
                        }
                    }
                    let ok_auth = low.contains("authorization: bearer sk-m4-deepseek-valid");
                    let (status, ctype, body) = if !ok_auth {
                        ("401 Unauthorized", "application/json", json!({"error": {"code": "invalid_api_key"}}).to_string())
                    } else if first.contains("/v1/models") {
                        ("200 OK", "application/json", json!({"data": [{"id": "deepseek-vision"}]}).to_string())
                    } else if first.contains("/v1/user/balance") {
                        ("200 OK", "application/json", json!({"is_available": true, "balance_infos": [{"currency": "CNY", "total_balance": "42.50"}]}).to_string())
                    } else if first.contains("/v1/responses") {
                        let ev = json!({"type": "response.completed", "response": {"usage": {"input_tokens": 12, "output_tokens": 6}}});
                        ("200 OK", "text/event-stream", format!("data: {ev}\n\n"))
                    } else {
                        ("404 Not Found", "text/plain", "not found".into())
                    };
                    let resp = format!("HTTP/1.1 {status}\r\ncontent-type: {ctype}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let home_dir = tmp_dir.join("ds-home");
        let accounts = Accounts(Home(home_dir.clone()));
        accounts.0.prepare().unwrap();
        let settings_path = accounts.0.settings();
        let txt = std::fs::read_to_string(&settings_path).unwrap();
        let patched = crate::config::with_line(&txt, "provider.deepseek", "url", &json!(ds_base).to_string()).unwrap();
        std::fs::write(&settings_path, patched).unwrap();

        let safe = Safe::usual().expect("test safe");
        let bad = accounts.connect(crate::accounts::Side::Work, Who::DeepSeek, "sk-wrong-key").await;
        assert!(bad.is_err(), "wrong DeepSeek key must be rejected");
        accounts.connect(crate::accounts::Side::Work, Who::DeepSeek, "sk-m4-deepseek-valid").await.expect("valid DeepSeek key must connect");
        let sealed_raw = std::fs::read(safe.folder().join("DEEPSEEK_API_KEY.dat")).expect("sealed key file");
        assert!(!sealed_raw.windows(10).any(|w| w == b"sk-m4-deep"), "DeepSeek key must be encrypted at rest");
        assert_eq!(accounts.api(), Api::DeepSeek, "connect must switch provider to deepseek");

        let cfg = Config::load(&settings_path, None, None).unwrap().beside(&home_dir);
        let vision = Vision {
            http: crate::vision::client().unwrap(),
            auth: Auth::Key(Key::from("DEEPSEEK_API_KEY", "sk-m4-deepseek-valid").unwrap()),
            provider: cfg.provider.clone(),
            quality: 80,
            prompts: Arc::new(Prompts::default()),
            case: Case {
                screens: false, small: false, parts: false, twice: false, precise: false, ahead: false,
                ask_first: false, elevated: false, whole: true, film: false, open_task: false,
                memory: false, records: false, english: false, short_wait: false, wipe_step: false,
                lines: false, words: false,
            },
            line: None,
        };
        let ds_ledger = Ledger::open(&tmp_dir.join("ds-costs.jsonl"), Budget::default(), Price::default()).unwrap();
        let hold = ds_ledger.hold(&cfg.provider.model, "", 0).unwrap();
        let mut ds_ok = false;
        let ds_frame = Arc::new(crate::frame::Frame::new(1, 1, vec![0; 4]));
        vision.ask(Ask::about(ds_frame, (1, 1), "M4 DeepSeek test".into()), hold, |_, ev| {
            if matches!(ev, ModelEv::End { .. }) {
                ds_ok = true;
            }
        }).await;
        assert!(ds_ok, "DeepSeek Vision call should complete");
        safe.cut("DEEPSEEK_API_KEY", &cfg.env_file).unwrap();
        assert_eq!(safe.get("DEEPSEEK_API_KEY"), None, "DeepSeek key should be removed after cut");
        println!("[M4] Part D DeepSeek connect/seal/balance/Vision/cut OK");

        // Part E: ChatGPT OAuth/PKCE/RS256/Vision/401-rotation/flock-refresh/revoke
        chatgpt::tests::m4_oauth_roundtrip_test().await.expect("Part E ChatGPT OAuth roundtrip failed");
    });

    let _ = std::fs::remove_dir_all(&tmp_dir);
    println!("[M4] ALL LIVE ACCOUNTS & CRYPTO ACCEPTANCE CHECKS PASSED");
}
