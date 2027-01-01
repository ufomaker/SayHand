//! How a task ends: it is finished, stopped, or nothing has come of it for long enough. What is worth keeping of it is kept.
use super::*;

/// While marks show the user what to do, the task they belong to is kept this long.
const TEACHING: Duration = Duration::from_secs(300);

impl Agent {
    pub(super) fn finish(&mut self) {
        if self.is_over() {
            say!("✓ 完成");
        }
    }

    /// Nothing is left to do: it is done, or the user does not want it. Its name goes from the screen, and comes back if they go on with it.
    /// False if it was over before.
    pub(super) fn is_over(&mut self) -> bool {
        if self.task.finished.is_some() {
            return false;
        }
        // whoever was asked about it in the middle knows less
        self.drop_for(overtaken::WORDS, |f| f.between.is_some());
        self.task.ends();
        self.task.was = self.name.take();
        (self.task.step, self.task.told, self.task.lasting) = (false, false, false);
        true
    }

    /// It is the user's turn. What they said has been answered, so their silence means nothing more.
    pub(super) fn rest(&mut self) {
        self.task.resting = true;
        self.task.silence_looks = SILENCE_LOOKS;
    }

    /// The task is over. But while marks still show the user what to do, it has to be known what for once the user has clicked.
    /// And one that has a name, or that the user has only taken over for a while, is not over because nobody says anything.
    pub(super) fn end_task(&mut self, why: &str) {
        let open = self.task.finished.is_none() && (self.name.is_some() || self.paused.is_some() || self.task.step);
        if !open && (self.task.touched.elapsed() > TEACHING || !self.teaching()) {
            return self.stop_task(why);
        }
        if !self.task.resting || self.task.talked != SHUT {
            // it keeps its name and may be gone on with, so this is no end; but the strip goes, and the pointer goes home
            self.log.ev("set_down", json!({"why": why, "steps": self.task.steps.len()}));
        }
        // what is said from now on has to be meant for us again, and other talk is forgotten as usual
        (self.task.for_us, self.task.talked) = (false, SHUT);
        self.task.resting = true;
        if self.task.last_heard.elapsed() > CHATTER_CLEAR {
            self.forget_talk();
        }
    }

    pub(super) fn drop_work(&mut self) {
        self.interrupt();
        self.acting = None;
        self.take_question();
        self.paused = None;
        self.before_click = None;
    }

    /// End the current task. It is kept, for the user may want to go on with it.
    pub(super) fn stop_task(&mut self, why: &str) {
        self.drop_work();
        (self.name, self.sharp, self.closer, self.filmed) = (None, 0, None, None);
        let by_user = matches!(why, HOTKEY_STOP | PRESSED_STOP);
        if by_user {
            // not even a look whether the texts on the screen are still needed
            (self.stopped, self.tidy.0) = (true, 0);
        }
        let id = self.next_id();
        let new = Task::new(id, self.whole());
        let task = std::mem::replace(&mut self.task, new);
        self.was_done = match why {
            WAS_OVER => task.finished,
            NOT_FOR_US => self.was_done,
            _ => None,
        };
        if task.engaged || !task.steps.is_empty() {
            self.log.ev("task_end", json!({"why": why, "steps": task.steps.len()}));
            self.remember(task, by_user);
        }
    }

    /// Keep what the task was about, and how far it got.
    pub(super) fn remember(&mut self, mut task: Task, stopped: bool) {
        task.forget_talk();
        if task.heard.trim().is_empty() {
            return;
        }
        for s in task.steps.iter_mut().filter(|s| s.came == Came::Begun) {
            s.came = Came::Not;
            s.result = "stopped by the user; it may or may not have taken effect".into();
        }
        (task.back, task.waiting) = (vec![], None);
        let ending = if task.finished.is_some() { FINISHED } else if stopped { STOPPED } else { "It was not finished." };
        self.put_on_record(&task, (task.heard.len(), task.steps.len()), ending);
        self.kept.known();
        self.past.push_back(Past { at: Instant::now(), task, ending });
        if self.past.len() > EARLIER {
            self.past.pop_front();
        }
    }
}
