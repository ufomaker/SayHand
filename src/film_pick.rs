//! Which of the pictures that were kept the model gets when it looks back at a part of the screen. One rule for everything: as many as can still
//! be made out, spread evenly over the time. If what has changed lies close together, that place is cut out of each and they go on one sheet;
//! otherwise it is the whole screen, fewer times.
use crate::crops::Whole;
use crate::film_sheet::{Layout, at_once};
use crate::film_store::{Film, Still, WORTH};
use crate::frame::{Frame, TILE, encode};
use anyhow::Result;
use std::collections::HashMap;
use std::time::Instant;

/// So many are on a sheet at most. More of them would be too small to see anything.
const ON_A_SHEET: usize = 48;
/// Below this size the model is told that a smaller part would be shown larger.
const SMALL: f64 = 0.5;

/// What goes along with the next question.
#[derive(Clone)]
pub struct Shown {
    pub text: String,
    /// None: nothing has changed there, and there are only words.
    pub form: Option<Form>,
    stills: Vec<Still>,
    asked: Instant,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Form {
    /// This part of the screen, all on one sheet.
    Sheet { area: [u32; 4], layout: Layout },
    /// The whole screen in this size, each a picture of its own.
    Screens { size: (u32, u32) },
}

/// What has been in this part of the screen since then: two corners on the picture the model has. `screens`: whole ones at most.
pub fn pick(film: &Film, frame: &Frame, whole: &Whole, corners: [i32; 4], since: Instant, screens: usize) -> Shown {
    let (asked, part) = (Instant::now(), whole.closer(corners).area);
    let all = film.since(since, frame);
    let Some(area) = place(&all, part, whole.screen) else {
        let known = all.first().map_or(asked, |s| s.at.max(since));
        let text = format!("In the part you wanted to watch nothing has changed during the last {:.1} s; how it looks is on the screenshot.", (asked - known).as_secs_f64());
        return Shown { text, form: None, stills: vec![], asked };
    };
    let area = whole.roomy(area.map(f64::from));
    let (w, h) = (area[2] - area[0], area[3] - area[1]);
    let in_one_place = w as u64 * h as u64 * 2 <= whole.screen.0 as u64 * whole.screen.1 as u64;
    // where nothing is different in this place it is the same picture once more
    let mut stills: Vec<Still> = all.iter().enumerate().filter(|(i, s)| *i == 0 || s.changed.iter().any(|c| meets(square(c.0, whole.screen), area))).map(|(_, s)| s.clone()).collect();
    if !in_one_place {
        // the last one is on the screenshot, in the same size
        stills.pop();
    }
    let times: Vec<f64> = stills.iter().map(|s| s.at.saturating_duration_since(since).as_secs_f64()).collect();
    let stills: Vec<Still> = evenly(&times, if in_one_place { ON_A_SHEET } else { screens }).into_iter().map(|i| stills[i].clone()).collect();
    const ONLY_TO_LOOK_AT: &str = "Only to look at; x and y always count on the whole screen:";
    if !in_one_place {
        let text = format!("The part you wanted to watch has changed in many places. These are earlier screens, the oldest first. {ONLY_TO_LOOK_AT}");
        return Shown { text, form: Some(Form::Screens { size: whole.encoded_in() }), stills, asked };
    }
    let layout = Layout::of(stills.len() as u32, (w, h), whole.limit);
    let ago: Vec<String> = stills.iter().map(|s| format!("{:.1}", (asked - s.at.max(since)).as_secs_f64())).collect();
    let (from, to) = (whole.on_picture((area[0] as f64, area[1] as f64)), whole.on_picture((area[2] as f64, area[3] as f64)));
    let small = if layout.scale < SMALL { format!(" They are shown at {:.0} % of their size; of a smaller part they would be larger.", layout.scale * 100.0) } else { String::new() };
    let text = format!("Where something has changed in the part you wanted to watch, {from:?} to {to:?}: how it has looked, {} pictures, numbered from left to right and from top to bottom. Each is from so many seconds ago: {}.{small} {ONLY_TO_LOOK_AT}", ago.len(), ago.join(", "));
    Shown { text, form: Some(Form::Sheet { area, layout }), stills, asked }
}

impl Shown {
    /// How many looks of the place there are to see.
    pub fn looks(&self) -> usize {
        self.stills.len()
    }

    /// How many pictures are sent.
    pub fn images(&self) -> usize {
        match self.form {
            None => 0,
            Some(Form::Sheet { .. }) => 1,
            Some(Form::Screens { .. }) => self.stills.len(),
        }
    }

    /// What is said, each with the picture that follows it.
    pub fn pictures(&self, quality: u8) -> Result<Vec<(String, Option<Vec<u8>>)>> {
        Ok(match &self.form {
            None => vec![(self.text.clone(), None)],
            Some(Form::Sheet { area, layout }) => vec![(self.text.clone(), Some(encode(&layout.draw(&self.stills, *area)?, layout.size, quality)?))],
            Some(Form::Screens { size }) => {
                let screens = at_once(&self.stills, |s| Frame::from_jpeg(&s.jpeg)?.jpeg_in(quality, *size));
                let words = |s: &Still| format!("{:.1} s ago:", self.asked.saturating_duration_since(s.at).as_secs_f64());
                let mut all = self.stills.iter().zip(screens).map(|(s, j)| Ok((words(s), Some(j?)))).collect::<Result<Vec<_>>>()?;
                if let Some(first) = all.first_mut() {
                    first.0 = format!("{}\n{}", self.text, first.0);
                }
                all
            }
        })
    }
}

/// The pixels of a square of the screen: left, top, right, bottom.
fn square(k: usize, (w, h): (u32, u32)) -> [u32; 4] {
    let (side, across) = (TILE as u32, (w as usize).div_ceil(TILE));
    let (x, y) = ((k % across) as u32 * side, (k / across) as u32 * side);
    [x, y, (x + side).min(w), (y + side).min(h)]
}

fn meets(a: [u32; 4], b: [u32; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// Around everything in this part of the screen that has changed. Squares that touch belong to one thing, and it counts if it is not too small.
fn place(stills: &[Still], part: [u32; 4], screen: (u32, u32)) -> Option<[u32; 4]> {
    let mut squares: HashMap<usize, u32> = HashMap::new();
    for &(k, n) in stills.iter().skip(1).flat_map(|s| s.changed.iter()).filter(|c| meets(square(c.0, screen), part)) {
        let most = squares.entry(k).or_default();
        *most = n.max(*most);
    }
    let across = (screen.0 as usize).div_ceil(TILE);
    let mut found: Option<[u32; 4]> = None;
    let around = |a: [u32; 4], b: [u32; 4]| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])];
    while let Some(&first) = squares.keys().next() {
        let (mut todo, mut pixels, mut thing) = (vec![first], 0, square(first, screen));
        while let Some(k) = todo.pop() {
            let Some(n) = squares.remove(&k) else { continue };
            (pixels, thing) = (pixels + n, around(thing, square(k, screen)));
            let (x, y) = (k % across, k / across);
            todo.extend((y.saturating_sub(1)..=y + 1).flat_map(|b| (x.saturating_sub(1)..=(x + 1).min(across - 1)).map(move |a| b * across + a)));
        }
        if pixels > WORTH {
            found = Some(found.map_or(thing, |f| around(f, thing)));
        }
    }
    found.map(|f| [f[0].max(part[0]), f[1].max(part[1]), f[2].min(part[2]), f[3].min(part[3])])
}

/// At most `most` of the pictures that came at these times, in seconds, the same time apart. Where nothing changed for longer there is no need
/// for a second one, and what was to be seen for as long as they are apart is always among them.
fn evenly(times: &[f64], most: usize) -> Vec<usize> {
    let Some(&start) = times.first() else { return vec![] };
    let walk = |apart: f64| {
        let (mut out, mut t) = (vec![0], start + apart);
        loop {
            // what was there at that time, or the next one if that is there already
            let i = (times.partition_point(|&x| x <= t).saturating_sub(1)).max(out[out.len() - 1] + 1);
            if i >= times.len() {
                break out;
            }
            out.push(i);
            t = t.max(times[i]) + apart;
        }
    };
    let most = most.max(1);
    let mut out = (0..).map(|n| walk(n as f64 * 0.02)).find(|w| w.len() <= most.max(2)).expect("with enough time between them there are two");
    out.truncate(most);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crops::Limit;
    use crate::frame::tests::{flat, paint};
    use crate::frame::{FrameStore, Rect};
    use std::time::Duration;

    const DESK: Whole = Whole { screen: (1280, 960), sent: (640, 480), scale: 1.0, limit: Limit::Known };
    const ALL: [i32; 4] = [0, 0, 640, 480];

    /// A film of these boxes, each drawn on the empty screen, 50 ms apart.
    fn filmed(boxes: &[Option<(i32, i32, i32, i32)>]) -> (Film, FrameStore, Instant) {
        let (store, film, t0) = (FrameStore::default(), Film::new(Duration::from_secs(20)), Instant::now());
        for (i, b) in (0..).zip(boxes) {
            let mut f = Frame { at: t0 + Duration::from_millis(50) * i, ..flat(1280, 960, 200) };
            if let Some((x, y, w, h)) = *b {
                paint(&mut f, Rect { x0: x, y0: y, x1: x + w, y1: y + h }, 30);
            }
            store.push(f);
            film.look(&store);
        }
        std::thread::sleep((t0 + Duration::from_millis(50) * boxes.len() as u32).saturating_duration_since(Instant::now()));
        (film, store, t0)
    }

    fn watched(boxes: &[Option<(i32, i32, i32, i32)>], corners: [i32; 4], screens: usize) -> Shown {
        let (film, store, t0) = filmed(boxes);
        pick(&film, &store.latest().unwrap(), &DESK, corners, t0, screens)
    }

    #[test]
    fn what_changed_in_one_place_goes_on_one_sheet() {
        let s = watched(&[None, Some((700, 500, 100, 50)), None], ALL, 8);
        let Some(Form::Sheet { area, layout }) = &s.form else { panic!("{}", s.text) };
        assert!(area[0] <= 700 && area[1] <= 500 && area[2] >= 800 && area[3] >= 550 && area[2] - area[0] <= 256 && area[3] - area[1] <= 192, "{area:?}");
        assert_eq!((s.looks(), s.images(), layout.scale), (3, 1, 1.0), "{}", s.text);
        assert!(s.text.contains("3 pictures, numbered from left to right") && !s.text.contains('%'), "{}", s.text);
        let all = s.pictures(85).unwrap();
        let im = image::load_from_memory(all[0].1.as_ref().unwrap()).unwrap();
        assert_eq!((all.len(), (im.width(), im.height())), (1, layout.size));
    }

    #[test]
    fn what_changed_elsewhere_does_not_count() {
        let boxes = [None, Some((40, 40, 100, 50)), Some((1100, 800, 100, 100)), None];
        let s = watched(&boxes, [500, 350, 640, 480], 8);
        assert!(matches!(s.form, Some(Form::Sheet { area, .. }) if area[0] > 900) && s.looks() == 3, "{} {:?}", s.text, s.form);
        let s = watched(&boxes, [200, 200, 300, 300], 8);
        assert!(s.form.is_none() && s.looks() == 0 && s.text.starts_with("In the part you wanted to watch nothing has changed during the last 0."), "{}", s.text);
        assert_eq!(s.pictures(85).unwrap().len(), 1);
    }

    #[test]
    fn what_changed_all_over_is_shown_as_whole_screens() {
        let boxes = [None, Some((40, 40, 100, 50)), Some((1100, 800, 100, 100)), Some((40, 800, 100, 100)), Some((0, 0, 1280, 960)), None];
        let s = watched(&boxes, ALL, 8);
        assert_eq!((&s.form, s.looks(), s.images()), (&Some(Form::Screens { size: (640, 480) }), 5, 5), "without the one that is on the screen now");
        let all = s.pictures(85).unwrap();
        assert!(all[0].0.starts_with("The part you wanted to watch has changed in many places.") && all[0].0.ends_with(" s ago:") && all[1].0.len() < 12, "{:?}", all[1].0);
        assert_eq!(image::load_from_memory(all[4].1.as_ref().unwrap()).unwrap().width(), 640);
        assert_eq!([1, 2, 3].map(|n| watched(&boxes, ALL, n).images()), [1, 2, 3], "as many as the settings say");
    }

    #[test]
    fn the_time_between_them_is_the_same() {
        let all: Vec<f64> = (0..200).map(|i| i as f64 * 0.1).collect();
        let few = evenly(&all, 40);
        assert!((38..=40).contains(&few.len()) && few[..few.len() - 1].windows(2).all(|w| (5..=6).contains(&(w[1] - w[0]))) && few[few.len() - 1] == 199, "{few:?}");
        assert_eq!(evenly(&all[..30], 40), (0..30).collect::<Vec<_>>(), "if there is room for all of them, all");
        // something slides in, stands there for 4 s and slides out again, and before and after that nothing moves
        let slides = [0.0, 6.0, 6.1, 6.2, 6.3, 10.3, 10.4, 10.5, 10.6];
        let few = evenly(&slides, 5);
        assert!(few.contains(&0) && few.contains(&4) && few.contains(&8), "{few:?}");
        assert_eq!((evenly(&[], 5), evenly(&[3.0], 5), evenly(&slides, 1)), (vec![], vec![0], vec![0]));
    }
}
