//! Several pictures of one place on one sheet, each with its number above it.
use crate::crops::{Limit, TRIED};
use crate::film_store::Still;
use crate::frame::Frame;
use anyhow::Result;

const GAP: u32 = 6;
/// The room for the number above each picture.
const LABEL: u32 = 18;
const PAPER: [u8; 4] = [40, 40, 40, 255];
const INK: [u8; 4] = [255; 4];
/// Sides that are no multiple of this are stretched to one by DeepSeek.
const GRAIN: u32 = 14;
/// So many are worked on at the same time: the model waits for them.
const AT_ONCE: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    columns: u32,
    /// The size of each picture.
    cell: (u32, u32),
    /// The size of the sheet.
    pub size: (u32, u32),
    /// How large each is shown, 1.0: as on the screen.
    pub scale: f64,
}

impl Layout {
    /// The one on which `count` pictures of this size are largest, without enlarging them. Nobody makes the sheet smaller on its way, and it is
    /// no long strip.
    pub fn of(count: u32, picture: (u32, u32), limit: Limit) -> Self {
        let largest = |columns| {
            let mut l = Self::with(count, columns, picture, 1.0);
            while limit.size(l.size.0, l.size.1, 1.0) != l.size || l.size.0.max(l.size.1) > TRIED.0 {
                l = Self::with(count, columns, picture, l.scale * 0.98);
            }
            l
        };
        (1..=count.max(1)).map(largest).max_by(|a, b| a.scale.total_cmp(&b.scale)).expect("there is one")
    }

    fn with(count: u32, columns: u32, (w, h): (u32, u32), scale: f64) -> Self {
        let side = |n: u32| ((n as f64 * scale) as u32).max(1);
        let (cell, rows) = ((side(w), side(h)), count.div_ceil(columns));
        let size = (columns * (cell.0 + GAP) - GAP, rows * (LABEL + cell.1 + GAP) - GAP);
        Self { columns, cell, size: (size.0.next_multiple_of(GRAIN), size.1.next_multiple_of(GRAIN)), scale }
    }

    /// The sheet with this part of each of them.
    pub fn draw(&self, stills: &[Still], area: [u32; 4]) -> Result<Vec<u8>> {
        let (row, line) = (self.size.0 as usize * 4, self.cell.0 as usize * 4);
        let mut px = PAPER.repeat((self.size.0 * self.size.1) as usize);
        for (i, part) in (0..).zip(at_once(stills, |s| Frame::from_jpeg(&s.jpeg)?.part(area, self.cell))) {
            let (x, y) = (i % self.columns * (self.cell.0 + GAP), i / self.columns * (LABEL + self.cell.1 + GAP));
            number(&mut px, self.size, (x + 2, y + 2), i + 1);
            for (r, from) in part?.chunks_exact(line).enumerate() {
                let to = ((y + LABEL) as usize + r) * row + x as usize * 4;
                px[to..to + line].copy_from_slice(from);
            }
        }
        Ok(px)
    }
}

/// The same for each of them, on several cores.
pub fn at_once<T: Sync, R: Send>(all: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    std::thread::scope(|s| {
        let share = all.len().div_ceil(AT_ONCE).max(1);
        let parts: Vec<_> = all.chunks(share).map(|c| s.spawn(|| c.iter().map(&f).collect::<Vec<_>>())).collect();
        parts.into_iter().flat_map(|p| p.join().expect("it does not panic")).collect()
    })
}

/// The digits, row by row, five dots wide.
const DIGITS: [[u8; 7]; 10] = [
    [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
    [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
    [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111],
    [0b11111, 0b00010, 0b00100, 0b00010, 0b00001, 0b10001, 0b01110],
    [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
    [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
    [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
    [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
    [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
    [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
];

/// A number with its top left corner here. Every dot is two pixels wide and high; what goes over the edge is left out.
fn number(px: &mut [u8], (w, h): (u32, u32), at: (u32, u32), n: u32) {
    for (i, c) in (0..).zip(n.to_string().bytes()) {
        for (y, dots) in (0..).zip(DIGITS[(c - b'0') as usize]) {
            for x in (0..5).filter(|x| dots >> (4 - x) & 1 == 1) {
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (x, y) = (at.0 + (i * 6 + x) * 2 + dx, at.1 + y * 2 + dy);
                    if x < w && y < h {
                        px[((y * w + x) * 4) as usize..][..4].copy_from_slice(&INK);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::tests::flat;
    use std::time::Instant;

    #[test]
    fn as_large_as_they_arrive() {
        for limit in [Limit::Known, Limit::Tried, Limit::Anybody] {
            for picture in [(960, 420), (1280, 720), (240, 180), (2560, 60), (64, 1400)] {
                for count in [1, 2, 5, 17, 40] {
                    let l = Layout::of(count, picture, limit);
                    assert_eq!(limit.size(l.size.0, l.size.1, 1.0), l.size, "{count} of {picture:?}");
                    assert!(l.scale <= 1.0 && l.size.0.max(l.size.1) <= TRIED.0 && l.columns * count.div_ceil(l.columns) >= count);
                }
            }
        }
        assert_eq!(Layout::of(5, (400, 192), Limit::Known).scale, 1.0, "a few small ones stay as they are");
        let l = Layout::of(40, (960, 420), Limit::Known);
        assert!(l.cell.0 > 240 && l.cell.1 > 105, "{l:?}");
    }

    #[test]
    fn each_has_its_place_and_its_number() {
        let still = |v| Still { at: Instant::now(), jpeg: flat(200, 120, v).jpeg_in(95, (200, 120)).unwrap().into(), changed: [].into() };
        let stills: Vec<Still> = [20, 90, 160, 230, 60].map(still).into();
        let l = Layout::of(5, (100, 60), Limit::Known);
        let px = l.draw(&stills, [50, 30, 150, 90]).unwrap();
        assert_eq!(px.len(), (l.size.0 * l.size.1 * 4) as usize);
        let at = |x: u32, y: u32| px[((y * l.size.0 + x) * 4) as usize];
        for (i, v) in (0..).zip([20u8, 90, 160, 230, 60]) {
            let (x, y) = (i % l.columns * (l.cell.0 + GAP), i / l.columns * (LABEL + l.cell.1 + GAP));
            assert!(at(x + 50, y + LABEL + 30).abs_diff(v) < 4, "picture {}", i + 1);
            assert!((0..LABEL).any(|dy| (0..12).any(|dx| at(x + dx, y + dy) == 255)), "its number");
        }
    }
}
