//! Continuous capture of the display being looked at, through DXGI desktop duplication. Frames only go to the local FrameStore.
use crate::frame::{Frame, FrameStore};
use crate::displays::{Display, View};
use anyhow::{Context, Result, bail};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION, DXGI_MODE_ROTATION_ROTATE90, DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270,
};
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::core::Interface;

struct Duplicator {
    at: Display,
    index: usize,
    turn: DXGI_MODE_ROTATION,
    /// Nothing delivered yet: the first picture is taken even if Windows reports no new content.
    fresh: bool,
    /// The first picture, if there was nothing on it.
    empty: Option<Frame>,
    ctx: ID3D11DeviceContext,
    dev: ID3D11Device,
    dup: IDXGIOutputDuplication,
    staging: Option<(ID3D11Texture2D, u32, u32)>,
}

/// The output that covers exactly this display.
fn output(d: &Display) -> Result<(IDXGIAdapter1, IDXGIOutput1)> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        for a in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(a) else { break };
            for o in 0.. {
                let Ok(out) = adapter.EnumOutputs(o) else { break };
                let r = out.GetDesc()?.DesktopCoordinates;
                if (r.left, r.top, r.right - r.left, r.bottom - r.top) == (d.x, d.y, d.w as i32, d.h as i32) {
                    return Ok((adapter, out.cast()?));
                }
            }
        }
    }
    bail!("未找到显示器 {}x{}（{}, {}）", d.w, d.h, d.x, d.y)
}

/// One picture through GDI, for a display that has not delivered anything through duplication yet.
fn gdi(d: &Display, index: usize) -> Option<Frame> {
    let (w, h) = (d.w as i32, d.h as i32);
    unsafe {
        let src = GetDC(None);
        let mem = CreateCompatibleDC(Some(src));
        let head = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() };
        let mut bits = std::ptr::null_mut();
        let bmp = CreateDIBSection(Some(mem), &BITMAPINFO { bmiHeader: head, ..Default::default() }, DIB_RGB_COLORS, &mut bits, None, 0).ok();
        let mut out = None;
        if let Some(bmp) = bmp {
            let old = SelectObject(mem, bmp.into());
            if BitBlt(mem, 0, 0, w, h, Some(src), d.x, d.y, SRCCOPY | CAPTUREBLT).is_ok() {
                let bgra = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize).to_vec();
                out = Some(Frame { x: d.x, y: d.y, display: index, ..Frame::new(d.w, d.h, bgra) });
            }
            SelectObject(mem, old);
            let _ = DeleteObject(bmp.into());
        }
        let _ = DeleteDC(mem);
        ReleaseDC(None, src);
        out
    }
}

/// Duplication delivers the picture of a turned display the way the panel is built, which is on its side or upside down.
/// Returns it as the user sees it, and its size.
fn upright(px: Vec<u8>, w: u32, h: u32, turn: DXGI_MODE_ROTATION) -> (Vec<u8>, u32, u32) {
    let (a, b) = (w as usize, h as usize);
    // which of the delivered pixels belongs at (x, y)
    let from: &dyn Fn(usize, usize) -> usize = match turn {
        DXGI_MODE_ROTATION_ROTATE90 => &|x, y| (b - 1 - x) * a + y,
        DXGI_MODE_ROTATION_ROTATE180 => &|x, y| (b - 1 - y) * a + a - 1 - x,
        DXGI_MODE_ROTATION_ROTATE270 => &|x, y| x * a + a - 1 - y,
        _ => return (px, w, h),
    };
    let (w, h) = if turn == DXGI_MODE_ROTATION_ROTATE180 { (w, h) } else { (h, w) };
    let src = px.as_chunks::<4>().0;
    let mut out = vec![0u8; px.len()];
    let dst = out.as_chunks_mut::<4>().0;
    // in small squares: a whole row would go through all of the memory
    const SIDE: usize = 32;
    let (cols, rows) = (w as usize, h as usize);
    for (y0, x0) in (0..rows).step_by(SIDE).flat_map(|y| (0..cols).step_by(SIDE).map(move |x| (y, x))) {
        for y in y0..(y0 + SIDE).min(rows) {
            for x in x0..(x0 + SIDE).min(cols) {
                dst[y * cols + x] = src[from(x, y)];
            }
        }
    }
    (out, w, h)
}

/// Black all over. A display that has just been opened may deliver that although there is something on it.
fn blank(bgra: &[u8]) -> bool {
    bgra.as_chunks::<4>().0.iter().all(|p| p[..3] == [0; 3])
}

/// Whether the first picture is taken the other way now. That one counts whatever is on it, so a screen that is really black is not waited for.
fn other_way(fresh: bool, empty: bool, open_for: Duration) -> bool {
    // a display that shows nothing new may never deliver a first picture
    fresh && (empty || open_for > Duration::from_millis(150))
}

impl Duplicator {
    fn new(at: Display, index: usize) -> Result<Self> {
        let (adapter, output) = output(&at)?;
        let (mut dev, mut ctx) = (None, None);
        unsafe {
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                Some(&mut ctx),
            )?;
            let dev: ID3D11Device = dev.context("D3D11 设备创建失败")?;
            let dup = output.DuplicateOutput(&dev).context("桌面复制不可用")?;
            Ok(Self { at, index, turn: dup.GetDesc().Rotation, fresh: true, empty: None, ctx: ctx.context("D3D11 上下文创建失败")?, dev, dup, staging: None })
        }
    }

    /// Ok(None) means the picture did not change.
    fn next(&mut self, wait: Duration) -> windows::core::Result<Option<Frame>> {
        unsafe {
            let (mut info, mut res) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
            match self.dup.AcquireNextFrame(wait.as_millis() as u32, &mut info, &mut res) {
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
                r => r?,
            }
            // LastPresentTime == 0: only the pointer moved
            let frame = if info.LastPresentTime != 0 || self.fresh { res.map(|r| self.read(&r.cast()?)).transpose() } else { Ok(None) };
            self.dup.ReleaseFrame()?;
            match frame? {
                Some(f) if self.fresh && blank(&f.bgra) => self.empty = Some(f),
                Some(f) => {
                    self.fresh = false;
                    return Ok(Some(f));
                }
                None => {}
            }
            Ok(None)
        }
    }

    unsafe fn read(&mut self, tex: &ID3D11Texture2D) -> windows::core::Result<Frame> {
        unsafe {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            tex.GetDesc(&mut d);
            if self.staging.as_ref().is_none_or(|s| (s.1, s.2) != (d.Width, d.Height)) {
                let desc = D3D11_TEXTURE2D_DESC {
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    MiscFlags: 0,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    MipLevels: 1,
                    ArraySize: 1,
                    ..d
                };
                let mut t = None;
                self.dev.CreateTexture2D(&desc, None, Some(&mut t))?;
                self.staging = t.map(|t| (t, d.Width, d.Height));
            }
            let Some((st, w, h)) = &self.staging else { unreachable!() };
            self.ctx.CopyResource(st, tex);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.ctx.Map(st, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let row = *w as usize * 4;
            let mut bgra = vec![0u8; row * *h as usize];
            for (y, line) in bgra.chunks_exact_mut(row).enumerate() {
                let src = (m.pData as *const u8).add(y * m.RowPitch as usize);
                std::ptr::copy_nonoverlapping(src, line.as_mut_ptr(), row);
            }
            self.ctx.Unmap(st, 0);
            let (bgra, w, h) = upright(bgra, *w, *h, self.turn);
            Ok(Frame { x: self.at.x, y: self.at.y, display: self.index, ..Frame::new(w, h, bgra) })
        }
    }
}

/// Where the pictures come from.
enum Source {
    Fast(Duplicator),
    /// Through GDI, over and over again, for a graphics card that does not let this program duplicate the display.
    Slow { at: Display, index: usize },
}

/// How long it takes from one picture through GDI to the next. Each of them is copied as a whole, whether something has changed or not.
const SLOW_GAP: Duration = Duration::from_millis(100);

/// On a PC with two graphics cards, Windows may run this program on the one the display does not belong to. Asking again does not help then.
fn unsupported(e: &anyhow::Error) -> bool {
    e.downcast_ref::<windows::core::Error>().is_some_and(|e| e.code() == DXGI_ERROR_UNSUPPORTED)
}

impl Source {
    fn new(at: Display, index: usize) -> Result<Self> {
        match Duplicator::new(at, index) {
            Ok(d) => Ok(Self::Fast(d)),
            Err(e) if unsupported(&e) => {
                if gdi(&at, index).is_none() {
                    return Err(e.context("GDI 也截不到"));
                }
                Ok(Self::Slow { at, index })
            }
            Err(e) => Err(e),
        }
    }
}

/// What the user should know about it.
#[derive(Debug, PartialEq)]
pub enum News {
    /// The usual way does not work on this PC, the slow one does.
    Slow,
    /// There has not been a single picture yet, and why.
    Nothing(String),
}

/// If there is no picture by then, the user is told.
const NOTHING_AFTER: Duration = Duration::from_secs(3);

/// Capture runs only while this exists.
pub struct Capture {
    stop: Arc<AtomicBool>,
    news: Arc<Mutex<Vec<News>>>,
}

impl Capture {
    /// Everything is told once.
    pub fn news(&self) -> Vec<News> {
        std::mem::take(&mut *self.news.lock().unwrap())
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// How often Windows is asked which displays there are.
const LIST_AGAIN: Duration = Duration::from_secs(1);

/// Captures the display the view wants, and moves the view along with the window in front.
pub fn start(store: Arc<FrameStore>, fps: u32, view: Arc<View>) -> Capture {
    let capture = Capture { stop: Arc::default(), news: Arc::default() };
    let (s, news) = (capture.stop.clone(), capture.news.clone());
    std::thread::spawn(move || {
        let gap = Duration::from_millis(1000 / fps.clamp(5, 60) as u64);
        let tell = |n: News| news.lock().unwrap().push(n);
        // nothing is told twice; `seen`: there has been a picture
        let (begun, mut told, mut told_slow, mut told_nothing, mut seen) = (Instant::now(), false, false, false, false);
        let renew = || {
            let new = view.renew(crate::displays::list());
            if new {
                crate::say!("显示器已变化：{}", view.displays().iter().map(|d| format!("{}x{} {}%", d.w, d.h, d.scale)).collect::<Vec<_>>().join("、"));
            }
            new
        };
        'open: while !s.load(Ordering::Relaxed) {
            renew();
            view.look();
            let want = view.want();
            let mut d = match Source::new(view.displays()[want], want) {
                Ok(d) => d,
                Err(e) => {
                    // the secure desktop (UAC, lock screen) refuses capture for a while
                    if !std::mem::replace(&mut told, true) {
                        crate::say!("截屏不可用：{e:#}");
                    }
                    if !seen && !told_nothing && begun.elapsed() > NOTHING_AFTER {
                        told_nothing = true;
                        tell(News::Nothing(format!("{e:#}")));
                    }
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                }
            };
            (told, seen) = (false, true);
            if matches!(d, Source::Slow { .. }) && !std::mem::replace(&mut told_slow, true) {
                crate::say!("这台电脑不让本程序用快速方式截屏（0x887A0004），改用 GDI，每秒最多 10 张");
                tell(News::Slow);
            }
            let opened = Instant::now();
            let mut listed = opened;
            while !s.load(Ordering::Relaxed) {
                if listed.elapsed() > LIST_AGAIN {
                    listed = Instant::now();
                    if renew() {
                        continue 'open;
                    }
                }
                if view.look().is_some() || view.want() != want {
                    continue 'open;
                }
                let t = Instant::now();
                let d = match &mut d {
                    Source::Fast(d) => d,
                    Source::Slow { at, index } => {
                        // none for a while: the secure desktop is in front. What there is to do about it is found out above
                        let Some(f) = gdi(at, *index) else { continue 'open };
                        if store.latest().is_none_or(|l| l.display != f.display || l.bgra != f.bgra) {
                            store.push(f);
                        }
                        std::thread::sleep(SLOW_GAP.saturating_sub(t.elapsed()));
                        continue;
                    }
                };
                match d.next(Duration::from_millis(50)) {
                    Ok(Some(f)) => {
                        store.push(f);
                        std::thread::sleep(gap.saturating_sub(t.elapsed()));
                    }
                    Ok(None) if other_way(d.fresh, d.empty.is_some(), opened.elapsed()) => {
                        if let Some(f) = gdi(&d.at, want).or_else(|| d.empty.take()) {
                            store.push(f);
                        }
                        d.fresh = false;
                    }
                    Ok(None) => {}
                    Err(_) => continue 'open, // resolution change, full-screen switch, driver reset
                }
            }
        }
    });
    capture
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_MODE_ROTATION_IDENTITY;

    /// The picture as the user sees it is turned into the one Windows delivers, by the rule in Microsoft's own sample, and has to come back.
    #[test]
    fn only_a_card_that_cannot_do_it_at_all_goes_the_slow_way() {
        let error = |code| anyhow::Error::from(windows::core::Error::from_hresult(code)).context("桌面复制不可用");
        assert!(unsupported(&error(DXGI_ERROR_UNSUPPORTED)) && format!("{:#}", error(DXGI_ERROR_UNSUPPORTED)).contains("0x887A0004"));
        // UAC, the lock screen, another program that captures: these pass
        for code in [DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_NOT_CURRENTLY_AVAILABLE, windows::Win32::Foundation::E_ACCESSDENIED] {
            assert!(!unsupported(&error(code)));
        }
        assert!(!unsupported(&anyhow::anyhow!("未找到显示器")));
    }

    #[test]
    fn an_empty_first_picture_is_replaced_and_a_black_screen_is_not_waited_for() {
        let mut px = vec![0u8; 64 * 4];
        assert!(blank(&px));
        px.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        assert!(blank(&px), "whatever the fourth byte says");
        px[4 * 63] = 1;
        assert!(!blank(&px), "a single dot is something");

        let ms = Duration::from_millis;
        assert!(other_way(true, true, ms(0)), "at once");
        assert!(!other_way(true, false, ms(100)) && other_way(true, false, ms(151)), "nothing at all has come: not for ever");
        assert!(!other_way(false, true, ms(9000)), "only the first one; a film may turn black later");
    }

    /// How often the first picture is empty, and whether what is taken instead has something on it. Nothing is kept.
    #[test]
    #[ignore = "takes pictures of the real screen"]
    fn first_pictures_of_the_real_displays() {
        for (i, at) in crate::displays::list().iter().enumerate() {
            let (mut empty, mut black, mut ms) = (0, 0, vec![]);
            for _ in 0..10 {
                let (t, mut d) = (Instant::now(), Duplicator::new(*at, i).unwrap());
                let opened = Instant::now();
                let f = loop {
                    match d.next(Duration::from_millis(50)).unwrap() {
                        Some(f) => break f,
                        None if other_way(d.fresh, d.empty.is_some(), opened.elapsed()) => break gdi(at, i).unwrap(),
                        None => {}
                    }
                };
                empty += d.empty.is_some() as u32;
                black += blank(&f.bgra) as u32;
                ms.push(t.elapsed().as_millis());
            }
            println!("{}x{} at {},{}: {empty} of 10 empty at first, {black} black in the end, ms {ms:?}", at.w, at.h, at.x, at.y);
            assert_eq!(black, 0);
        }
    }

    /// Only the time it takes is shown, nothing is kept.
    #[test]
    #[ignore = "takes pictures of the real screen"]
    fn pictures_through_gdi_take_this_long() {
        for (i, d) in crate::displays::list().iter().enumerate() {
            let t = Instant::now();
            let n = (0..20).filter(|_| gdi(d, i).is_some()).count();
            println!("{}x{}: {n} of 20, {:.0} ms each", d.w, d.h, t.elapsed().as_secs_f64() * 50.0);
            assert_eq!(n, 20);
        }
    }

    #[test]
    fn pictures_of_turned_displays_are_put_upright() {
        // an odd shape, larger than one square, and every pixel different
        let (w, h) = (45usize, 70usize);
        let seen: Vec<u8> = (0..w * h).flat_map(|i| (i as u32).to_le_bytes()).collect();
        for turn in [DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_ROTATE90, DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270] {
            let sideways = turn == DXGI_MODE_ROTATION_ROTATE90 || turn == DXGI_MODE_ROTATION_ROTATE270;
            let (tw, th) = if sideways { (h, w) } else { (w, h) };
            let mut delivered = vec![0u8; seen.len()];
            for (tx, ty) in (0..th).flat_map(|y| (0..tw).map(move |x| (x, y))) {
                let (x, y) = match turn {
                    DXGI_MODE_ROTATION_ROTATE90 => (th - 1 - ty, tx),
                    DXGI_MODE_ROTATION_ROTATE180 => (tw - 1 - tx, th - 1 - ty),
                    DXGI_MODE_ROTATION_ROTATE270 => (ty, tw - 1 - tx),
                    _ => (tx, ty),
                };
                delivered[(ty * tw + tx) * 4..][..4].copy_from_slice(&seen[(y * w + x) * 4..][..4]);
            }
            let (px, a, b) = upright(delivered, tw as u32, th as u32, turn);
            assert_eq!((a as usize, b as usize), (w, h), "{turn:?}");
            assert!(px == seen, "{turn:?}");
        }
    }
}
