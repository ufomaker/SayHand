//! Android MediaProjection capture bridge into core `FrameStore` (A1).
//! Kotlin captures `PixelFormat.RGBA_8888` frames via `VirtualDisplay` + `ImageReader` and
//! pushes direct buffers through `SayHandCore.nativePushRgbaFrame`.

use crate::displays::View;
use crate::frame::{Frame, FrameStore};
use anyhow::{Result, bail};
use serde::Serialize;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Events emitted by the capture thread (matching upstream Windows `capture::News`).
#[derive(Debug, PartialEq)]
pub enum News {
    /// The usual way does not work on this device, the slow one does.
    Slow,
    /// Nothing can be captured at all.
    Nothing(String),
}

pub struct Capture {
    news: Arc<Mutex<Vec<News>>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

impl Capture {
    pub fn news(&self) -> Vec<News> {
        std::mem::take(&mut *self.news.lock().unwrap())
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

pub fn start(store: Arc<FrameStore>, _fps: u32, _view: Arc<View>) -> Capture {
    let news = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let s = stop.clone();
    std::thread::spawn(move || {
        // When MediaProjection is inactive, poll Accessibility screenshots gently so
        // `FrameStore::latest()` stays fresh for the shared `Agent` loop.
        while !s.load(std::sync::atomic::Ordering::Relaxed) {
            let capturing = stats().capturing;
            if !capturing
                && store.latest().is_none_or(|f| f.at.elapsed() >= std::time::Duration::from_millis(1100))
                && !A11Y_IN_FLIGHT.swap(true, std::sync::atomic::Ordering::AcqRel)
            {
                let _guard = InFlightGuard;
                let _ = crate::android::input::request_a11y_screenshot();
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    });
    Capture { news, stop }
}

static A11Y_IN_FLIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct InFlightGuard;

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        A11Y_IN_FLIGHT.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// Trigger a non-blocking Accessibility screenshot when MediaProjection is not capturing
/// and the latest frame is missing or older than `max_age`.
pub fn request_fresh_if_needed(max_age: std::time::Duration) {
    if stats().capturing {
        return;
    }
    let stale = frame_store()
        .latest()
        .is_none_or(|f| f.at.elapsed() >= max_age);
    if !stale {
        return;
    }
    if A11Y_IN_FLIGHT.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    std::thread::spawn(|| {
        let _guard = InFlightGuard;
        let _ = crate::android::input::request_a11y_screenshot();
    });
}

/// When MediaProjection is inactive (Accessibility `takeScreenshot`-only mode), wait until
/// a fresh frame captured strictly after `after` lands in `FrameStore` (or `max_wait` elapses).
/// Prevents `executor.rs` from comparing or sending the stale pre-action screenshot.
pub fn wait_for_fresh_frame_after(
    after: Instant,
    max_wait: std::time::Duration,
    abort: impl Fn() -> bool,
) -> bool {
    if stats().capturing {
        return true;
    }
    let start = Instant::now();
    loop {
        if frame_store().latest().is_some_and(|f| f.at > after) {
            return true;
        }
        if abort() || start.elapsed() >= max_wait {
            return false;
        }
        request_fresh_if_needed(std::time::Duration::from_millis(180));
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct CaptureStats {
    pub frames_pushed: u64,
    pub last_w: u32,
    pub last_h: u32,
    pub last_bytes: usize,
    pub last_push_unix_ms: u64,
    pub capturing: bool,
    pub last_error: String,
}

static SHARED_STORE: OnceLock<Arc<FrameStore>> = OnceLock::new();
static STATS: OnceLock<Mutex<CaptureStats>> = OnceLock::new();

pub fn frame_store() -> Arc<FrameStore> {
    SHARED_STORE
        .get_or_init(|| Arc::new(FrameStore::default()))
        .clone()
}

fn stats_slot() -> &'static Mutex<CaptureStats> {
    STATS.get_or_init(|| Mutex::new(CaptureStats::default()))
}

pub fn stats() -> CaptureStats {
    stats_slot().lock().map(|g| g.clone()).unwrap_or_default()
}

pub fn stats_json() -> String {
    serde_json::to_string(&stats()).unwrap_or_else(|_| "{}".into())
}

pub fn set_capturing(capturing: bool) {
    if let Ok(mut g) = stats_slot().lock() {
        g.capturing = capturing;
        if capturing {
            g.last_error.clear();
        }
    }
}

pub fn set_last_error(msg: String) {
    if let Ok(mut g) = stats_slot().lock() {
        g.last_error = msg;
    }
}

/// Convert an Android `ImageReader` `RGBA_8888` plane buffer (with arbitrary `row_stride`
/// and `pixel_stride`) into tightly-packed `BGRA` pixels expected by `crate::frame::Frame`.
pub fn rgba_to_bgra_tight(
    src: &[u8],
    w: u32,
    h: u32,
    row_stride: usize,
    pixel_stride: usize,
) -> Result<Vec<u8>> {
    if w == 0 || h == 0 {
        bail!("invalid frame dimensions: {w}x{h}");
    }
    if pixel_stride < 4 {
        bail!("invalid pixel_stride: {pixel_stride} (expected >= 4)");
    }
    let w_usize = w as usize;
    let h_usize = h as usize;
    let min_row = (w_usize - 1)
        .checked_mul(pixel_stride)
        .and_then(|v| v.checked_add(4))
        .ok_or_else(|| anyhow::anyhow!("row size overflow"))?;
    if row_stride < min_row {
        bail!("row_stride {row_stride} smaller than minimum {min_row} for width {w} and pixel_stride {pixel_stride}");
    }
    let needed = (h_usize - 1)
        .checked_mul(row_stride)
        .and_then(|v| v.checked_add(min_row))
        .ok_or_else(|| anyhow::anyhow!("buffer size overflow"))?;
    if src.len() < needed {
        bail!("RGBA buffer too small: got {} bytes, need at least {} bytes", src.len(), needed);
    }

    let out_len = w_usize
        .checked_mul(h_usize)
        .and_then(|v| v.checked_mul(4))
        .ok_or_else(|| anyhow::anyhow!("output buffer overflow"))?;
    let mut bgra = vec![0u8; out_len];

    if pixel_stride == 4 && row_stride == w_usize * 4 {
        for (dst_px, src_px) in bgra.as_chunks_mut::<4>().0.iter_mut().zip(src[..out_len].as_chunks::<4>().0) {
            dst_px[0] = src_px[2]; // B
            dst_px[1] = src_px[1]; // G
            dst_px[2] = src_px[0]; // R
            dst_px[3] = src_px[3]; // A
        }
    } else {
        for y in 0..h_usize {
            let src_row_off = y * row_stride;
            let dst_row_off = y * w_usize * 4;
            for x in 0..w_usize {
                let s = src_row_off + x * pixel_stride;
                let d = dst_row_off + x * 4;
                bgra[d] = src[s + 2];     // B
                bgra[d + 1] = src[s + 1]; // G
                bgra[d + 2] = src[s];     // R
                bgra[d + 3] = src[s + 3]; // A
            }
        }
    }
    Ok(bgra)
}

/// Convert an RGBA_8888 plane and push it directly into the shared `FrameStore`.
/// Returns the total frame count pushed since process start.
#[allow(clippy::too_many_arguments)]
pub fn push_rgba_frame(
    w: u32,
    h: u32,
    row_stride: usize,
    pixel_stride: usize,
    src: &[u8],
    x: i32,
    y: i32,
    display: usize,
) -> Result<u64> {
    let bgra = match rgba_to_bgra_tight(src, w, h, row_stride, pixel_stride) {
        Ok(b) => b,
        Err(e) => {
            set_last_error(e.to_string());
            return Err(e);
        }
    };
    let byte_len = bgra.len();
    frame_store().push(Frame {
        w,
        h,
        bgra,
        x,
        y,
        display,
        at: Instant::now(),
    });
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let count = if let Ok(mut g) = stats_slot().lock() {
        g.frames_pushed += 1;
        g.last_w = w;
        g.last_h = h;
        g.last_bytes = byte_len;
        g.last_push_unix_ms = now_ms;
        g.last_error.clear();
        g.frames_pushed
    } else {
        0
    };
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_tight_rgba_to_bgra() {
        // 2x1: red (255,0,0,255), blue-ish (10,20,200,128)
        let rgba = [255u8, 0, 0, 255, 10, 20, 200, 128];
        let bgra = rgba_to_bgra_tight(&rgba, 2, 1, 8, 4).unwrap();
        assert_eq!(bgra, vec![0, 0, 255, 255, 200, 20, 10, 128]);
    }

    #[test]
    fn converts_padded_row_and_pixel_stride() {
        // 2x2 with pixel_stride=5 and row_stride=12; last row has only min_row=9 bytes
        let rgba = [
            1, 2, 3, 4, 99, 10, 20, 30, 40, 99, 77, 77,
            5, 6, 7, 8, 99, 50, 60, 70, 80,
        ];
        let bgra = rgba_to_bgra_tight(&rgba, 2, 2, 12, 5).unwrap();
        assert_eq!(
            bgra,
            vec![
                3, 2, 1, 4, 30, 20, 10, 40,
                7, 6, 5, 8, 70, 60, 50, 80,
            ]
        );
    }

    #[test]
    fn rejects_short_buffer_and_invalid_strides() {
        assert!(rgba_to_bgra_tight(&[0; 8], 0, 1, 4, 4).is_err());
        assert!(rgba_to_bgra_tight(&[0; 8], 2, 1, 8, 3).is_err());
        assert!(rgba_to_bgra_tight(&[0; 8], 2, 1, 4, 4).is_err());
        assert!(rgba_to_bgra_tight(&[0; 7], 2, 1, 8, 4).is_err());
    }

    #[test]
    fn push_rgba_frame_does_not_flip_capturing_flag() {
        set_capturing(false);
        let rgba = [10u8, 20, 30, 255, 40, 50, 60, 255];
        push_rgba_frame(2, 1, 8, 4, &rgba, 0, 0, 0).unwrap();
        assert!(!stats().capturing, "a11y frame push must not mark MediaProjection capturing=true");
        set_capturing(true);
        assert!(stats().capturing);
        set_capturing(false);
        assert!(!stats().capturing);
    }
}
