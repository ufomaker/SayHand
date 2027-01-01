//! What the model is told with a question: what was said and done before, what has come since its last answer, and what is on the screen.
use super::*;
use crate::film_pick::{self, Shown};

impl Agent {
    /// Parts of the screen that go along enlarged: what the model wanted to see, and the place it has pressed without anything happening there.
    pub(super) fn views(&mut self, frame: &Frame, sent: (u32, u32)) -> Vec<crops::View> {
        if !self.vision.case.parts {
            return vec![];
        }
        let scale = self.view.scale(frame.display) as f64;
        let whole = Whole { screen: (frame.w, frame.h), sent, scale, limit: self.vision.limit() };
        let (mut views, b) = (vec![], &self.cfg.provider);
        views.extend(self.closer.iter().flat_map(|(_, parts)| parts).map(|p| whole.closer(*p)));
        // only what the newest answer did last: later ones have seen what came of it
        let last = self.task.steps.iter().rfind(|s| !s.mark).filter(|s| s.unmoved && self.head.as_ref().is_none_or(|h| h.flight == s.flight));
        let at = last.and_then(|s| s.point).map(|(x, y)| (x - frame.x, y - frame.y)).filter(|&(x, y)| x >= 0 && y >= 0 && x < frame.w as i32 && y < frame.h as i32);
        views.extend(at.filter(|_| b.show_press).map(|p| whole.pressed(p)));
        for v in &mut views {
            self.enlarged += 1;
            v.numbered(self.enlarged);
        }
        views
    }

    /// Where on this picture the newest answer has pressed last, if it may have missed: nothing has happened since, or what it was after is
    /// small. Whoever hit what they wanted needs no mark there, and it would only hide something.
    pub(super) fn doubtful(&self, frame: &Frame) -> Option<(i32, i32)> {
        if !self.cfg.provider.red_cross {
            return None;
        }
        let mut still = true;
        for s in self.task.steps.iter().rev().filter(|s| !s.mark && !s.aside()) {
            if self.head.as_ref().is_some_and(|h| h.flight != s.flight) || s.came != Came::Done {
                return None;
            }
            let Some((x, y)) = s.point.filter(|_| s.acts.iter().any(Action::presses)) else {
                // what comes after the press may only have waited for it
                still &= s.unmoved;
                match s.acts.first() {
                    Some(Action::Pause { .. } | Action::Wait { .. }) => continue,
                    _ => return None,
                }
            };
            let on = (x - frame.x, y - frame.y);
            let there = on.0 >= 0 && on.1 >= 0 && on.0 < frame.w as i32 && on.1 < frame.h as i32;
            return Some(on).filter(|_| there && (s.small || s.unmoved && still));
        }
        None
    }

    /// What has been in the part of the screen that the newest answer wanted to watch: since its picture if it did something, for what came of
    /// that is what counts then, and otherwise as far back as is remembered.
    pub(super) fn looked_back(&self, frame: &Frame, sent: (u32, u32)) -> Option<Shown> {
        let film = self.film.as_ref()?;
        let f = self.filmed.as_ref().filter(|f| self.head.as_ref().is_none_or(|h| h.flight <= f.flight))?;
        let did = self.task.steps.iter().any(|s| s.flight == f.flight && !s.mark);
        let since = if did { f.seen } else { Instant::now().checked_sub(Duration::from_secs(self.cfg.model.look_back_s)).unwrap_or(f.seen) };
        let whole = Whole { screen: (frame.w, frame.h), sent, scale: self.view.scale(frame.display) as f64, limit: self.vision.limit() };
        let [from, to] = f.part.map(|(x, y)| frame.from_desktop(x as f32, y as f32, sent));
        Some(film_pick::pick(film, frame, &whole, [from.0, from.1, to.0, to.1], since, self.cfg.model.look_back_screens))
    }

    /// The conversation may be begun anew, and then the list of steps is all that is known of this: without it the model said that it had
    /// never looked (2026-12-30, after 49 times).
    pub(super) fn film_shown(&mut self, film: &Shown) {
        let flight = self.filmed.as_ref().map(|f| f.flight);
        if let Some(s) = self.task.steps.iter_mut().rfind(|s| Some(s.flight) == flight && s.name() == WATCH) {
            s.result = if film.looks() == 0 { "done, nothing has changed there".into() } else { format!("done, you were shown {} pictures of it", film.looks()) };
        }
    }

    /// What the user's own files say about the occasion of this question.
    pub(super) fn notes(&self, why: Reason, clearing: bool) -> String {
        let mut text = String::new();
        let mut note = |name: &str, values: &[(&str, u64)]| {
            let n = self.vision.prompts.note(name, values);
            if !n.trim().is_empty() {
                text += &format!("\n{n}");
            }
        };
        if let Some(t) = self.task.finished.filter(|_| !why.after_marks()) {
            note("just_done", &[("seconds", t.elapsed().as_secs())]);
        } else if self.open() && self.task.talked >= Duration::from_secs(self.cfg.live.task_talk_s) / 2 && self.cfg.live.task_talk_s > 0 {
            note("still_open", &[("seconds", self.task.talked.as_secs())]);
        } else if self.task.spoken_up() && !why.after_marks() && !matches!(why, Reason::StopsShort | Reason::Between) {
            note("spoken_up", &[]);
        } else if self.task.only_looked >= ONLY_LOOKING {
            note("only_looking", &[("answers", self.task.only_looked as u64)]);
        }
        if self.task.wrote {
            note("only_text", &[]);
        }
        if self.paused.is_some() && !why.after_marks() {
            note("mouse_taken", &[]);
        }
        if why == Reason::Screen && (self.task.screen_waits > WAIT_TOLD || self.task.look_in.is_some()) {
            note("waiting", &[("seconds", self.task.waiting_since.elapsed().as_secs())]);
        }
        match why {
            Reason::Review => note("review", &[]),
            Reason::Clicked => note("clicked", &[]),
            Reason::Lost => note("lost", &[]),
            Reason::Tidy => note("tidy", &[]),
            Reason::HandsOff => note("hands_off", &[("seconds", self.touch.elapsed().as_secs().max(1))]),
            Reason::StopsShort => note("stops_short", &[("seconds", self.task.last_heard.elapsed().as_secs())]),
            _ => {}
        }
        if clearing {
            note("clearing", &[]);
        }
        text
    }

    /// What was said and done before this task.
    pub(super) fn earlier(&self) -> String {
        let old: Vec<_> = self.past.iter().filter(|p| p.at.elapsed() < EARLIER_FOR).collect();
        if old.is_empty() {
            return String::new();
        }
        let mut s = String::from("\nEarlier tasks, newest last. They help to understand what the user means now, and to go on with one of them if they want that:");
        for (i, p) in old.iter().enumerate() {
            let few = i + EARLIER_LAST < old.len();
            s += &format!("\n- {} s ago the user said: {}", p.at.elapsed().as_secs(), clip(p.task.heard.trim(), if few { 120 } else { 300 }));
            let lines = p.task.lines(true, |_, _| true);
            let first = lines.iter().filter(|l| !p.task.steps[l.step].aside()).count().saturating_sub(EARLIER_STEPS[few as usize]);
            let mut n = 0;
            for l in &lines {
                // names and notes stay, however old they are
                let note = p.task.steps[l.step].aside();
                n += !note as usize;
                if note || n > first {
                    s += &format!("\n    {}", clip(&l.text, 300));
                }
            }
            s += &format!("\n    {}", p.ending);
        }
        s
    }

    /// The time, and the state of the user's pointer and keys.
    pub(super) fn state(&self, frame: &Frame, size: (u32, u32)) -> String {
        let ((x, y), held) = if self.opts.sim.is_some() || cfg!(test) { ((960, 540), vec![]) } else { crate::input::real_pointer() };
        let (x, y) = frame.from_desktop(x as f32, y as f32, size);
        // Windows does not say who holds a key down
        let ours = self.task.holding();
        let held = if ours.is_empty() { held } else { vec![] };
        let ours = if ours.is_empty() { String::new() } else { format!(" You still hold down {}.", ours.join(", ")) };
        format!(
            "\nIt is {}. Nothing on the screen has changed for {} ms. The user's mouse pointer is at ({x}, {y}), and they hold down {}.{ours}{}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
            frame.at.elapsed().as_millis(),
            if held.is_empty() { "nothing".into() } else { held.join(", ") },
            usual_text((frame.w, frame.h), self.view.scale(frame.display), size)
        )
    }

    /// What has been said and done since the answer from which the conversation goes on, apart from its own steps.
    pub(super) fn news(&self, h: &Head) -> String {
        let (mut s, mut words) = (String::new(), false);
        let past = self.past.iter().map(|p| (&p.task, p.ending));
        for (t, ending) in past.chain([(&self.task, "")]).filter(|t| t.0.id >= h.known.task) {
            let (h0, s0) = if t.id == h.known.task { (h.known.heard, h.known.steps) } else { (0, 0) };
            let (tail, new) = t.after_it(h.flight, h0);
            if !tail.is_empty() {
                s += &format!("{TAIL} {tail}\n{TAIL_THEN}\n");
            }
            if !new.is_empty() {
                s += &format!("The user says: {new}\n");
            }
            words |= !tail.is_empty() || !new.is_empty();
            for st in t.steps.iter().skip(s0).filter(|st| st.flight != h.flight) {
                s += &format!("Besides your last answer: {} -> {}\n", st.told(), st.result);
            }
            if ending == STOPPED {
                s += &format!("{ending}\n");
            }
        }
        if !words {
            s += "The user has said nothing new.\n";
        }
        s + &self.task.silence()
    }

    /// What became of the function calls of the answer from which the conversation goes on. Each of them needs a word.
    pub(super) fn results(&self, h: &Head) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = vec![];
        for (id, _) in &h.calls {
            if out.iter().any(|o| o.0 == *id) {
                continue;
            }
            let steps = self.past.iter().map(|p| &p.task).chain([&self.task]).flat_map(|t| &t.steps).filter(|s| s.call == *id);
            // a name or a note works in any case
            let mut all: Vec<(&str, &str)> = steps.filter(|s| !s.aside()).map(|s| (s.name(), s.result.as_str())).collect();
            all.extend(self.fates.iter().filter(|f| f.1 == *id).map(|f| (f.2.as_str(), f.3.as_str())));
            let names: Vec<String> = self.acting.iter().filter(|a| a.flight == h.flight).flat_map(|a| &a.queue).filter(|q| q.call == *id).map(|q| q.action.name().to_string()).collect();
            all.extend(names.iter().map(|n| (n.as_str(), FOLLOWS)));
            let asked = h.calls.iter().filter(|c| c.0 == *id && !aside(&c.1)).count();
            let first = |what: &str| all.iter().any(|a| a.1.starts_with(what));
            let left = match () {
                _ if first(UNREAD) => "not carried out: it came after what could not be read",
                _ if first(BESIDE) || first(NOT_THERE) || first(UNNAMED) => "not carried out: it came after what could not be done",
                _ => "not carried out: something else came first",
            };
            let text = match (all.as_slice(), asked) {
                ([], 0) => if h.void { left } else { "ok" }.into(),
                ([], _) => {
                    // a list of steps goes by the name of its first one, which may be a note
                    let mut rest = h.calls.iter().filter(|c| c.0 == *id && !aside(&c.1));
                    if rest.all(|c| matches!(c.1.as_str(), "wait" | "done" | "look_closer")) { "ok" } else { left }.into()
                }
                ([one], 1) => one.1.to_string(),
                _ => {
                    let mut s = String::new();
                    for (i, (name, result)) in all.iter().enumerate() {
                        s += if i > 0 && all[i - 1].1 == *result { ", " } else if i > 0 { "; " } else { "" };
                        s += name;
                        if all.get(i + 1).is_none_or(|n| n.1 != *result) {
                            s += &format!(" -> {result}");
                        }
                    }
                    if asked > all.len() {
                        s += &format!("; the last {}: {left}", asked - all.len());
                    }
                    s
                }
            };
            out.push((id.clone(), text));
        }
        out
    }

    /// What there is of ours on the screen, and what there was, for the model. `frame`: the picture it gets.
    pub(super) fn marks_text(&self, frame: &Frame, (w, h): (u32, u32)) -> String {
        let (seen, mut s) = (self.ink.watch.seen(), String::new());
        let over = |id: &str| seen.covers.iter().find(|(c, _)| c == id).map(|(_, r)| Rect { x0: r[0] as i32, y0: r[1] as i32, x1: r[2] as i32, y1: r[3] as i32 });
        if !seen.marks.is_empty() {
            s += "\nYour marks on the screen now:";
        }
        for m in &seen.marks {
            let (a, b) = (frame.from_desktop(m.area[0], m.area[1], (w, h)), frame.from_desktop(m.area[2], m.area[3], (w, h)));
            let here = b.0 > 0 && b.1 > 0 && a.0 < w as i32 && a.1 < h as i32;
            s += &if here { format!("\n- {}, from ({}, {}) to ({}, {})", m.what, a.0, a.1, b.0, b.1) } else { format!("\n- {}, on another screen", m.what) };
            if !m.text.is_empty() {
                s += &format!(". Written {} s ago{}", m.since.elapsed().as_secs(), if m.stay == Stay::Keep { ", stays until you erase it" } else { "" });
            }
            // under a text the model sees nothing, and what sticks out at its edge is easily missed
            let placed = self.placed.iter().find(|p| p.id == m.id);
            if placed.is_some_and(|p| p.lost) {
                s += ". What it pointed at is not there any more";
            } else if let Some((p, r)) = placed.filter(|_| !m.text.is_empty()).zip(over(&m.id)).filter(|_| here)
                && self.store.changed_around(&p.frame, frame, r)
            {
                s += ". The screen around it has changed since it was put there, so it may hide something now";
            }
        }
        if !seen.past.is_empty() {
            s += "\nTexts you wrote that are gone, newest last:";
        }
        for p in &seen.past {
            let how = if p.how == How::Closed { ", closed by the user" } else { "" };
            s += &format!("\n- {:?}, gone for {} s{how}: {:?}", p.id, p.at.elapsed().as_secs(), p.text);
        }
        s
    }
}
