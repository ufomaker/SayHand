//! Once a task is over, one sentence is written about it, so that the user can come back to it some days later, or none if nobody will ever
//! ask about it again. That sentence is all that stays.
//!
//! It is done by a question of its own, in the background and in a conversation of its own, once nobody waits for anything any more. So
//! the model at work never has to think of it, and it costs next to nothing: there are no pictures in it.
//!
//! What the user has typed or had typed is never in it, only how much it was. What they want from now on is not taken from here either: that
//! comes from their own words alone, see `kept.rs`, for in what the model has answered there may be something that stood on the screen.
use crate::action::Action;
use crate::auth::Auth;
use crate::config::{Api, OPENAI_URL, Provider};
use crate::memory::{both_ends, hide};
use crate::prompts::Prompts;
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// So many of the steps and texts are told, the last ones, and so much of every one and of what was said.
const STEPS: usize = 60;
const TEXTS: usize = 12;
const TEXT: usize = 300;
const SAID: usize = 600;
/// The longest note, in characters. It is asked for less, but nobody counts exactly.
const NOTE: usize = 120;
const TIME: &str = "%Y-%m-%d %H:%M";
/// Asked with a key at OpenAI itself, this one is quick, cheap and good enough.
const SMALL: &str = "gpt-6-luna";

/// A task that is over.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Over {
    pub from: String,
    pub to: String,
    pub name: Option<String>,
    pub said: String,
    /// The steps that were carried out, in words.
    pub steps: Vec<String>,
    /// What the model has noted or answered.
    pub texts: Vec<String>,
    pub ending: String,
}

/// A step in words, without places. `pressed`: what the model said it was. None: it is of no interest later.
pub fn step(a: &Action, pressed: Option<&str>) -> Option<String> {
    let on = |what: &str| pressed.map_or(what.to_string(), |p| format!("{what}: {p}"));
    Some(match a {
        Action::Click { .. } => on("click"),
        Action::DoubleClick { .. } => on("double click"),
        Action::RightClick { .. } => on("right click"),
        Action::Drag { .. } => on("drag"),
        Action::ClickText { .. } => "click".into(),
        // whatever it is, it belongs to the user
        Action::Type { text } => format!("typed {} characters", text.chars().count()),
        Action::Hotkey { keys } => format!("pressed {keys}"),
        Action::OpenApp { name } => format!("opened {name}"),
        Action::Scroll { .. } => "scroll".into(),
        Action::Task { name: Some(n), .. } => format!("called the task {n}"),
        _ => return None,
    })
}

/// The same step several times in a row is told once.
fn together(steps: &[String]) -> Vec<String> {
    let mut out: Vec<(String, usize)> = vec![];
    for s in steps {
        match out.last_mut() {
            Some((last, n)) if last == s => *n += 1,
            _ => out.push((s.clone(), 1)),
        }
    }
    out.into_iter().map(|(s, n)| if n > 1 { format!("{s} ({n} times)") } else { s }).collect()
}

impl Over {
    /// What is left of it until the sentence is written: no more than is needed for that, and no passwords.
    pub fn new(from: DateTime<Local>, to: DateTime<Local>, name: Option<&str>, said: &str, steps: Vec<String>, texts: Vec<String>, ending: &str) -> Self {
        let cut = |s: &str, most| both_ends(&hide(s.trim()), most);
        let steps = together(&steps);
        let left = steps.len().saturating_sub(STEPS);
        let before = (left > 0).then(|| format!("（前面还有 {left} 步）"));
        Self {
            from: from.format(TIME).to_string(),
            to: to.format(TIME).to_string(),
            name: name.map(hide),
            said: cut(said, SAID),
            steps: before.into_iter().chain(steps[left..].iter().map(|s| cut(s, TEXT))).collect(),
            texts: texts[texts.len().saturating_sub(TEXTS)..].iter().map(|s| cut(s, TEXT)).collect(),
            ending: ending.into(),
        }
    }

    /// The day on which it was over.
    pub fn day(&self) -> Option<NaiveDate> {
        Some(NaiveDateTime::parse_from_str(&self.to, TIME).ok()?.date())
    }

    fn told(&self) -> String {
        let all = |t: &[String]| t.join("；").replace('\n', " / ");
        let mut out = String::new();
        if let Some(n) = &self.name {
            out += &format!("助手叫它：{n}\n");
        }
        out += &format!("用户说的：{}\n", self.said.replace('\n', " / "));
        out += &format!("助手做的，按先后：{}\n", if self.steps.is_empty() { "没有动电脑".into() } else { all(&self.steps) });
        if !self.texts.is_empty() {
            out += &format!("助手记下、回答过的：{}\n", all(&self.texts));
        }
        out + &format!("最后：{}", self.ending)
    }

    /// The question, as the Responses API has it.
    pub fn question(&self, prompts: &Prompts, p: &Provider, auth: &Auth) -> Value {
        let mut b = json!({"model": writer(p, auth), "stream": true, "reasoning": {"effort": "none"}, "instructions": prompts.note("afterwards", &[]), "input": self.told()});
        if p.api.traits().stores {
            b["store"] = json!(false);
        }
        b
    }
}

/// Who writes it: a small model where it is known that there is one, and otherwise the one that was at work.
pub fn writer<'a>(p: &'a Provider, auth: &Auth) -> &'a str {
    let official = p.api == Api::OpenAi && auth.plan().is_none() && p.url.trim_end_matches('/') == OPENAI_URL;
    if official { SMALL } else { &p.model }
}

/// The note, as it is kept. None: there was nothing to say.
pub fn note(answer: &str) -> Option<String> {
    let text = answer.trim().trim_matches(['"', '“', '”']).split_whitespace().collect::<Vec<_>>().join(" ");
    let bare = text.trim_end_matches(['。', '.', '！', '!']).to_lowercase();
    if ["", "无", "没有", "none", "nothing"].contains(&bare.as_str()) {
        return None;
    }
    let cut: String = text.chars().take(NOTE).collect();
    Some(hide(&if cut.len() < text.len() { format!("{cut}…") } else { cut }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key::Key;

    fn over() -> Over {
        let acts = [
            Action::OpenApp { name: "Excel".into() },
            Action::Click { x: 1, y: 2 },
            Action::Click { x: 3, y: 4 },
            Action::Type { text: "工资 12000".into() },
            Action::Hotkey { keys: "ctrl+s".into() },
            Action::Move { x: 1, y: 1 },
        ];
        let now = Local::now();
        let steps = acts.iter().filter_map(|a| step(a, None)).collect();
        Over::new(now, now, None, "把三家报价填进表里，密码是 hunter2", steps, vec!["存成了 报价.xlsx\n还差第三家".into()], "It was not finished.")
    }

    #[test]
    fn what_is_told_of_a_task() {
        let t = over();
        let told = "用户说的：把三家报价填进表里，密码是 [不记]\n助手做的，按先后：opened Excel；click (2 times)；typed 8 characters；pressed ctrl+s\n助手记下、回答过的：存成了 报价.xlsx / 还差第三家\n最后：It was not finished.";
        assert_eq!(t.told(), told);
        assert_eq!(Over { name: Some("填报价".into()), ..t.clone() }.told(), format!("助手叫它：填报价\n{told}"));
        assert_eq!(t.day(), Some(Local::now().date_naive()));
        assert_eq!(step(&Action::Click { x: 1, y: 1 }, Some("保存按钮")).unwrap(), "click: 保存按钮");
        // a long one: what was said at the end counts as much as the beginning, and of the rest the newest
        let now = Local::now();
        let many = |what: &str| (0..200).map(|n| format!("{what} {n}")).collect::<Vec<_>>();
        let long = Over::new(now, now, None, &format!("开头{}结尾", "很长".repeat(900)), many("opened"), many("第"), "").told();
        assert!(long.contains("开头") && long.contains("结尾") && long.contains("（前面还有 140 步）；opened 140；") && long.contains("opened 199"), "{long}");
        assert!(long.contains("第 199") && !long.contains("第 187") && long.chars().count() < 2000, "{long}");
        assert!(Over::new(now, now, None, "你好", vec![], vec!["你好！".into()], "").told().contains("没有动电脑"));
    }

    #[test]
    fn who_writes_it() {
        let key = Auth::Key(Key::fake("x"));
        let openai = Provider::default();
        assert_eq!(writer(&openai, &key), SMALL);
        // nobody knows which models there are behind another address
        let other = Provider { url: "https://example.com/v1".into(), ..openai.clone() };
        assert_eq!(writer(&other, &key), openai.model);
        for api in [Api::OpenAi, Api::DeepSeek] {
            let q = over().question(&Prompts::of(api), &Provider { api, ..openai.clone() }, &key);
            assert!(q["instructions"].as_str().unwrap().contains("50 个字") && q.get("tools").is_none());
            assert_eq!(q.get("store").is_some(), api == Api::OpenAi);
            assert!(!q.to_string().contains("12000"), "what was typed stays here");
        }
    }

    #[test]
    fn what_is_kept_of_the_answer() {
        assert_eq!(note(" “表存成了 报价.xlsx，\n还差第三家。” ").unwrap(), "表存成了 报价.xlsx， 还差第三家。");
        for s in ["", "无", "无。", "None.", " \n"] {
            assert_eq!(note(s), None, "{s:?}");
        }
        assert_eq!(note(&"字".repeat(500)).unwrap().chars().count(), NOTE + 1);
        assert!(!note("验证码 482913 已填").unwrap().contains("482913"));
    }
}
