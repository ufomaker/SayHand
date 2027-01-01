//! Real-machine M3 UI acceptance runner executed on macOS thread 0 (`sayhand accept-m3`).
//! AppKit requires the real OS main thread (`[NSThread isMainThread] == YES`) to drain
//! `dispatch_get_main_queue()` and pump `NSApplication` events; `cargo test` always runs
//! test bodies on a spawned worker thread.

use crate::annotate::{Draw, Painter, Rgb};
use crate::annotate_window::Canvas;
use crate::app::App;
use crate::ball::{Ball, Engine, Slot, Wish};
use crate::displays::View;
use crate::frame::{Frame, FrameStore};
use crate::macos::{bridge, keys as mac_keys, permissions, ui_bridge};
use crate::overlay::{Bar, Press, StopButton};
use crate::ui::{Face, Front};
use crate::{settings_window, tray, type_box};
use anyhow::{Result, bail};
use std::ffi::{CString, c_void};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn pthread_main_np() -> i32;
}

fn wait_for_frame(store: &FrameStore, after: Option<Instant>, timeout: Duration) -> Arc<Frame> {
    let t0 = Instant::now();
    loop {
        if let Some(f) = store.latest()
            && after.is_none_or(|t| f.at > t)
        {
            return f;
        }
        if t0.elapsed() >= timeout {
            panic!("timed out waiting for ScreenCaptureKit frame");
        }
        unsafe { ui_bridge::sh_ui_pump_once() };
        std::thread::sleep(Duration::from_millis(16));
    }
}

pub fn run() -> Result<()> {
    let is_main = unsafe { pthread_main_np() != 0 };
    println!("[M3] pthread_main_np={is_main}");
    if !is_main {
        bail!("accept-m3 must run on the macOS main thread");
    }

    let out_dir = PathBuf::from(
        std::env::var("SAYHAND_M3_OUT")
            .unwrap_or_else(|_| "/Users/aplier/.gemini/antigravity/brain/40104198-da2a-49cd-8e0c-928768d90bf4/scratch".into()),
    );
    std::fs::create_dir_all(&out_dir)?;
    let tmp_dir = std::env::temp_dir().join(format!("sayhand-m3-live-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir)?;

    let perms = permissions::check();
    if !perms.screen_capture {
        bail!("missing Screen Recording permission");
    }
    if !perms.accessibility {
        bail!("missing Accessibility permission");
    }

    unsafe { ui_bridge::sh_ui_ensure_app() };
    let pump_for = |dur: Duration| {
        let t0 = Instant::now();
        while t0.elapsed() < dur {
            unsafe { ui_bridge::sh_ui_pump_once() };
            std::thread::sleep(Duration::from_millis(12));
        }
    };

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let buttons = StopButton::default();
    let (wtx, wrx) = channel::<Wish>();
    let ball = Ball::start(buttons.clone(), Slot::Middle, move |w| {
        let _ = wtx.send(w);
    })?;
    let app = App::new_for_test(
        tmp_dir.clone(),
        rt.handle().clone(),
        buttons.clone(),
        Ball::start(StopButton::default(), Slot::Middle, |_| ())?,
    );

    // ---- Check 1: Menu bar NSStatusItem + Ball + StopButton below menu bar ----
    let tray_labels = tray::menu_labels_for_test(&app, false);
    let ball_labels = tray::menu_labels_for_test(&app, true);
    println!("[M3] Check 1 menu labels: tray={tray_labels:?}, ball={ball_labels:?}");
    assert_eq!(tray_labels.len(), 4, "tray menu must have 4 entries");
    assert_eq!(ball_labels.len(), 2, "ball right-click menu must have 2 entries");
    assert!(tray_labels[0].contains("设置") || tray_labels[0].contains("Settings"));
    assert!(tray_labels[3].contains("退出") || tray_labels[3].contains("Quit"));

    extern "C" fn dummy_query(_ctx: *mut c_void, _is_ball: bool, _out: *mut ui_bridge::ShMenuItem, _cap: usize) -> usize {
        0
    }
    extern "C" fn dummy_action(_ctx: *mut c_void, _id: i32) {}
    let icon = include_bytes!("../../assets/ball.png");
    let icon_off = include_bytes!("../../assets/ball-off.png");
    let tray_ptr = unsafe {
        ui_bridge::sh_tray_create(
            icon.as_ptr(),
            icon.len(),
            icon_off.as_ptr(),
            icon_off.len(),
            dummy_query,
            dummy_action,
            std::ptr::null_mut(),
        )
    };
    assert!(!tray_ptr.is_null(), "failed to create NSStatusItem tray");

    let displays = crate::displays::list();
    let d0 = displays[0];
    let top_inset = ui_bridge::display_top_inset(d0.x + d0.w as i32 / 2, d0.y + 10);
    println!("[M3] display[0]={}x{} top_inset={top_inset}pt", d0.w, d0.h);

    ball.engine(Engine::On);
    ball.told(Front::Face(Face {
        bar: Some(Bar {
            text: "执行中".into(),
            stop: true,
            moves: true,
            screen: [d0.x, d0.y, d0.w as i32, d0.h as i32],
            scale: 1.0,
        }),
        open: true,
        ..Face::default()
    }));

    let mut hit_ball = None;
    let mut hit_stop = None;
    let t_ball = Instant::now();
    while t_ball.elapsed() < Duration::from_secs(3) {
        unsafe { ui_bridge::sh_ui_pump_once() };
        let snap = buttons.snapshot();
        hit_ball = snap.iter().find(|(p, _)| *p == Press::Ball).copied();
        hit_stop = snap.iter().find(|(p, _)| *p == Press::Stop).copied();
        if hit_ball.is_some() && hit_stop.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    println!("[M3] Check 1 hitboxes: ball={hit_ball:?}, stop={hit_stop:?}");
    let (_, ball_rect) = hit_ball.expect("Press::Ball hitbox missing");
    let (_, stop_rect) = hit_stop.expect("Press::Stop hitbox missing");
    assert!(ball_rect[1] >= top_inset, "ball y0={} must be below menu bar top_inset={top_inset}", ball_rect[1]);
    assert!(stop_rect[1] >= top_inset, "stop y0={} must be below menu bar top_inset={top_inset}", stop_rect[1]);

    // Verify Press::Menu emits Wish::Press(Press::Menu)
    while wrx.try_recv().is_ok() {}
    ball.pressed(Press::Menu);
    let mut got_menu = false;
    let t_menu = Instant::now();
    while t_menu.elapsed() < Duration::from_secs(2) {
        unsafe { ui_bridge::sh_ui_pump_once() };
        if let Ok(Wish::Press(Press::Menu)) = wrx.try_recv() {
            got_menu = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    println!("[M3] Check 1 Press::Menu delivered: {got_menu}");
    assert!(got_menu, "Ball::pressed(Press::Menu) did not emit Wish::Press(Press::Menu)");

    // Verify Press::Stop transitions the ball to stopped state (clears Press::Stop hitbox)
    ball.pressed(Press::Stop);
    let mut stop_cleared = false;
    let t_stop = Instant::now();
    while t_stop.elapsed() < Duration::from_secs(2) {
        unsafe { ui_bridge::sh_ui_pump_once() };
        if !buttons.snapshot().iter().any(|(p, _)| *p == Press::Stop) {
            stop_cleared = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    println!("[M3] Check 1 Press::Stop cleared stop hitbox: {stop_cleared}");
    assert!(stop_cleared, "Ball::pressed(Press::Stop) did not clear Press::Stop hitbox");

    // ---- Check 2: Click ball -> TypeBox opens -> Unicode Chinese + Enter -> Wish::Line ----
    while wrx.try_recv().is_ok() {}
    ball.pressed(Press::Ball);
    let t_open = Instant::now();
    while !type_box::is_open() && t_open.elapsed() < Duration::from_secs(3) {
        unsafe { ui_bridge::sh_ui_pump_once() };
        std::thread::sleep(Duration::from_millis(12));
    }
    assert!(type_box::is_open(), "TypeBox did not open after Press::Ball");
    pump_for(Duration::from_millis(450));

    let typed = "你好 M3 输入测试";
    let typed_u16: Vec<u16> = typed.encode_utf16().collect();
    let kc_ret = mac_keys::vk_to_macos(0x0D).unwrap();
    unsafe {
        assert!(bridge::sh_post_unicode(typed_u16.as_ptr(), typed_u16.len(), 0), "sh_post_unicode failed");
    }
    pump_for(Duration::from_millis(300));
    unsafe {
        assert!(bridge::sh_post_key(kc_ret, true, false, 0, 0), "post Return down");
        assert!(bridge::sh_post_key(kc_ret, false, false, 0, 0), "post Return up");
    }

    let mut got_line = None;
    let t_line = Instant::now();
    while t_line.elapsed() < Duration::from_secs(3) {
        unsafe { ui_bridge::sh_ui_pump_once() };
        if let Ok(Wish::Line(s)) = wrx.try_recv() {
            got_line = Some(s);
            break;
        }
        std::thread::sleep(Duration::from_millis(12));
    }
    pump_for(Duration::from_millis(200));
    println!("[M3] Check 2 TypeBox line={got_line:?}, is_open_after={}", type_box::is_open());
    assert_eq!(got_line.as_deref(), Some(typed), "TypeBox did not deliver expected Chinese text");
    assert!(!type_box::is_open(), "TypeBox should close after Return");

    // ---- Check 3: Real ScreenCaptureKit screenshot exclusion proof + capturable marks ----
    let view = Arc::new(View::new(displays.clone(), 0));
    let store = Arc::new(FrameStore::default());
    let _cap = crate::capture::start(store.clone(), 30, view);
    let _warmup = wait_for_frame(&store, None, Duration::from_secs(5));

    // Create bright magenta 220x220 excluded window at (500, 300)
    let (mw, mh, mx, my) = (220u32, 220u32, 500i32, 300i32);
    let mut magenta = vec![0u8; (mw * mh * 4) as usize];
    for px in magenta.chunks_exact_mut(4) {
        px[0] = 255; // B
        px[1] = 0;   // G
        px[2] = 255; // R
        px[3] = 255; // A
    }
    let excl_title = CString::new("sayhand m3 excl probe").unwrap();
    let excl_win = unsafe { ui_bridge::sh_layer_window_new(excl_title.as_ptr(), true, true, None, std::ptr::null_mut()) };
    assert!(!excl_win.is_null());
    unsafe { ui_bridge::sh_layer_window_show(excl_win, magenta.as_ptr(), mw, mh, mx, my, 1.0) };

    let mut canvas = Canvas::new()?;
    let cross_draws = crate::annotate::cross([760.0, 300.0, 792.0, 332.0], true);
    canvas.button(&cross_draws, Some([760.0, 300.0, 792.0, 332.0]));

    pump_for(Duration::from_millis(600));
    let excl_wid = unsafe { ui_bridge::sh_layer_window_id(excl_win) };
    let t_excl = Instant::now();
    let f_excl = wait_for_frame(&store, Some(t_excl - Duration::from_millis(50)), Duration::from_secs(3));
    let excl_png = out_dir.join("m3-sck-excluded.png");
    f_excl.save(&excl_png)?;

    let mut mag_count = 0usize;
    let mut total_count = 0usize;
    for y in (my as usize)..((my + mh as i32) as usize).min(f_excl.h as usize) {
        for x in (mx as usize)..((mx + mw as i32) as usize).min(f_excl.w as usize) {
            let idx = (y * f_excl.w as usize + x) * 4;
            let (b, g, r) = (f_excl.bgra[idx], f_excl.bgra[idx + 1], f_excl.bgra[idx + 2]);
            total_count += 1;
            if b > 200 && g < 50 && r > 200 {
                mag_count += 1;
            }
        }
    }
    let mag_ratio = mag_count as f64 / total_count.max(1) as f64;
    println!("[M3] Check 3 excluded wid={excl_wid}, magenta ratio={mag_ratio:.5} ({mag_count}/{total_count}), saved {}", excl_png.display());
    assert!(excl_wid != 0, "excluded window must have a non-zero window ID");
    assert!(mag_ratio < 0.01, "excluded window leaked into ScreenCaptureKit capture! ratio={mag_ratio}");

    unsafe { ui_bridge::sh_layer_window_destroy(excl_win) };
    canvas.button(&[], None);

    // Draw capturable red circle on `marks` (excluded = false)
    let mut ring_pts = Vec::new();
    for i in 0..=48 {
        let a = std::f32::consts::TAU * (i as f32 / 48.0);
        ring_pts.push((610.0 + 70.0 * a.cos(), 410.0 + 70.0 * a.sin()));
    }
    let mark_draws = vec![Draw::Stroke { points: ring_pts, width: 6.0, color: Rgb(255, 30, 30), alpha: 1.0 }];
    canvas.show(&mark_draws, Some([520.0, 320.0, 700.0, 500.0]))?;
    pump_for(Duration::from_millis(450));
    let (mid, bid) = canvas.window_ids();
    println!("[M3] Check 3 Canvas window_ids: marks={mid}, button={bid}");
    assert!(mid != 0 && bid != 0 && mid != bid, "expected distinct non-zero window IDs: marks={mid}, button={bid}");

    let t_marks = Instant::now();
    let f_marks = wait_for_frame(&store, Some(t_marks - Duration::from_millis(50)), Duration::from_secs(3));
    let marks_png = out_dir.join("m3-sck-marks.png");
    f_marks.save(&marks_png)?;

    let mut red_count = 0usize;
    for y in 320usize..500.min(f_marks.h as usize) {
        for x in 520usize..700.min(f_marks.w as usize) {
            let idx = (y * f_marks.w as usize + x) * 4;
            let (b, g, r) = (f_marks.bgra[idx], f_marks.bgra[idx + 1], f_marks.bgra[idx + 2]);
            if r > 200 && g < 80 && b < 80 {
                red_count += 1;
            }
        }
    }
    println!("[M3] Check 3 capturable marks red pixels={red_count}, saved {}", marks_png.display());
    assert!(red_count > 100, "marks overlay was not captured by ScreenCaptureKit (red_count={red_count})");
    let _ = canvas.show(&[], None);

    // ---- Check 4: Real WKWebView settings window open, render, capture, close ----
    settings_window::open(app.clone(), "");
    let t_web = Instant::now();
    while !settings_window::is_open() && t_web.elapsed() < Duration::from_secs(3) {
        unsafe { ui_bridge::sh_ui_pump_once() };
        std::thread::sleep(Duration::from_millis(16));
    }
    assert!(settings_window::is_open(), "WKWebView settings window did not open");
    pump_for(Duration::from_millis(1600));
    let t_shot = Instant::now();
    let f_web = wait_for_frame(&store, Some(t_shot - Duration::from_millis(50)), Duration::from_secs(3));
    let web_png = out_dir.join("m3-settings-webview.png");
    f_web.save(&web_png)?;
    println!("[M3] Check 4 saved {}", web_png.display());

    settings_window::close();
    pump_for(Duration::from_millis(250));
    assert!(!settings_window::is_open(), "settings window should report closed after close()");

    // Cleanup
    unsafe { ui_bridge::sh_tray_destroy(tray_ptr) };
    ball.quit();
    app.ball.quit();
    pump_for(Duration::from_millis(100));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    println!("[M3] ALL LIVE UI ACCEPTANCE CHECKS PASSED");
    Ok(())
}
