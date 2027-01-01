//! A second question beside the first when something new comes up after a step, and pictures that stay large for a while.
use super::*;

const CLICK: Action = Action::Click { x: 100, y: 100 };
const WAIT: Action = Action::Wait { on: WaitFor::Screen };

/// The model has clicked and waits for what comes of it, and that is being asked about: the question is the older one of two.
fn after_a_click(name: &str) -> (Rig, u64) {
    let mut r = rig(name);
    r.a.cfg.model.max_parallel = 1;
    r.hear("点开那个菜单");
    let id = r.flight();
    r.answers(id, vec![CLICK, WAIT]);
    r.hands_done(true);
    r.hands_done(false);
    assert_eq!(r.whys(), ["next step"]);
    let id = r.flight();
    (r, id)
}

impl Rig {
    /// Something new is there and stands still.
    fn comes_up(&mut self, shade: u8) {
        self.a.store.push(flat(1920, 1080, shade));
        self.a.on_tick();
        std::thread::sleep(Duration::from_millis(self.a.cfg.screen.quiet_ms + 30));
        self.a.on_tick();
        self.a.on_tick();
    }
}

#[tokio::test]
async fn what_comes_up_after_a_step_is_asked_about_beside_the_older_question() {
    let (mut r, old) = after_a_click("beside-once");
    std::thread::sleep(Duration::from_millis(r.a.cfg.screen.quiet_ms + 30));
    r.a.on_tick();
    assert_eq!(r.whys(), ["next step"], "nothing new so far");
    r.a.store.push(flat(1920, 1080, 90));
    r.a.on_tick();
    assert_eq!(r.whys(), ["next step"], "not as long as it moves");
    r.comes_up(90);
    assert_eq!(r.whys(), ["next step", "afresh"]);
    r.comes_up(40);
    assert_eq!(r.whys(), ["next step", "afresh"], "once for a step, whatever else may come");
    // the older one has seen nothing yet
    r.reply(old, WAIT);
    r.end(old);
    assert_eq!(r.whys(), ["afresh"], "nobody waits for the screen once more");
    let new = r.flight();
    r.reply(new, Action::Click { x: 400, y: 300 });
    assert_eq!(r.presses().last().unwrap(), "click(400, 300)");
    assert!(r.written().contains("\"ev\":\"beside\""));
}

#[tokio::test]
async fn whichever_does_something_first_counts_and_the_other_does_nothing() {
    // the older one
    let (mut r, old) = after_a_click("beside-old");
    r.presses();
    r.comes_up(90);
    let new = r.flight();
    assert_ne!(old, new);
    r.reply(old, Action::Click { x: 700, y: 500 });
    r.reply(new, Action::Click { x: 400, y: 300 });
    assert_eq!(r.presses(), ["click(700, 500)"]);
    // the newer one
    let (mut r, old) = after_a_click("beside-new");
    r.presses();
    r.comes_up(90);
    let new = r.flight();
    r.reply(new, Action::Click { x: 400, y: 300 });
    r.reply(old, Action::Click { x: 700, y: 500 });
    assert_eq!(r.presses(), ["click(400, 300)"]);
    // and the same if everything is done
    for older in [true, false] {
        let (mut r, old) = after_a_click(if older { "beside-done-old" } else { "beside-done-new" });
        r.presses();
        r.comes_up(90);
        let new = r.flight();
        let (one, other) = if older { (old, new) } else { (new, old) };
        r.reply(one, Action::Done);
        r.end(one);
        r.reply(other, Action::Click { x: 700, y: 500 });
        assert!(r.a.task.finished.is_some() && r.presses().is_empty() && r.a.flights.is_empty());
    }
}

/// On its picture nothing had come of the click, so it wants to click once more; that would close the menu.
#[tokio::test]
async fn whoever_has_not_seen_what_came_of_a_step_does_not_do_it_again() {
    let (mut r, old) = after_a_click("beside-again");
    r.presses();
    r.comes_up(90);
    let new = r.flight();
    r.a.on_model(old, (1920, 1080), ModelEv::Aim { x: 104, y: 98 });
    r.reply(old, Action::Click { x: 104, y: 98 });
    r.reply(old, Action::Type { text: "二".into() });
    r.end(old);
    assert!(r.presses().is_empty() && r.a.acting.is_none());
    r.reply(new, Action::Click { x: 400, y: 300 });
    assert_eq!(r.presses(), ["click(400, 300)"]);
    // alone it may: then nobody knows better
    let (mut r, old) = after_a_click("beside-alone");
    r.presses();
    r.reply(old, CLICK);
    assert_eq!(r.presses(), ["click(100, 100)"]);
}

#[tokio::test]
async fn a_second_question_can_be_switched_off() {
    let (mut r, _) = after_a_click("beside-off");
    r.a.cfg.model.afresh = Some(false);
    r.comes_up(90);
    assert_eq!(r.whys(), ["next step"]);
}

/// Whoever reads small print seldom needs a large picture only once.
#[tokio::test]
async fn a_picture_stays_large_for_a_while() {
    let sizes = async |name: &str, stay: u32| {
        let mut r = rig(name);
        let step = |x: i32| vec![("click", json!({"x": x, "y": 100})), ("wait", json!({"for": "screen"}))];
        let mut asked = r
            .on_a_line(rules(vec![
                ("一行一行", vec![("look_closer", json!({}))]),
                ("Screen now", step(100)),
                ("Screen now", step(200)),
                ("Screen now", step(300)),
                ("Screen now", step(400)),
                ("Screen now", vec![("done", json!({}))]),
            ]))
            .await;
        (r.a.cfg.model.max_parallel, r.a.cfg.model.afresh, r.a.cfg.model.stay_large) = (1, Some(false), stay);
        r.hear("一行一行地看过去");
        r.until("the end", |r| r.a.task.finished.is_some()).await;
        let mut all = vec![];
        while let Ok(q) = asked.try_recv() {
            all.push(texts(&q).contains("1920x1080 pixels"));
        }
        (all, r.written().matches("\"stays_large\":true").count())
    };
    assert_eq!(sizes("large-stays", 2).await, (vec![false, true, true, true, false, false], 2));
    assert_eq!(sizes("large-once", 0).await, (vec![false, true, false, false, false, false], 0));
}
