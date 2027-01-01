//! What the screen has looked like during the last seconds, for a model that only gets a picture now and then: whole screens as JPEG, in memory
//! only. Nothing of it leaves the PC unless the model asks to see it, and which ones it gets then is up to `film_pick`.
use crate::frame::{Frame, FrameStore};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// It never takes more memory than this.
const BYTES: usize = 512 << 20;
/// What a million pixels take: on a page with little on it, and where a grainy film fills the screen.
const BYTES_EACH: [f64; 2] = [45_000.0, 220_000.0];
/// The screen has to differ in more pixels than these: a blinking caret is not worth a picture, a small icon is.
pub const WORTH: u32 = 150;
const QUALITY: u8 = 85;

/// For the estimate in the settings window, in MB: what one picture of a screen of this size takes, at least and at most, and the limit for all.
pub fn memory((w, h): (u32, u32)) -> ([f64; 2], f64) {
    const MB: f64 = 1024.0 * 1024.0;
    (BYTES_EACH.map(|b| b * w as f64 * h as f64 / 1e6 / MB), BYTES as f64 / MB)
}

/// How the screen looked from one moment on until the next one was kept.
#[derive(Clone)]
pub struct Still {
    pub at: Instant,
    pub jpeg: Arc<[u8]>,
    /// Where it differs from the one before: squares of the screen, and in how many pixels of each.
    pub changed: Arc<[(usize, u32)]>,
}

pub struct Film {
    /// How far back it goes.
    reach: Duration,
    kept: Mutex<Kept>,
}

#[derive(Default)]
struct Kept {
    stills: VecDeque<Still>,
    bytes: usize,
    /// What the newest one was made of.
    newest: Option<Arc<Frame>>,
}

impl Film {
    pub fn new(reach: Duration) -> Self {
        Self { reach, kept: Mutex::default() }
    }

    /// Looks at the screen so many times a second, for as long as somebody holds the result.
    pub fn start(store: Arc<FrameStore>, reach: Duration, per_s: u32) -> Arc<Self> {
        let film = Arc::new(Self::new(reach));
        let (weak, every) = (Arc::downgrade(&film), Duration::from_secs(1) / per_s.max(1));
        std::thread::spawn(move || {
            let mut due = Instant::now();
            while let Some(film) = weak.upgrade() {
                film.look(&store);
                drop(film);
                due = (due + every).max(Instant::now());
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
            }
        });
        film
    }

    /// Keeps the picture that is on the screen now, if it is another one than before.
    pub fn look(&self, store: &FrameStore) {
        let Some(frame) = store.latest() else { return };
        let before = self.kept.lock().unwrap().newest.clone();
        if before.as_ref().is_some_and(|b| Arc::ptr_eq(b, &frame)) {
            return;
        }
        // None: nothing to compare it with, or another display
        let changed = before.and_then(|b| store.changed_squares(&b, &frame));
        if changed.as_ref().is_some_and(|c| c.iter().map(|c| c.1).sum::<u32>() <= WORTH) {
            return;
        }
        let Ok(jpeg) = frame.jpeg_in(QUALITY, (frame.w, frame.h)) else { return };
        let mut kept = self.kept.lock().unwrap();
        if changed.is_none() {
            *kept = Kept::default();
        }
        kept.add(Still { at: frame.at, jpeg: jpeg.into(), changed: changed.unwrap_or_default().into() });
        kept.newest = Some(frame);
        kept.forget(self.reach, Instant::now(), BYTES);
    }

    /// What was to be seen on this display since then, the oldest first. The first one was there already.
    pub fn since(&self, since: Instant, now: &Frame) -> Vec<Still> {
        let kept = self.kept.lock().unwrap();
        if !kept.newest.as_ref().is_some_and(|f| f.same_place(now)) {
            return vec![];
        }
        let first = kept.stills.partition_point(|s| s.at <= since).saturating_sub(1);
        kept.stills.iter().skip(first).cloned().collect()
    }
}

impl Kept {
    fn add(&mut self, s: Still) {
        self.bytes += s.jpeg.len();
        self.stills.push_back(s);
    }

    fn remove(&mut self, i: usize) {
        let Some(gone) = self.stills.remove(i) else { return };
        self.bytes -= gone.jpeg.len();
        // what was new on it is new on the next one then
        if let Some(next) = self.stills.get_mut(i).filter(|_| i > 0) {
            next.changed = [&gone.changed[..], &next.changed[..]].concat().into();
        }
    }

    fn forget(&mut self, reach: Duration, now: Instant, most: usize) {
        // one is still of use as long as the next one came within that time
        while self.stills.get(1).is_some_and(|s| now.saturating_duration_since(s.at) > reach) {
            self.remove(0);
        }
        // too much: every second one of the older half goes, so that it goes back as far as before
        while self.bytes > most && self.stills.len() > 3 {
            (1..self.stills.len() / 2).rev().step_by(2).for_each(|i| self.remove(i));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Rect;
    use crate::frame::tests::{flat, paint};

    const REACH: Duration = Duration::from_secs(20);

    fn with_a_box(side: i32, v: u8) -> Frame {
        let mut f = flat(640, 480, 200);
        paint(&mut f, Rect { x0: 70, y0: 70, x1: 70 + side, y1: 70 + side }, v);
        f
    }

    #[test]
    fn a_picture_is_kept_when_the_screen_has_changed() {
        let (store, film) = (FrameStore::default(), Film::new(REACH));
        film.look(&store);
        let count = |f: Frame| {
            store.push(f);
            film.look(&store);
            film.since(Instant::now() - REACH, &store.latest().unwrap()).len()
        };
        let all = [count(with_a_box(0, 0)), count(with_a_box(0, 0)), count(with_a_box(8, 0)), count(with_a_box(30, 0)), count(with_a_box(30, 90)), count(with_a_box(0, 0))];
        assert_eq!(all, [1, 1, 1, 2, 3, 4], "neither the same again nor a caret");
        let found = film.since(Instant::now() - REACH, &store.latest().unwrap());
        assert_eq!((found[1].changed.to_vec(), found[0].changed.len()), (vec![(11, 900)], 0), "the second square of the second row");
        // nothing on another display can be compared with that
        assert!(film.since(Instant::now() - REACH, &Frame { display: 1, ..flat(640, 480, 0) }).is_empty(), "the film is a moment behind");
        assert_eq!(count(Frame { display: 1, ..flat(640, 480, 0) }), 1);
    }

    fn kept(at: &[u64]) -> (Kept, Instant) {
        let (mut k, t0) = (Kept::default(), Instant::now());
        for (i, s) in at.iter().enumerate() {
            k.add(Still { at: t0 + Duration::from_secs(*s), jpeg: [0; 100].into(), changed: [(i, 1)].into() });
        }
        (k, t0)
    }

    fn seconds(k: &Kept, t0: Instant) -> Vec<u64> {
        k.stills.iter().map(|s| (s.at - t0).as_secs()).collect()
    }

    #[test]
    fn what_was_there_at_the_beginning_stays() {
        let (mut k, t0) = kept(&[0, 5, 30]);
        k.forget(REACH, t0 + Duration::from_secs(25), BYTES);
        assert_eq!(seconds(&k, t0), [0, 5, 30]);
        k.forget(REACH, t0 + Duration::from_secs(26), BYTES);
        assert_eq!((seconds(&k, t0), k.bytes), (vec![5, 30], 200));
    }

    #[test]
    fn with_too_much_of_it_the_older_half_is_thinned_out() {
        let (mut k, t0) = kept(&[0, 1, 2, 3, 4, 5, 6, 7]);
        k.forget(REACH, t0, 600);
        assert_eq!((seconds(&k, t0), k.bytes), (vec![0, 2, 4, 5, 6, 7], 600));
        assert_eq!(k.stills[1].changed.to_vec(), [(1, 1), (2, 1)], "what happened in between is not forgotten");
        k.forget(REACH, t0, 1);
        assert_eq!(seconds(&k, t0), [0, 6, 7], "it always ends");
    }
}
