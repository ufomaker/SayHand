//! ScreenCaptureKit continuous capture for macOS (`src/capture.rs` replacement).
//! Captures the active display in CoreGraphics logical points (`scale: 100`) as BGRA frames
//! with hardware cursor excluded, matching the Windows DXGI pipeline contract.

use crate::displays::{Display, View};
use crate::frame::{Frame, FrameStore};
use crate::macos::{bridge, displays as mac_displays, permissions};
use std::ffi::{c_char, c_void};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const LIST_AGAIN: Duration = Duration::from_secs(1);

struct FrameCtx {
    store: Arc<FrameStore>,
    origin_x: i32,
    origin_y: i32,
    display_index: usize,
}

extern "C" fn on_frame(ctx: *mut c_void, base: *const u8, w: u32, h: u32, bytes_per_row: u32) {
    if ctx.is_null() || base.is_null() || w == 0 || h == 0 {
        return;
    }
    let row_bytes = w as usize * 4;
    let stride = bytes_per_row as usize;
    if stride < row_bytes {
        return;
    }
    let ctx = unsafe { &*(ctx as *const FrameCtx) };
    let mut bgra = vec![0u8; row_bytes * h as usize];
    unsafe {
        if stride == row_bytes {
            std::ptr::copy_nonoverlapping(base, bgra.as_mut_ptr(), bgra.len());
        } else {
            for y in 0..h as usize {
                let src = base.add(y * stride);
                let dst = bgra.as_mut_ptr().add(y * row_bytes);
                std::ptr::copy_nonoverlapping(src, dst, row_bytes);
            }
        }
    }
    ctx.store.push(Frame {
        w,
        h,
        bgra,
        x: ctx.origin_x,
        y: ctx.origin_y,
        display: ctx.display_index,
        at: Instant::now(),
    });
}

struct ScStream {
    ptr: *mut c_void,
    ctx: *mut FrameCtx,
}

impl ScStream {
    fn open(store: Arc<FrameStore>, d: Display, index: usize, fps: u32) -> Result<Self, String> {
        let display_id = mac_displays::display_id_for(&d)
            .ok_or_else(|| format!("未找到显示器 {}x{}（{}, {}）", d.w, d.h, d.x, d.y))?;
        let ctx = Box::into_raw(Box::new(FrameCtx {
            store,
            origin_x: d.x,
            origin_y: d.y,
            display_index: index,
        }));
        let mut err_buf = vec![0 as c_char; 512];
        let ptr = unsafe {
            bridge::sh_capture_start(
                display_id,
                d.w,
                d.h,
                fps.clamp(5, 60),
                on_frame,
                ctx.cast(),
                err_buf.as_mut_ptr(),
                err_buf.len(),
            )
        };
        if ptr.is_null() {
            unsafe { drop(Box::from_raw(ctx)) };
            let msg = bridge::cbuf_to_string(&err_buf);
            return Err(if msg.is_empty() { "SCStream 启动失败".into() } else { msg });
        }
        Ok(Self { ptr, ctx })
    }

    fn stopped_error(&self) -> Option<String> {
        let mut err_buf = vec![0 as c_char; 512];
        let stopped = unsafe { bridge::sh_capture_is_stopped(self.ptr, err_buf.as_mut_ptr(), err_buf.len()) };
        if stopped {
            let msg = bridge::cbuf_to_string(&err_buf);
            Some(if msg.is_empty() { "SCStream 已停止".into() } else { msg })
        } else {
            None
        }
    }
}

impl Drop for ScStream {
    fn drop(&mut self) {
        // `sh_capture_stop` deactivates the delegate under lock before returning,
        // so freeing `ctx` afterwards cannot race with `on_frame`.
        unsafe {
            bridge::sh_capture_stop(self.ptr);
            drop(Box::from_raw(self.ctx));
        }
    }
}

/// What the user should know about it (matching upstream Windows `capture::News`).
#[derive(Debug, PartialEq)]
pub enum News {
    /// The usual way does not work on this PC, the slow one does.
    Slow,
    /// Nothing can be captured at all.
    Nothing(String),
}

/// Capture runs only while this exists.
pub struct Capture {
    stop: Arc<AtomicBool>,
    news: Arc<std::sync::Mutex<Vec<News>>>,
}

impl Capture {
    pub fn news(&self) -> Vec<News> {
        std::mem::take(&mut *self.news.lock().unwrap())
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Captures the display the view wants, and moves the view along with the window in front.
pub fn start(store: Arc<FrameStore>, fps: u32, view: Arc<View>) -> Capture {
    let stop = Arc::new(AtomicBool::new(false));
    let news = Arc::new(std::sync::Mutex::new(Vec::new()));
    let s = stop.clone();
    let n = news.clone();
    std::thread::spawn(move || {
        let mut told = false;
        let renew = || {
            let new = view.renew(crate::displays::list());
            if new {
                let ds = view.displays();
                crate::say!(
                    "显示器已变化：{}",
                    ds.iter()
                        .map(|d| format!("{}x{} {}%", d.w, d.h, d.scale))
                        .collect::<Vec<_>>()
                        .join("、")
                );
            }
            new
        };

        'open: while !s.load(Ordering::Relaxed) {
            if !permissions::is_screen_capture_granted() {
                if !std::mem::replace(&mut told, true) {
                    crate::say!("截屏不可用：缺少 macOS「屏幕录制」权限，请在「系统设置 → 隐私与安全性 → 录屏与系统录音」中授权并重启");
                }
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
            renew();
            let now = crate::displays::front(&view.displays());
            view.follow(now.window, now.on);
            let want = view.want();
            let Some(target) = view.displays().get(want).copied() else {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            };
            let stream = match ScStream::open(store.clone(), target, want, fps) {
                Ok(st) => st,
                Err(e) => {
                    if !std::mem::replace(&mut told, true) {
                        crate::say!("截屏不可用：{e}");
                    }
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                }
            };
            told = false;
            let mut listed = Instant::now();
            while !s.load(Ordering::Relaxed) {
                if listed.elapsed() > LIST_AGAIN {
                    listed = Instant::now();
                    if renew() {
                        continue 'open;
                    }
                }
                let now = crate::displays::front(&view.displays());
                if view.follow(now.window, now.on).is_some() || view.want() != want {
                    continue 'open;
                }
                if let Some(err) = stream.stopped_error() {
                    crate::say!("截屏流中断，正在重连：{err}");
                    n.lock().unwrap().push(News::Nothing(err));
                    continue 'open;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    });
    Capture { stop, news }
}
