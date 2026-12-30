//! Whether "fast" does anything for this account. An organisation or a project can forbid it, and then OpenAI refuses every request that asks for
//! it. The work goes on at the usual speed, and the settings say so, but only as far as the service itself has said it. It is never the last
//! word: the user may have got a larger plan meanwhile, or allowed it for the project, and that has to show by itself.
use crate::chatgpt::trouble;
use crate::config::FAST;
use crate::key::Safe;
use crate::probe::{keep_in, kept_in};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// So many answers in a row at the usual speed, although "fast" was asked for. A few mean only that OpenAI was busy just then.
const IN_A_ROW: u32 = 20;
const TIER: &str = "service_tier";
/// So long after it was refused it is tried again, with a question that is asked anyway.
const AGAIN: Duration = Duration::from_secs(15 * 60);

/// When the settings were opened last. Whoever does that may have changed something in the account just before.
static OPENED: Mutex<Option<Instant>> = Mutex::new(None);
/// At these addresses, with these models, the user wants it tried again although it was refused.
static DOUBTED: Mutex<Vec<(String, String)>> = Mutex::new(vec![]);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// It was asked for and refused.
    Refused,
    /// The list of the models this plan has does not name it with this one.
    Missing,
    /// It is taken, but the answers have come at the usual speed for a while. That may pass.
    Slower,
}

/// What this run has found out so far.
#[derive(Debug, Default)]
pub struct Fast(Mutex<Found>);

#[derive(Debug, Default)]
struct Found {
    /// None: nothing is known yet. Some(None): it works.
    now: Option<Option<Why>>,
    /// What the server said, until somebody has written it down.
    news: Option<(Option<Why>, String)>,
    slow: u32,
    /// When that was found out.
    since: Option<Instant>,
}

/// Whether this tier is the fast one, by either of its names.
pub fn is_fast(tier: &str) -> bool {
    tier == FAST || tier == "priority"
}

impl Fast {
    fn finds(&self, why: Option<Why>, said: &str) {
        let mut f = self.0.lock().unwrap();
        // whatever the list says, it can only be refused after that; and once it is refused nobody asks for it any more
        if f.now != Some(why) && f.now != Some(Some(Why::Refused)) {
            (f.now, f.news, f.since) = (Some(why), Some((why, said.into())), Some(Instant::now()));
        }
    }

    /// It is not asked for any more.
    pub fn off(&self) -> bool {
        self.0.lock().unwrap().now == Some(Some(Why::Refused))
    }

    /// Nobody can say yet whether a question that asks for it will be taken.
    pub fn unsure(&self) -> bool {
        matches!(self.0.lock().unwrap().now, None | Some(Some(Why::Missing)))
    }

    /// It was refused, but that may have changed: the user has opened the settings since, or it was a while ago.
    pub fn due(&self) -> bool {
        self.due_after(AGAIN)
    }

    fn due_after(&self, most: Duration) -> bool {
        self.off() && self.0.lock().unwrap().since.is_some_and(|t| t.elapsed() >= most || opened_since(t))
    }

    /// The list was without it, and the user has opened the settings since, so it is worth another look. True once each time.
    pub fn list_due(&self) -> bool {
        let mut f = self.0.lock().unwrap();
        let due = f.now == Some(Some(Why::Missing)) && f.since.is_some_and(opened_since);
        if due {
            f.since = Some(Instant::now());
        }
        due
    }

    /// Ask for it again. The settings go on saying what was found out last until an answer has shown something else.
    pub fn try_again(&self) {
        *self.0.lock().unwrap() = Found::default();
    }

    /// An error from the server. True: it was about the speed, and from now on nobody asks for it.
    pub fn refused(&self, error: &Value) -> bool {
        let t = trouble(error);
        let about = t.param.contains(TIER) || t.text.contains(TIER);
        if about {
            self.finds(Some(Why::Refused), format!("{} {}", t.code, t.text).trim());
        }
        about
    }

    /// Take it out of a request if it is of no use. Returns whether it was in there.
    pub fn leave_out(&self, body: &mut Value) -> bool {
        self.off() && body.as_object_mut().is_some_and(|b| b.remove(TIER).is_some())
    }

    /// The list of models has come. None: it says nothing about speeds.
    pub fn listed(&self, there: Option<bool>) {
        let missed = self.0.lock().unwrap().now == Some(Some(Why::Missing));
        match there {
            Some(false) => self.finds(Some(Why::Missing), ""),
            // it is there now
            Some(true) if missed => self.finds(None, ""),
            _ => {}
        }
    }

    /// An answer has come to a question that asked for it. `tier`: the one that was really used, None if the server does not tell the truth
    /// about that, as with a plan.
    pub fn answered(&self, tier: Option<&str>) {
        let usual = tier.is_some_and(|t| !is_fast(t));
        let (slow, now) = {
            let mut f = self.0.lock().unwrap();
            f.slow = if usual { f.slow + 1 } else { 0 };
            (f.slow, f.now)
        };
        if slow >= IN_A_ROW {
            self.finds(Some(Why::Slower), "");
        } else if !usual && now != Some(Some(Why::Missing)) {
            self.finds(None, "");
        }
    }

    /// What is new about it. Told once.
    pub fn news(&self) -> Option<(Option<Why>, String)> {
        self.0.lock().unwrap().news.take()
    }
}

fn kind(plan: bool) -> &'static str {
    if plan { "fast plan" } else { "fast key" }
}

/// Keep it for the settings, which do not know what goes on in a run. `plan`: with a plan and not with a key. None: it works, or nobody knows.
pub fn keep(plan: bool, url: &str, model: &str, why: Option<Why>) -> Result<()> {
    if kept(plan, url, model) == why {
        return Ok(());
    }
    keep_in(Safe::usual().context("找不到用户文件夹")?.folder(), kind(plan), url, model, &why)
}

pub fn kept(plan: bool, url: &str, model: &str) -> Option<Why> {
    kept_in(Safe::usual()?.folder(), kind(plan), url, model)
}

/// The user wants it tried again, or it is another account: what the settings say about it is gone at once.
pub fn forget_kept(url: &str, model: &str) {
    for plan in [true, false] {
        if kept(plan, url, model).is_some() {
            DOUBTED.lock().unwrap().push((url.into(), model.into()));
            // only to be shown: it is asked for all the same
            let _ = keep(plan, url, model, None);
        }
    }
}

/// Whether the plan was without it so far, so that a sign-in from before may not know of a larger one. Asked once for every run.
pub fn doubted(url: &str, model: &str) -> bool {
    let mut all = DOUBTED.lock().unwrap();
    let before = all.len();
    all.retain(|(u, m)| u != url || m != model);
    all.len() < before || matches!(kept(true, url, model), Some(Why::Refused | Why::Missing))
}

fn opened_since(t: Instant) -> bool {
    OPENED.lock().unwrap().is_some_and(|o| o > t)
}

pub fn settings_opened() {
    *OPENED.lock().unwrap() = Some(Instant::now());
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn no() -> Value {
        // as the page of OpenAI on error codes has it
        json!({"error": {"message": "Invalid `service_tier` argument: The requested service tier is not allowed for this project.", "type": "invalid_request_error", "param": "service_tier", "code": null}})
    }

    #[test]
    fn only_what_the_service_has_said_counts() {
        let f = Fast::default();
        assert!(f.news().is_none() && !f.off());
        f.listed(None);
        f.listed(Some(true));
        assert_eq!(f.news(), None, "nothing is known by that");
        for other in [json!({"error": {"code": "rate_limit_exceeded", "message": "Rate limit reached"}}), json!({"error": {"param": "model", "message": "no"}}), Value::Null] {
            assert!(!f.refused(&other) && !f.off());
        }
        f.answered(Some("fast"));
        assert_eq!((f.news(), f.news()), (Some((None, String::new())), None), "it works, told once");
        assert!(f.refused(&no()) && f.off());
        let (why, said) = f.news().unwrap();
        assert!(why == Some(Why::Refused) && said.contains("not allowed for this project"));
        // what was still on its way
        f.answered(Some("priority"));
        f.refused(&no());
        f.listed(Some(false));
        assert!(f.news().is_none() && f.off());
        // some say it only in words
        assert!(Fast::default().refused(&json!({"error": {"message": "Unsupported service_tier"}})));
    }

    #[test]
    fn it_is_slower_only_after_many_answers_in_a_row() {
        let f = Fast::default();
        let answers = |n: u32, tier: &str| (0..n).for_each(|_| f.answered(Some(tier)));
        answers(IN_A_ROW - 1, "default");
        assert_eq!(f.news(), None);
        answers(1, "priority");
        assert_eq!(f.news(), Some((None, String::new())));
        answers(IN_A_ROW - 1, "default");
        assert_eq!(f.news(), None, "it has begun anew");
        answers(1, "default");
        assert_eq!(f.news(), Some((Some(Why::Slower), String::new())));
        assert!(!f.off(), "it is still asked for");
        answers(1, "fast");
        assert_eq!(f.news(), Some((None, String::new())));
    }

    #[test]
    fn the_list_of_a_plan_counts_more_than_an_answer_that_says_nothing() {
        let f = Fast::default();
        f.listed(Some(false));
        assert_eq!(f.news(), Some((Some(Why::Missing), String::new())));
        f.answered(None);
        assert_eq!(f.news(), None);
        assert!(f.refused(&no()) && f.news().is_some(), "and what is refused is refused");
    }

    #[test]
    fn what_is_refused_is_tried_again_after_a_while_or_when_the_settings_are_opened() {
        let f = Fast::default();
        assert!(f.unsure() && !f.due_after(Duration::ZERO), "nothing was refused");
        f.listed(Some(false));
        assert!(f.unsure() && !f.due_after(Duration::ZERO), "it is still asked for");
        f.refused(&no());
        assert!(!f.unsure() && f.due_after(Duration::ZERO) && !f.due_after(AGAIN));
        settings_opened();
        assert!(f.due());
        f.news();
        f.try_again();
        assert!(f.unsure() && !f.off() && !f.due() && f.news().is_none(), "what was found out stays in the settings for now");
        f.refused(&no());
        assert!(f.off() && !f.due() && f.news().is_some(), "opened before that, so it counts no more");
        f.try_again();
        f.answered(None);
        assert_eq!((f.news(), f.unsure()), (Some((None, String::new())), false), "now the plan has it, and the settings hear of it");
    }

    #[test]
    fn the_list_is_looked_at_again_when_the_settings_are_opened() {
        let f = Fast::default();
        settings_opened();
        assert!(!f.list_due(), "nothing is missing");
        f.listed(Some(false));
        f.news();
        assert!(!f.list_due(), "opened before that");
        settings_opened();
        assert!(f.list_due() && !f.list_due(), "once");
        f.listed(Some(false));
        f.listed(None);
        assert!(f.news().is_none(), "still without it");
        f.listed(Some(true));
        assert_eq!(f.news(), Some((None, String::new())), "the plan has it now");
        f.refused(&no());
        f.listed(Some(true));
        assert!(f.off(), "a refusal counts more than the list");
    }

    #[test]
    fn when_the_user_wants_it_again_the_next_run_gets_a_new_sign_in() {
        let (url, model) = ("https://doubted.test/v1", "gpt-6.1-terra");
        assert!(!doubted(url, model));
        keep(true, url, model, Some(Why::Refused)).unwrap();
        assert!(doubted(url, model) && doubted(url, model), "at every start, as long as it is refused");
        forget_kept(url, model);
        assert!(kept(true, url, model).is_none() && doubted(url, model));
        forget_kept(url, model);
        assert!(!doubted(url, model), "there was nothing to doubt");
    }

    #[test]
    fn it_is_kept_for_the_settings() {
        let (url, model) = ("https://of.this.test/v1", "gpt-6.1-terra");
        assert_eq!(kept(false, url, model), None);
        for why in [Some(Why::Refused), Some(Why::Slower), None, Some(Why::Missing)] {
            keep(false, url, model, why).unwrap();
            assert_eq!((kept(false, url, model), kept(true, url, model)), (why, None));
        }
    }
}
