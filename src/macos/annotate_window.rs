//! CoreGraphics + CoreText annotation renderer and AppKit floating overlay windows.
//! `Canvas.marks` stays capturable (`excluded = false`) so the vision model sees its own marks;
//! `Canvas.button` (close cross `×`) and `Pill` (top status bar) are excluded (`excluded = true`).

use crate::annotate::{Draw, Layer, Measure, P, Painter, Rf, Rgb};
use crate::macos::ui_bridge::{self, ShDrawCmd};
use crate::overlay::Bar;
use anyhow::Result;
use std::ffi::{CString, c_void};
use std::time::Duration;

fn whole(a: Rf) -> Rf {
    [a[0].floor(), a[1].floor(), a[2].ceil(), a[3].ceil()]
}

pub struct D2;

impl D2 {
    pub fn new() -> Result<Self> {
        Ok(Self)
    }

    fn render(&self, draws: &[Draw], area: Rf) -> Result<(i32, i32, Vec<u8>)> {
        let (w, h) = (((area[2] - area[0]) as i32).max(1), ((area[3] - area[1]) as i32).max(1));
        let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
        if draws.is_empty() {
            return Ok((w, h, bgra));
        }

        let mut pts_store: Vec<Vec<f32>> = vec![];
        let mut cstr_store: Vec<CString> = vec![];
        let mut cmds: Vec<ShDrawCmd> = Vec::with_capacity(draws.len());

        // Pre-populate backing Vecs so pointers remain valid through `sh_render_draws`.
        for d in draws {
            match d {
                Draw::Stroke { points, .. } => {
                    let flat: Vec<f32> = points.iter().flat_map(|&(x, y)| [x, y]).collect();
                    pts_store.push(flat);
                }
                Draw::Text { text, .. } | Draw::Words { text, .. } => {
                    cstr_store.push(CString::new(text.replace('\0', "")).unwrap_or_default());
                }
                Draw::Fill { .. } => {}
            }
        }

        let mut pi = 0usize;
        let mut si = 0usize;
        for d in draws {
            match d {
                Draw::Stroke { points: _, width, color, alpha } => {
                    let flat = &pts_store[pi];
                    pi += 1;
                    cmds.push(ShDrawCmd {
                        kind: 1,
                        x0: 0.0,
                        y0: 0.0,
                        x1: 0.0,
                        y1: 0.0,
                        width: *width,
                        r: color.0,
                        g: color.1,
                        b: color.2,
                        alpha: *alpha,
                        ellipse: false,
                        font: 0.0,
                        pad_x: 0.0,
                        pad_y: 0.0,
                        center: false,
                        has_plate: false,
                        plate_r: 0,
                        plate_g: 0,
                        plate_b: 0,
                        shown: 0.0,
                        soft: 0.0,
                        dot: 0.0,
                        points: flat.as_ptr(),
                        point_count: flat.len() / 2,
                        text: std::ptr::null(),
                    });
                }
                Draw::Fill { rect: [x0, y0, x1, y1], ellipse, color, alpha } => {
                    cmds.push(ShDrawCmd {
                        kind: 2,
                        x0: *x0,
                        y0: *y0,
                        x1: *x1,
                        y1: *y1,
                        width: 0.0,
                        r: color.0,
                        g: color.1,
                        b: color.2,
                        alpha: *alpha,
                        ellipse: *ellipse,
                        font: 0.0,
                        pad_x: 0.0,
                        pad_y: 0.0,
                        center: false,
                        has_plate: false,
                        plate_r: 0,
                        plate_g: 0,
                        plate_b: 0,
                        shown: 0.0,
                        soft: 0.0,
                        dot: 0.0,
                        points: std::ptr::null(),
                        point_count: 0,
                        text: std::ptr::null(),
                    });
                }
                Draw::Text { area: [x0, y0, x1, y1], text: _, font, pad, center, color, plate, alpha } => {
                    let s = &cstr_store[si];
                    si += 1;
                    let (has_plate, pr, pg, pb) = plate.map_or((false, 0, 0, 0), |c| (true, c.0, c.1, c.2));
                    cmds.push(ShDrawCmd {
                        kind: 3,
                        x0: *x0,
                        y0: *y0,
                        x1: *x1,
                        y1: *y1,
                        width: 0.0,
                        r: color.0,
                        g: color.1,
                        b: color.2,
                        alpha: *alpha,
                        ellipse: false,
                        font: *font,
                        pad_x: pad.0,
                        pad_y: pad.1,
                        center: *center,
                        has_plate,
                        plate_r: pr,
                        plate_g: pg,
                        plate_b: pb,
                        shown: 0.0,
                        soft: 0.0,
                        dot: 0.0,
                        points: std::ptr::null(),
                        point_count: 0,
                        text: s.as_ptr(),
                    });
                }
                Draw::Words { text: _, at, font, wide, color, plate, alpha, upto: _, ball: _ } => {
                    let s = &cstr_store[si];
                    si += 1;
                    let (x0, y0, x1, y1, has_plate, pr, pg, pb, pad_x, pad_y) = match plate {
                        Some(p) => (p.rect[0], p.rect[1], p.rect[2], p.rect[3], true, p.color.0, p.color.1, p.color.2, (at.0 - p.rect[0]).max(0.0), (at.1 - p.rect[1]).max(0.0)),
                        None => (at.0, at.1, at.0 + wide, area[3].max(at.1 + font * 1.6), false, 0, 0, 0, 0.0, 0.0),
                    };
                    cmds.push(ShDrawCmd {
                        kind: 3,
                        x0,
                        y0,
                        x1,
                        y1,
                        width: 0.0,
                        r: color.0,
                        g: color.1,
                        b: color.2,
                        alpha: *alpha,
                        ellipse: false,
                        font: *font,
                        pad_x,
                        pad_y,
                        center: false,
                        has_plate,
                        plate_r: pr,
                        plate_g: pg,
                        plate_b: pb,
                        shown: 0.0,
                        soft: 0.0,
                        dot: 0.0,
                        points: std::ptr::null(),
                        point_count: 0,
                        text: s.as_ptr(),
                    });
                }
            }
        }

        let ok = unsafe {
            ui_bridge::sh_render_draws(
                cmds.as_ptr(),
                cmds.len(),
                area[0],
                area[1],
                w as u32,
                h as u32,
                bgra.as_mut_ptr(),
            )
        };
        if !ok {
            anyhow::bail!("CoreGraphics 标注渲染失败");
        }
        Ok((w, h, bgra))
    }

    pub fn text(&self, text: &str, font: f32, max_w: f32) -> (f32, f32) {
        ui_bridge::text_measure(text, font, max_w)
    }

    pub fn layer(&mut self, draws: &[Draw], area: Rf) -> Result<Layer> {
        let area = whole(area);
        let (w, h, px) = self.render(draws, area)?;
        Ok(Layer { x: area[0] as i32, y: area[1] as i32, w, h, px })
    }
}

impl Measure for D2 {
    fn text(&self, text: &str, font: f32, max_w: f32) -> (f32, f32) {
        self.text(text, font, max_w)
    }
}

struct Sheet {
    ptr: *mut c_void,
    shown: bool,
}

unsafe impl Send for Sheet {}

impl Sheet {
    fn new(title: &str, excluded: bool, above_status: bool) -> Result<Self> {
        let c = CString::new(title).unwrap_or_default();
        let ptr = unsafe { ui_bridge::sh_layer_window_new(c.as_ptr(), excluded, above_status, None, std::ptr::null_mut()) };
        if ptr.is_null() {
            anyhow::bail!("无法创建透明叠加窗口：{title}");
        }
        Ok(Self { ptr, shown: false })
    }

    #[cfg(any(test, target_os = "macos"))]
    fn window_id(&self) -> u32 {
        unsafe { ui_bridge::sh_layer_window_id(self.ptr) }
    }

    fn hide(&mut self) {
        if std::mem::take(&mut self.shown) {
            unsafe { ui_bridge::sh_layer_window_hide(self.ptr) };
        }
    }

    fn show(&mut self, d2: &mut D2, draws: &[Draw], area: Option<Rf>) -> Result<()> {
        let Some(area) = area.filter(|_| !draws.is_empty()).map(whole) else {
            self.hide();
            return Ok(());
        };
        let (w, h, bgra) = d2.render(draws, area)?;
        unsafe {
            ui_bridge::sh_layer_window_show(
                self.ptr,
                bgra.as_ptr(),
                w as u32,
                h as u32,
                area[0] as i32,
                area[1] as i32,
                1.0,
            );
        }
        self.shown = true;
        Ok(())
    }
}

impl Drop for Sheet {
    fn drop(&mut self) {
        unsafe { ui_bridge::sh_layer_window_destroy(self.ptr) };
    }
}

pub struct Canvas {
    d2: D2,
    marks: Sheet,
    button: Sheet,
}

impl Canvas {
    pub fn new() -> Result<Self> {
        let marks = Sheet::new("sayhand ink", false, false)?;
        let button = Sheet::new("sayhand ink button", true, false)?;
        Ok(Self { d2: D2::new()?, marks, button })
    }

    #[cfg(any(test, target_os = "macos"))]
    pub fn window_ids(&self) -> (u32, u32) {
        (self.marks.window_id(), self.button.window_id())
    }
}

impl Measure for Canvas {
    fn text(&self, text: &str, font: f32, max_w: f32) -> (f32, f32) {
        self.d2.text(text, font, max_w)
    }
}

impl Painter for Canvas {
    fn show(&mut self, draws: &[Draw], area: Option<Rf>) -> Result<()> {
        self.marks.show(&mut self.d2, draws, area)
    }

    fn button(&mut self, draws: &[Draw], area: Option<Rf>) {
        let _ = self.button.show(&mut self.d2, draws, area);
    }

    fn pump(&mut self) {
        unsafe { ui_bridge::sh_ui_pump_once() };
    }
}

fn glow(at: Duration) -> [f32; 3] {
    const ROUND: f32 = 1.2;
    let t = at.as_secs_f32() % ROUND / ROUND;
    [0.0, 0.18, 0.36].map(|late| 0.25 + 0.75 * (std::f32::consts::TAU * (t - late)).cos().max(0.0))
}

fn pill(bar: &Bar, at: Duration, m: &impl Measure) -> (Vec<Draw>, P, Option<Rf>) {
    const STOP: &str = "停止";
    let k = bar.scale;
    let (font, side, s) = (13.0 * k, 14.0 * k, 4.5 * k);
    let ((tw, th), (sw, _)) = (m.text(&bar.text, font, 400.0 * k), m.text(STOP, font, 100.0 * k));
    let h = (th + 12.0 * k).ceil();
    let (dot, apart) = (2.2 * k, 7.5 * k);
    let left = side + if bar.moves { 2.0 * (apart + dot) + 9.0 * k } else { 0.0 };
    let line = left + tw + 12.0 * k;
    let word = line + 12.0 * k + 2.0 * s + 6.0 * k;
    let w = if bar.stop { word + sw + side } else { left + tw + side }.ceil();
    let plate = |r: Rf, color, alpha| Draw::Text { area: r, text: String::new(), font, pad: (0.0, h), center: false, color, plate: Some(color), alpha };
    let text = |x: f32, w: f32, t: &str, color| Draw::Text { area: [x, (h - th) / 2.0, x + w, (h + th) / 2.0], text: t.into(), font, pad: (0.0, 0.0), center: true, color, plate: None, alpha: 1.0 };
    let mut out = vec![
        plate([0.0, 0.0, w, h], Rgb(150, 150, 156), 0.5),
        plate([k, k, w - k, h - k], Rgb(40, 42, 48), 1.0),
        text(left, tw, &bar.text, if bar.stop { Rgb(190, 192, 198) } else { Rgb(255, 255, 255) }),
    ];
    if bar.moves {
        for (n, alpha) in glow(at).into_iter().enumerate() {
            let (x, y) = (side + dot + apart * n as f32, h / 2.0);
            out.push(Draw::Fill { rect: [x - dot, y - dot, x + dot, y + dot], ellipse: true, color: Rgb(255, 255, 255), alpha });
        }
    }
    if bar.stop {
        let (x, y) = (line + 12.0 * k + s, h / 2.0);
        out.push(Draw::Fill { rect: [line, h * 0.28, line + k.max(1.0), h * 0.72], ellipse: false, color: Rgb(110, 112, 118), alpha: 1.0 });
        out.push(Draw::Fill { rect: [x - s, y - s, x + s, y + s], ellipse: false, color: Rgb(255, 255, 255), alpha: 1.0 });
        out.push(text(word, sw, STOP, Rgb(255, 255, 255)));
    }
    (out, (w, h), bar.stop.then_some([line, 0.0, w, h]))
}

pub struct Pill {
    d2: D2,
    sheet: Sheet,
}

impl Pill {
    pub fn new() -> Result<Self> {
        let sheet = Sheet::new("sayhand pill", true, true)?;
        Ok(Self { d2: D2::new()?, sheet })
    }

    pub fn put(&mut self, bar: Option<&Bar>, at: Duration) -> Option<[i32; 4]> {
        let Some(bar) = bar else {
            self.sheet.hide();
            return None;
        };
        let (draws, (w, h), stop) = pill(bar, at, &self.d2);
        let [sx, sy, sw, _] = bar.screen;
        let top_inset = ui_bridge::display_top_inset(sx + sw / 2, sy + 10) as f32;
        let (x, y) = (sx as f32 + ((sw as f32 - w) / 2.0).round(), sy as f32 + top_inset + (6.0 * bar.scale).round());
        let shift = |r: Rf| [r[0] + x, r[1] + y, r[2] + x, r[3] + y];
        let draws: Vec<Draw> = draws
            .into_iter()
            .map(|d| match d {
                Draw::Fill { rect, ellipse, color, alpha } => Draw::Fill { rect: shift(rect), ellipse, color, alpha },
                Draw::Text { area, text, font, pad, center, color, plate, alpha } => Draw::Text { area: shift(area), text, font, pad, center, color, plate, alpha },
                d => d,
            })
            .collect();
        if self.sheet.show(&mut self.d2, &draws, Some([x, y, x + w, y + h])).is_err() {
            self.sheet.hide();
            return None;
        }
        stop.map(shift).map(|r| [r[0] as i32, r[1] as i32, r[2].ceil() as i32, r[3].ceil() as i32])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotate::{Look, Mark, Scene, Shape, cross, tests::SCREEN, union};
    use std::time::{Duration, Instant};

    #[test]
    fn text_is_measured_and_wraps() {
        let d = D2::new().unwrap();
        let (w1, h1) = d.text("点这里", 18.0, 500.0);
        assert!((40.0..80.0).contains(&w1) && (18.0..38.0).contains(&h1), "{w1} {h1}");
        let (w2, h2) = d.text(&"很长的一句话".repeat(20), 18.0, 300.0);
        assert!(w2 <= 300.0 && h2 > 4.0 * h1, "{w2} {h2}");
    }

    #[test]
    fn marks_are_painted_where_they_are() {
        let now = Instant::now();
        let mut d = D2::new().unwrap();
        let mut sc = Scene::default();
        let t = now + Duration::from_secs(3);
        let put = |sc: &mut Scene, id: &str, s: Shape, text: &str, plate: &str| {
            sc.put(Mark::new(id, s, text, Look::named("auto", plate, "auto"), SCREEN, now), now)
        };
        put(&mut sc, "ring", Shape::Circle([100.0, 100.0, 200.0, 140.0]), "", "auto");
        put(&mut sc, "tip", Shape::Text((40.0, 220.0)), "这里", "auto");
        put(&mut sc, "bare", Shape::Text((240.0, 220.0)), "这里", "none");
        put(&mut sc, "box", Shape::Box([260.0, 20.0, 380.0, 80.0]), "模型", "blue");
        let draws = sc.draws(t, &d);
        let mut under = vec![255u8; 400 * 300 * 4];
        d.layer(&draws, union(&sc.areas(t, &d)).unwrap()).unwrap().onto(&mut under, 400, (0, 0));
        let px = |x: usize, y: usize| &under[(y * 400 + x) * 4..][..4];
        assert_eq!(px(150, 120), &[255, 255, 255, 255], "the inside of the circle is left alone");
        assert_eq!(px(5, 5), &[255, 255, 255, 255]);
        let row: Vec<&[u8]> = (40..100).map(|x| px(x, 120)).collect();
        assert!(row.iter().any(|p| p[0] > 200 && p[1] < 150), "violet line crosses y=120");
        let p = px(43, 232);
        assert!(p[0] < 90 && p[1] < 90, "dark plate {p:?}");
        assert_eq!(px(243, 232), &[255; 4], "no plate");
        let row: Vec<u8> = (250..290).map(|x| px(x, 240)[0]).collect();
        assert!(row.iter().any(|&v| v < 150) && row.contains(&255), "white letters with a dark edge can be read on white: {row:?}");
        let p = px(265, 70);
        assert!(p[0] > 220 && p[2] < 50, "a blue box: {p:?}");
        let mut under = vec![255u8; 100 * 50 * 4];
        d.layer(&draws, [0.0, 0.0, 400.0, 300.0]).unwrap().onto(&mut under, 100, (30, 210));
        assert!(under[(22 * 100 + 13) * 4] < 90);
    }

    #[test]
    fn the_closing_button_is_a_cross() {
        let mut d = D2::new().unwrap();
        let r = [10.0, 10.0, 32.0, 32.0];
        for (hot, red) in [(false, false), (true, true)] {
            let mut under = vec![0u8; 42 * 42 * 4];
            d.layer(&cross(r, hot), r).unwrap().onto(&mut under, 42, (0, 0));
            let px = |x: usize, y: usize| &under[(y * 42 + x) * 4..][..4];
            assert!(px(21, 21)[..3].iter().all(|&v| v > 200), "{:?}", px(21, 21));
            assert_eq!(px(21, 15)[2] > 200, red, "red while the mouse is on it: {:?}", px(21, 15));
            assert_eq!(&px(11, 11)[..3], [0; 3], "round");
        }
    }

    fn bar(text: &str, stop: bool, scale: f32) -> Bar {
        Bar { text: text.into(), stop, moves: stop, screen: [0, 0, 1920, 1080], scale }
    }

    #[test]
    fn the_bar_is_small_and_has_a_button_when_there_is_something_to_stop() {
        let d = D2::new().unwrap();
        for (text, stop) in [("聆听中", false), ("执行中", true), ("比较三款显卡的价格", true)] {
            let (draws, size, button) = pill(&bar(text, stop, 1.0), Duration::ZERO, &d);
            assert_eq!((button.is_some(), draws.len()), (stop, if stop { 9 } else { 3 }));
            assert!(size.1 < 42.0 && size.0 < 300.0 && button.is_none_or(|b| b[2] <= size.0 && b[3] <= size.1 && b[2] - b[0] > 50.0), "{size:?} {button:?}");
        }
    }

    #[test]
    fn what_moves_in_the_bar_never_stands_still_and_never_moves_the_button() {
        let d = D2::new().unwrap();
        let at = |ms: u64| pill(&bar("执行中", true, 1.0), Duration::from_millis(ms), &d);
        let bright = |ms: u64| {
            at(ms)
                .0
                .iter()
                .filter_map(|d| if let Draw::Fill { ellipse: true, alpha, .. } = d { Some((alpha * 100.0) as i32) } else { None })
                .collect::<Vec<_>>()
        };
        for ms in (0..6000).step_by(80) {
            assert!(bright(ms).len() == 3 && bright(ms).iter().all(|b| (20..=100).contains(b)), "{:?}", bright(ms));
            assert_ne!(bright(ms), bright(ms + 160), "at {ms}");
            assert_eq!((at(ms).1, at(ms).2), (at(0).1, at(0).2));
        }
    }
}
