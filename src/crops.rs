//! What DeepSeek gets to see. Its servers make every picture smaller until it fits in, so a bigger one shows no more: to show small things
//! clearly, a part of the screen has to be sent as a picture of its own. Where to press is always said in pixels of the whole screen.
use crate::action::{Fields, placed_on_parts};
use crate::frame::{Frame, encode};
use crate::wire::GRID;
use anyhow::Result;
use serde_json::{Value, json};

/// From the calculator in DeepSeek's documentation (docs "Token Usage"): a picture is laid out in cells of 42x42 pixels and is made
/// smaller until `rows * (columns + 1) + 2` is at most 1024. Sides that are no multiple of 14 are stretched to one.
const CELL: f64 = 42.0;
const GRAIN: f64 = 14.0;
const MOST: u32 = 1024;
/// Nothing gets clearer by enlarging it more than this.
const ZOOM: f64 = 3.0;
/// The least there is to see of the screen around something that is enlarged, in pixels at 100 % scaling: without it one cannot tell what it is.
const AROUND: (f64, f64) = (400.0, 300.0);
const LEAST: (f64, f64) = (240.0, 180.0);
/// So much of the screen around a place is looked at once more before something small is pressed there, in pixels at 100 % scaling, and
/// so many times larger. Tried on 36 targets: larger still, or less of the screen, did not hit more often.
const NEAR: (f64, f64) = (480.0, 270.0);
const NEARER: f64 = 2.0;
/// That is how large the picture of it is, unless the screen is scaled to more than 200 %.
pub const CLOSE: (u32, u32) = ((NEAR.0 * NEARER) as u32, (NEAR.1 * NEARER) as u32);

/// The largest size in which a picture of this shape arrives as it was sent, at most `zoom` times as large as it is.
pub fn kept(w: u32, h: u32, zoom: f64) -> (u32, u32) {
    let (w, h) = (w.max(1) as f64, h.max(1) as f64);
    let fits = |columns: u32| (columns as f64 * CELL / w).min(((MOST - 2) / (columns + 1)) as f64 * CELL / h);
    let k = (1..MOST / 2).map(fits).fold(0.0, f64::max).min(zoom);
    let side = |n: f64| ((n * k / GRAIN + 1e-6).floor().max(1.0) * GRAIN) as u32;
    (side(w), side(h))
}

/// The same for a service nobody here knows. What many of them make smaller is a picture of more than 1568 cells of 28x28 pixels, or with a
/// longer side than that: then where something is on it is no longer where it was. That is Claude's limit, and lower than the others'.
pub fn for_anybody(w: u32, h: u32, zoom: f64) -> (u32, u32) {
    const LIMIT: u32 = 1568;
    const SIDE: f64 = 28.0;
    let side = |n: u32, k: f64| ((n.max(1) as f64 * k).floor() as u32).max(1);
    let fits = |k: f64| {
        let (w, h) = (side(w, k), side(h, k));
        w.max(h) <= LIMIT && (w as f64 / SIDE).ceil() * (h as f64 / SIDE).ceil() <= LIMIT as f64
    };
    // half a percent at a time
    let mut k = zoom;
    while !fits(k) {
        k *= 0.995;
    }
    (side(w, k), side(h, k))
}

/// A picture of this size has been tried with the service: what a screen of 16:9 is sent in at the most.
pub const TRIED: (u32, u32) = (1722, 966);

/// How large a picture may be so that nobody makes it smaller.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Limit {
    /// DeepSeek: it is known what becomes of a picture.
    Known,
    /// One of the size `TRIED` arrives there as it was sent.
    Tried,
    /// It is not known what the service does to large pictures, or it does make them smaller.
    Anybody,
}

impl Limit {
    /// The largest size for something of this shape, at most `zoom` times as large as it is.
    pub fn size(self, w: u32, h: u32, zoom: f64) -> (u32, u32) {
        match self {
            Self::Known => kept(w, h, zoom),
            // no side longer than the one that was tried
            Self::Tried => kept(w, h, zoom.min(TRIED.0 as f64 / w.max(h).max(1) as f64)),
            Self::Anybody => for_anybody(w, h, zoom),
        }
    }
}

/// One more picture that goes along with the whole screen, for this one question.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    /// The part of the screen: left, top, right, bottom in its own pixels.
    pub area: [u32; 4],
    /// The size of the picture that shows it.
    pub size: (u32, u32),
    /// Where to draw the ring, in pixels of the screen.
    pub ring: Option<(i32, i32)>,
    pub text: String,
    /// The model names it by this number. 0: it has none, and stands for the whole screen.
    pub number: i64,
    /// What the model counts in on it.
    pub counts: (u32, u32),
    /// Nobody asked for it: it goes along with this question only, and is left out when the conversation is told again.
    pub once: bool,
}

/// The screen and the picture that shows all of it.
#[derive(Clone, Copy)]
pub struct Whole {
    pub screen: (u32, u32),
    pub sent: (u32, u32),
    /// Display scaling, 1.0 at 100 %.
    pub scale: f64,
    pub limit: Limit,
}

impl Whole {
    /// Pixels of the picture for one of the screen.
    fn k(&self) -> (f64, f64) {
        (self.sent.0 as f64 / self.screen.0 as f64, self.sent.1 as f64 / self.screen.1 as f64)
    }

    fn view(&self, area: [u32; 4], ring: Option<(i32, i32)>, what: &str) -> View {
        let (w, h) = (area[2] - area[0], area[3] - area[1]);
        let (size, k) = (self.limit.size(w, h, ZOOM), self.k());
        let on = |v: u32, k: f64| (v as f64 * k).round() as i32;
        // whoever counts in thousandths does so on every picture
        let counts = if self.sent == GRID { GRID } else { size };
        // how to work out a place on the whole screen is not said: told so, the model did it, slowly, and was further off than without
        let text = format!("{what} It shows ({}, {}) to ({}, {}) of the whole screen below.", on(area[0], k.0), on(area[1], k.1), on(area[2], k.0), on(area[3], k.1));
        View { area, size, ring, text, number: 0, counts, once: true }
    }

    /// This much around a point, or as much as there is; at the edge it is moved so that it stays on the screen.
    fn around(&self, at: (f64, f64), size: (f64, f64)) -> [u32; 4] {
        let side = |at: f64, size: f64, all: u32| {
            let size = size.min(all as f64).round();
            let from = (at - size / 2.0).round().clamp(0.0, all as f64 - size);
            (from as u32, (from + size) as u32)
        };
        let (x, y) = (side(at.0, size.0, self.screen.0), side(at.1, size.1, self.screen.1));
        [x.0, y.0, x.1, y.1]
    }

    /// What the model wants to see enlarged: two corners on the whole picture.
    pub fn closer(&self, c: [i32; 4]) -> View {
        let k = self.k();
        let on = |v: i32, k: f64, all: u32| (v as f64 / k).clamp(0.0, all as f64);
        let (x0, x1) = (on(c[0].min(c[2]), k.0, self.screen.0), on(c[0].max(c[2]), k.0, self.screen.0));
        let (y0, y1) = (on(c[1].min(c[3]), k.1, self.screen.1), on(c[1].max(c[3]), k.1, self.screen.1));
        View { once: false, ..self.view(self.roomy([x0, y0, x1, y1]), None, "The part of the screen you wanted to see, enlarged.") }
    }

    /// This part of the screen, or more of what is around it if one could not tell what it is.
    pub fn roomy(&self, [x0, y0, x1, y1]: [f64; 4]) -> [u32; 4] {
        let size = ((x1 - x0).max(LEAST.0 * self.scale), (y1 - y0).max(LEAST.1 * self.scale));
        self.around(((x0 + x1) / 2.0, (y0 + y1) / 2.0), size)
    }

    /// The size a picture of all of it is made in. Whoever counts in thousandths does not care how large it is.
    pub fn encoded_in(&self) -> (u32, u32) {
        if self.sent == GRID { kept(self.screen.0, self.screen.1, 1.0) } else { self.sent }
    }

    /// What is around a point of the whole picture, for a second look at it.
    pub fn near(&self, at: (i32, i32)) -> View {
        let (k, size) = (self.k(), (NEAR.0 * self.scale, NEAR.1 * self.scale));
        let area = self.around((at.0 as f64 / k.0, at.1 as f64 / k.1), size);
        // far below what DeepSeek makes smaller, so it need not fit its cells
        let k = (NEARER / self.scale).max(1.0);
        let side = |i: usize| ((area[i + 2] - area[i]) as f64 * k).round() as u32;
        let size = (side(0), side(1));
        View { area, size, ring: None, text: String::new(), number: 0, counts: size, once: true }
    }

    /// The middle of this pixel of the picture, in pixels of the screen.
    pub fn on_screen(&self, at: (i32, i32)) -> (f64, f64) {
        let k = self.k();
        ((at.0 as f64 + 0.5) / k.0, (at.1 as f64 + 0.5) / k.1)
    }

    /// The pixel of the picture that shows this point of the screen.
    pub fn on_picture(&self, at: (f64, f64)) -> (i32, i32) {
        let k = self.k();
        ((at.0 * k.0).floor() as i32, (at.1 * k.1).floor() as i32)
    }

    /// The point of the whole picture that a point on this part of it is.
    pub fn on_whole(&self, v: &View, at: (f64, f64)) -> (i32, i32) {
        let k = self.k();
        let side = |i: usize, at: f64, size: u32, k: f64| ((v.area[i] as f64 + at * (v.area[i + 2] - v.area[i]) as f64 / size as f64) * k).round() as i32;
        (side(0, at.0, v.size.0, k.0), side(1, at.1, v.size.1, k.1))
    }

    /// Places the model has written on one of these enlarged parts, as places on the whole picture. One that is on no such part, or beside
    /// it, is taken away: nobody can know where it is meant to be. `complete`: nothing more is to come of this call.
    pub fn read(&self, views: &[View], name: &str, f: &mut Fields, complete: bool) {
        if views.is_empty() && f.closed.get("on").is_none() || !placed_on_parts(name) {
            return;
        }
        let number = f.closed.get("on").and_then(|v| v.as_i64().or_else(|| v.as_str()?.trim().parse().ok()));
        // whoever leaves it out means the whole screen, but it may still be on its way
        if number == Some(0) || number.is_none() && complete {
            return;
        }
        let view = views.iter().find(|v| number == Some(v.number));
        let place = |x: f64, y: f64| {
            let v = view.filter(|v| (0.0..=v.counts.0 as f64).contains(&x) && (0.0..=v.counts.1 as f64).contains(&y))?;
            Some(self.on_whole(v, (x * v.size.0 as f64 / v.counts.0 as f64, y * v.size.1 as f64 / v.counts.1 as f64)))
        };
        for (x, y) in [("x", "y"), ("to_x", "to_y")] {
            let (Some(a), Some(b)) = (f.closed.get(x).and_then(Value::as_f64), f.closed.get(y).and_then(Value::as_f64)) else {
                // one of them alone cannot be worked out
                f.closed.remove(x);
                f.closed.remove(y);
                continue;
            };
            match place(a, b) {
                Some(at) => {
                    f.closed.insert(x.into(), at.0.into());
                    f.closed.insert(y.into(), at.1.into());
                }
                None => {
                    f.closed.remove(x);
                    f.closed.remove(y);
                }
            }
        }
        if let Some(Value::Array(all)) = f.closed.get_mut("points").or(f.open.as_mut().filter(|o| o.0 == "points").map(|o| &mut o.1)) {
            for p in all {
                *p = p.get(0).and_then(Value::as_f64).zip(p.get(1).and_then(Value::as_f64)).and_then(|(x, y)| place(x, y)).map_or(Value::Null, |(x, y)| json!([x, y]));
            }
        }
    }

    /// Where the last press was. Whether it did anything is not for us to say.
    pub fn pressed(&self, at: (i32, i32)) -> View {
        let (k, size) = (self.k(), (AROUND.0 * self.scale, AROUND.1 * self.scale));
        let there = ((at.0 as f64 * k.0).round(), (at.1 as f64 * k.1).round());
        let what = format!("The place of your last press, enlarged, as it looks now. The middle of the red ring is the very point you pressed, ({}, {}). Whether it did what you wanted is for you to see.", there.0, there.1);
        self.view(self.around((at.0 as f64, at.1 as f64), size), Some(at), &what)
    }
}

impl View {
    /// From now on the model can say that a place is on this one.
    pub fn numbered(&mut self, number: i64) {
        self.number = number;
        self.text = format!("Enlarged picture {number}. {} To point at something you see on it, write \"on\":{number} and count x and y on this picture, {}x{} pixels:", self.text, self.counts.0, self.counts.1);
    }

    pub fn jpeg(&self, f: &Frame, quality: u8) -> Result<Vec<u8>> {
        let mut px = f.part(self.area, self.size)?;
        if let Some(at) = self.ring {
            let k = |i: usize, size: u32| size as f64 / (self.area[i + 2] - self.area[i]) as f64;
            let middle = ((at.0 as f64 + 0.5 - self.area[0] as f64) * k(0, self.size.0), (at.1 as f64 + 0.5 - self.area[1] as f64) * k(1, self.size.1));
            ring(&mut px, self.size, middle);
        }
        encode(&px, self.size, quality)
    }
}

/// The whole picture in this size, with a small red cross where something was pressed, in pixels of the screen. Only this copy has it.
pub fn crossed(f: &Frame, at: (i32, i32), size: (u32, u32), quality: u8) -> Result<Vec<u8>> {
    let mut px = f.part([0, 0, f.w, f.h], size)?;
    let on = |v: i32, to: u32, of: u32| (v as f64 + 0.5) * to as f64 / of as f64;
    cross(&mut px, size, (on(at.0, size.0, f.w), on(at.1, size.1, f.h)));
    encode(&px, size, quality)
}

/// Four short lines that would meet at the point. It stays free itself: what lies there has to be seen.
fn cross(px: &mut [u8], (w, h): (u32, u32), (cx, cy): (f64, f64)) {
    const FREE: f64 = 5.0;
    const END: f64 = 13.0;
    let reach = END as i32 + 2;
    for y in (cy as i32 - reach).max(0)..(cy as i32 + reach + 1).min(h as i32) {
        for x in (cx as i32 - reach).max(0)..(cx as i32 + reach + 1).min(w as i32) {
            let (dx, dy) = ((x as f64 + 0.5 - cx).abs(), (y as f64 + 0.5 - cy).abs());
            let (along, across) = (dx.max(dy), dx.min(dy));
            let color = match () {
                _ if (FREE..=END).contains(&along) && across <= 1.0 => [0, 0, 230],
                _ if (FREE - 1.0..=END + 1.0).contains(&along) && across <= 2.0 => [255, 255, 255],
                _ => continue,
            };
            let i = (y as usize * w as usize + x as usize) * 4;
            px[i..i + 3].copy_from_slice(&color);
        }
    }
}

/// A red ring with a white edge and four short lines that point at its middle, which stays free: what was pressed has to be seen.
fn ring(px: &mut [u8], (w, h): (u32, u32), (cx, cy): (f64, f64)) {
    const R: f64 = 20.0;
    let reach = (R + 16.0) as i32;
    for y in (cy as i32 - reach).max(0)..(cy as i32 + reach + 1).min(h as i32) {
        for x in (cx as i32 - reach).max(0)..(cx as i32 + reach + 1).min(w as i32) {
            let (dx, dy) = ((x as f64 + 0.5 - cx).abs(), (y as f64 + 0.5 - cy).abs());
            let line = |along: f64, across: f64| if (R..R + 12.0).contains(&along) { across } else { f64::MAX };
            let off = ((dx.hypot(dy) - R).abs()).min(line(dx, dy)).min(line(dy, dx));
            let color = if off <= 2.0 { [0, 0, 230] } else if off <= 4.0 { [255, 255, 255] } else { continue };
            let i = (y as usize * w as usize + x as usize) * 4;
            px[i..i + 3].copy_from_slice(&color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The calculator of the documentation, for comparison: the size a picture has for the model, and its tokens.
    fn arrives(w: u32, h: u32) -> (u32, u32, u32) {
        let (mut w, mut h) = (w as f64, h as f64);
        if w * h < 295_936.0 {
            let k = (295_936.0 / (w * h)).sqrt();
            (w, h) = ((w * k).trunc(), (h * k).trunc());
        }
        let tokens = |w: f64, h: f64| {
            let cells = |n: f64| ((n / GRAIN).floor() / 3.0).ceil();
            cells(h) * (cells(w) + 1.0) + 2.0
        };
        let (a, b) = ((w / GRAIN).ceil() * GRAIN, (h / GRAIN).ceil() * GRAIN);
        if tokens(a, b) <= 1024.0 {
            return (a as u32, b as u32, tokens(a, b) as u32);
        }
        let n = h / w;
        let columns = (1022.0 / n + 0.25).sqrt() - 0.5;
        let k = (columns.floor() * CELL / w).min((columns * n).floor() * CELL / h);
        let (a, b) = ((w * k / GRAIN).floor() * GRAIN, (h * k / GRAIN).floor() * GRAIN);
        (a as u32, b as u32, tokens(a, b) as u32)
    }

    #[test]
    fn a_cross_marks_a_place_and_leaves_it_free() {
        let (w, h) = (60, 40);
        let mut px = vec![9; (w * h * 4) as usize];
        cross(&mut px, (w, h), (30.5, 20.5));
        let at = |x: u32, y: u32| px[((y * w + x) * 4) as usize..][..3].to_vec();
        for (x, y) in [(30, 10), (30, 30), (20, 20), (40, 20)] {
            assert_eq!(at(x, y), [0, 0, 230], "({x}, {y})");
        }
        for (x, y) in [(30, 20), (28, 22), (22, 12), (30, 3), (59, 20)] {
            assert_eq!(at(x, y), [9, 9, 9], "({x}, {y})");
        }
        // at the edge only a part of it is there
        cross(&mut px, (w, h), (0.5, 39.5));
        assert_eq!(px.len(), (w * h * 4) as usize);
    }

    #[test]
    fn a_picture_that_nobody_makes_smaller() {
        assert_eq!(for_anybody(1280, 720, 1.0), (1280, 720));
        for (w, h) in [(1920, 1080), (2560, 1440), (3840, 2160), (3440, 1440), (1080, 1920), (5120, 1440)] {
            let (a, b) = for_anybody(w, h, 1.0);
            assert!(a.max(b) <= 1568 && a.div_ceil(28) * b.div_ceil(28) <= 1568, "{a}x{b}");
            assert!((a as f64 / b as f64 - w as f64 / h as f64).abs() < 0.02 && (a * b > 1_100_000 || a.max(b) > 1550), "{a}x{b} is smaller than it has to be");
            let (a, b) = Limit::Tried.size(w, h, 1.0);
            assert!(a.max(b) <= TRIED.0 && a * b <= TRIED.0 * TRIED.1 && (a.max(b) > 1700 || a * b > 1_600_000), "{w}x{h}: {a}x{b}");
        }
        assert_eq!((Limit::Tried.size(1920, 1080, 1.0), Limit::Tried.size(2560, 1440, 1.0), Limit::Tried.size(1280, 720, 1.0)), (TRIED, TRIED, kept(1280, 720, 1.0)));
        // a line of text, enlarged
        assert_eq!((Limit::Tried.size(1500, 60, ZOOM).0, Limit::Known.size(1500, 60, ZOOM).0), (TRIED.0, 4494));
    }

    /// Whoever says in thousandths where something is does so on a part of the screen as well.
    #[test]
    fn thousandths_on_a_part_of_the_screen() {
        let mut v = Whole { sent: GRID, ..DESK }.closer([500, 500, 700, 700]);
        v.numbered(1);
        let on = |at: u32, all: u32| (at as f64 * 1000.0 / all as f64).round();
        assert!(v.text.contains(&format!("It shows ({}, {}) to ({}, {})", on(v.area[0], 2560), on(v.area[1], 1440), on(v.area[2], 2560), on(v.area[3], 1440))), "{}", v.text);
        assert!(v.text.ends_with("1000x1000 pixels:") && v.size != GRID, "{}", v.text);
        // its far corner is the far corner of the part
        let there = placed(Whole { sent: GRID, ..DESK }, &v, (1000.0, 1000.0));
        assert_eq!((there.0 as f64, there.1 as f64), (on(v.area[2], 2560), on(v.area[3], 1440)));
    }

    #[test]
    fn what_we_send_is_what_it_sees() {
        // what the calculator on their page says about a picture of 1920x1080, and about a screen of 2560x1440 as it is
        assert_eq!((arrives(1920, 1080), arrives(2560, 1440).2), ((1708, 966, 968), 968));
        assert_eq!(kept(2560, 1440, 1.0), (1722, 966));
        for (w, h) in [(2560, 1440), (1920, 1080), (3840, 2160), (1440, 2560), (1920, 1200), (3440, 1440), (1366, 768), (1357, 1440), (400, 300), (2560, 180), (300, 1400)] {
            for zoom in [1.0, ZOOM] {
                let (a, b) = kept(w, h, zoom);
                assert!(a as f64 <= w as f64 * zoom && b as f64 <= h as f64 * zoom, "{w}x{h}: {a}x{b}");
                let there = arrives(a, b);
                if a * b >= 295_936 {
                    assert_eq!((there.0, there.1), (a, b), "{w}x{h} at most {zoom} times");
                }
                assert!(there.2 <= 1024);
                assert!((a as f64 / b as f64 / (w as f64 / h as f64) - 1.0).abs() < 0.08, "{w}x{h}: {a}x{b} is another shape");
            }
        }
    }

    const DESK: Whole = Whole { screen: (2560, 1440), sent: (1722, 966), scale: 1.0, limit: Limit::Known };

    /// A press the model has placed on this part, as a place on the whole picture.
    fn placed(whole: Whole, v: &View, (x, y): (f64, f64)) -> (i64, i64) {
        let mut f = crate::action::fields(&json!({"on": v.number, "x": x, "y": y}).to_string());
        whole.read(std::slice::from_ref(v), "click", &mut f, true);
        (f.closed["x"].as_i64().unwrap(), f.closed["y"].as_i64().unwrap())
    }

    #[test]
    fn a_point_on_a_part_is_found_on_the_whole_screen() {
        let mut views = [DESK.closer([700, 340, 900, 700]), DESK.closer([0, 0, 1722, 30]), DESK.closer([1700, 960, 1722, 966]), DESK.pressed((951, 871)), DESK.pressed((2, 1438))];
        for (n, v) in (1..).zip(&mut views) {
            v.numbered(n);
            let [x0, y0, x1, y1] = v.area;
            assert!(x0 < x1 && y0 < y1 && x1 <= 2560 && y1 <= 1440, "{v:?}");
            // corners and middle: from the part to the whole picture, and from there to the screen as a click goes
            for (a, b) in [(0.02, 0.02), (0.5, 0.5), (0.98, 0.97)] {
                let real = (x0 as f64 + (x1 - x0) as f64 * a, y0 as f64 + (y1 - y0) as f64 * b);
                let on = placed(DESK, v, (v.size.0 as f64 * a, v.size.1 as f64 * b));
                let click = crate::frame::to_native(on.0 as i32, on.1 as i32, DESK.sent, DESK.screen);
                assert!((click.0 as f64 - real.0).abs() <= 2.5 && (click.1 as f64 - real.1).abs() <= 2.5, "{real:?} became {click:?}: {}", v.text);
            }
        }
    }

    #[test]
    fn a_second_look_finds_the_same_place() {
        for (screen, scale) in [((2560, 1440), 1.0), ((3840, 2160), 1.5), ((1366, 768), 1.0), ((1440, 2560), 1.25)] {
            let w = Whole { screen, sent: kept(screen.0, screen.1, 1.0), scale, limit: Limit::Known };
            for at in [(700, 80), (3, 5), (w.sent.0 as i32 - 2, w.sent.1 as i32 - 2)] {
                let v = w.near(at);
                let (a, b) = (v.area[2] - v.area[0], v.area[3] - v.area[1]);
                assert!((a as f64 - 480.0 * scale).abs() < 1.0 && (b as f64 - 270.0 * scale).abs() < 1.0, "{v:?}");
                assert!(v.area[2] <= screen.0 && v.area[3] <= screen.1 && v.size.0 as f64 >= 0.95 * a as f64, "{v:?}");
                // where the place itself is on the part, and back
                let on = |i: usize, at: i32, sent: u32, all: u32, size: u32, side: u32| (at as f64 * all as f64 / sent as f64 - v.area[i] as f64) * size as f64 / side as f64;
                let there = (on(0, at.0, w.sent.0, screen.0, v.size.0, a), on(1, at.1, w.sent.1, screen.1, v.size.1, b));
                assert_eq!(w.on_whole(&v, there), at);
            }
        }
    }

    #[test]
    fn the_ring_is_around_the_very_point() {
        let mut f = Frame::new(2560, 1440, vec![128; 2560 * 1440 * 4]);
        // one dark dot where it was pressed
        for (x, y) in [(951, 871), (952, 871), (951, 872), (952, 872)] {
            let i = (y * 2560 + x) * 4;
            f.bgra[i..i + 3].copy_from_slice(&[0, 0, 0]);
        }
        let v = DESK.pressed((951, 871));
        assert!(v.text.contains("(640, 584)") && !v.text.contains("miss"), "{}", v.text);
        let im = image::load_from_memory(&v.jpeg(&f, 95).unwrap()).unwrap().into_rgb8();
        assert_eq!((im.width(), im.height()), v.size);
        let mean = |hit: &dyn Fn(&image::Rgb<u8>) -> bool| {
            let p: Vec<_> = im.enumerate_pixels().filter(|(_, _, c)| hit(c)).map(|(x, y, _)| (x as f64, y as f64)).collect();
            assert!(!p.is_empty());
            (p.iter().map(|p| p.0).sum::<f64>() / p.len() as f64, p.iter().map(|p| p.1).sum::<f64>() / p.len() as f64)
        };
        let (dot, red) = (mean(&|c| c.0.iter().all(|&v| v < 40)), mean(&|c| c.0[0] > 180 && c.0[1] < 90));
        assert!((dot.0 - red.0).abs() < 3.0 && (dot.1 - red.1).abs() < 3.0, "{dot:?} {red:?}");
    }
}
