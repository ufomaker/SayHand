//! What the window with the advanced settings shows and changes. Every value that counts for all models is described once, in `ALL`: where it
//! stands in the settings file, from where to where its slider goes, and what else the file may say. What is checked, shown and written follows
//! from that line. The others belong to the model in use, and what there is to choose depends on it.
use crate::accounts::{Lines, text};
use crate::config::{Api, Config, Provider};
use crate::probe;
use crate::wire::{Depth, Manner, little};
use serde_json::{Map, Value, json};

struct Setting {
    section: &'static str,
    /// In the settings file, and in the page as well.
    key: &'static str,
    kind: Kind,
}

#[derive(Clone, Copy)]
enum Kind {
    Number {
        /// From where to where it goes, and from one place to the next.
        slider: [f64; 3],
        /// The least and the most that may stand in the file. Whoever writes it there is not bound to the slider, and it is shown as it is.
        file: [f64; 2],
        /// 0 is possible as well, and means never.
        off: bool,
        is: fn(&Config) -> f64,
    },
    Switch(fn(&Config) -> bool),
}

const fn number(section: &'static str, key: &'static str, slider: [f64; 3], file: [f64; 2], is: fn(&Config) -> f64) -> Setting {
    Setting { section, key, kind: Kind::Number { slider, file, off: false, is } }
}

const fn number_or_never(section: &'static str, key: &'static str, slider: [f64; 3], file: [f64; 2], is: fn(&Config) -> f64) -> Setting {
    Setting { section, key, kind: Kind::Number { slider, file, off: true, is } }
}

const fn switch(section: &'static str, key: &'static str, is: fn(&Config) -> bool) -> Setting {
    Setting { section, key, kind: Kind::Switch(is) }
}

/// The values that count for all models. Their defaults are those of defaults/settings.toml.
static ALL: [Setting; 9] = [
    number("live", "respond_ms", [200.0, 3000.0, 100.0], [200.0, 10_000.0], |c| c.live.respond_ms as f64),
    number_or_never("live", "ask_every_ms", [500.0, 10_000.0, 500.0], [500.0, 60_000.0], |c| c.live.ask_every_ms as f64),
    number("screen", "quiet_ms", [0.0, 1000.0, 100.0], [0.0, 10_000.0], |c| c.screen.quiet_ms as f64),
    number_or_never("session", "go_on_s", [0.2, 5.0, 0.2], [0.0, 3600.0], |c| c.session.go_on_s),
    number("keyboard", "letter_ms", [5.0, 100.0, 5.0], [1.0, 200.0], |c| c.keyboard.letter_ms as f64),
    number("mouse", "size", [12.0, 48.0, 2.0], [12.0, 64.0], |c| c.mouse.size as f64),
    switch("session", "ask_first", |c| c.session.ask_first),
    number_or_never("model", "look_back_s", [10.0, 60.0, 5.0], [10.0, 60.0], |c| c.model.look_back_s as f64),
    number("model", "look_back_per_s", [2.0, 15.0, 1.0], [1.0, 30.0], |c| c.model.look_back_per_s as f64),
];

fn on(yes: bool) -> &'static str {
    if yes { "on" } else { "off" }
}

/// Whether the program can work with what the file says.
pub fn check(cfg: &Config) -> Result<(), String> {
    for s in &ALL {
        let Kind::Number { file: [least, most], off, is, .. } = s.kind else { continue };
        let now = is(cfg);
        if !(least..=most).contains(&now) && !(off && now == 0.0) {
            let may_be = if off && least > 0.0 { "应为 0 或" } else { "取值范围为" };
            return Err(format!("[{}] {} {may_be} {least}–{most}，当前为 {now}", s.section, s.key));
        }
    }
    Ok(())
}

/// Everything the page shows. `works`: there is a model in use; otherwise there is nothing to choose about it.
pub fn state(cfg: &Config, works: bool) -> Value {
    let delivered = Config::delivered();
    let mut all = Map::new();
    for s in &ALL {
        let shown = match s.kind {
            Kind::Number { slider: [min, max, step], off, is, .. } => json!({"value": is(cfg), "usual": is(&delivered), "min": min, "max": max, "step": step, "off": off}),
            Kind::Switch(is) => json!({"value": on(is(cfg)), "usual": on(is(&delivered))}),
        };
        all.insert(s.key.into(), shown);
    }
    if works {
        let p = &cfg.provider;
        all.extend(thinking(p, &Depths::of(p)));
        all.insert("precise".into(), if p.api.traits().aims { Value::Null } else { json!({"value": on(p.precise), "usual": "off"}) });
    }
    all.into()
}

/// What was chosen in the page, as lines of the settings. None: there is no such thing, or not with this model.
pub fn chosen(id: &str, value: &str, cfg: &Config) -> Option<Lines> {
    let p = &cfg.provider;
    let of_the_model = |key, value| vec![(format!("provider.{}", p.name), key, value)];
    match (id, value) {
        ("effort", _) => Depths::of(p).words().contains(&value).then(|| of_the_model("effort", text(value))),
        ("think", "on" | "off") if Depths::of(p) == Depths::Switch => Some(of_the_model("effort", text(if value == "on" { LONGER } else { "none" }))),
        ("precise", "on" | "off") if !p.api.traits().aims => Some(of_the_model("precise", (value == "on").to_string())),
        _ => {
            let s = ALL.iter().find(|s| s.key == id)?;
            Some(vec![(s.section.into(), s.key, s.kind.written(value)?)])
        }
    }
}

impl Kind {
    /// This value as it stands in the file. None: it cannot be chosen.
    fn written(self, value: &str) -> Option<String> {
        match self {
            Self::Number { slider: [min, max, step], off, .. } => {
                let value: f64 = value.parse().ok()?;
                // three times 0.2 is not 0.6 to a computer
                let place = ((value / step).round() * step * 1000.0).round() / 1000.0;
                ((min..=max).contains(&place) || off && value == 0.0).then(|| place.to_string())
            }
            Self::Switch(_) => ["on", "off"].contains(&value).then(|| (value == "on").to_string()),
        }
    }
}

// ---- how long the model thinks ----

/// What a service is told that only knows whether it is to think. Any other word would do; this one all the others know as well.
const LONGER: &str = "medium";

/// What the model in use can be told about how long to think.
#[derive(Debug, PartialEq)]
enum Depths {
    /// One of these words, from the shortest on.
    Words(Vec<&'static str>),
    /// Only whether it is to think at all.
    Switch,
    /// Nothing.
    Fixed,
}

impl Depths {
    fn of(p: &Provider) -> Self {
        let found = if p.api == Api::Custom { probe::kept(&p.url, &p.model) } else { None };
        Self::with(p.api, found.map(|f| f.manner))
    }

    /// `manner`: what was found out about a service of the user's own.
    fn with(api: Api, manner: Option<Manner>) -> Self {
        let mut words = api.traits().depths.to_vec();
        if api != Api::Custom {
            return Self::Words(words);
        }
        match manner.as_ref().map_or(Depth::Silent, |m| m.depth) {
            Depth::Silent => Self::Fixed,
            Depth::Thinking | Depth::Enable => Self::Switch,
            Depth::Effort | Depth::Reasoning => {
                // one that cannot do without
                if manner.is_some_and(|m| !m.least.is_empty() && !little(&m.least)) {
                    words.retain(|w| !little(w));
                }
                Self::Words(words)
            }
        }
    }

    fn words(&self) -> &[&'static str] {
        if let Self::Words(w) = self { w } else { &[] }
    }
}

fn thinking(p: &Provider, can: &Depths) -> Option<(String, Value)> {
    let is = p.effort.as_str();
    Some(match can {
        Depths::Words(words) => {
            let usual = words[0];
            let is = if is == "none" { usual } else { is };
            // the file may say a word that is not offered here
            let more = (!is.is_empty() && !words.contains(&is)).then_some(is);
            ("effort".into(), json!({"value": is, "usual": usual, "options": words.iter().copied().chain(more).collect::<Vec<_>>()}))
        }
        Depths::Switch => ("think".into(), json!({"value": on(!little(is)), "usual": "off"})),
        Depths::Fixed => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::with_line;
    use crate::wire::Format;

    const DELIVERED: &str = include_str!("../defaults/settings.toml");

    /// The settings as they are after these were chosen one after the other.
    fn after(from: &str, all: &[(&str, &str)]) -> Config {
        let text = all.iter().fold(from.to_string(), |text, (id, value)| {
            let lines = chosen(id, value, &Config::of_text(&text).unwrap()).unwrap_or_else(|| panic!("{id} = {value}"));
            lines.iter().fold(text, |text, (section, key, value)| with_line(&text, section, key, value).unwrap())
        });
        Config::of_text(&text).unwrap()
    }

    #[test]
    fn every_line_of_the_table_fits_the_file_and_the_guides() {
        let usual = Config::delivered();
        for s in &ALL {
            for guide in [include_str!("../defaults/SETTINGS.md"), include_str!("../defaults/设置说明.md")] {
                assert!(guide.contains(&format!("- `{}`", s.key)), "{} is explained", s.key);
            }
            let Kind::Number { slider: [min, max, _], file: [least, most], is, .. } = s.kind else { continue };
            assert!(least <= min && max <= most, "{}", s.key);
            let usual = is(&usual);
            assert_eq!(s.kind.written(&usual.to_string()), Some(usual.to_string()), "{}: what is delivered can be chosen again", s.key);
        }
    }

    #[test]
    fn what_is_chosen_is_in_force_and_shown() {
        for s in &ALL {
            let values = match s.kind {
                Kind::Number { slider: [min, max, _], off, .. } => [Some(min), Some(max), off.then_some(0.0)].into_iter().flatten().map(|v| (v.to_string(), json!(v))).collect::<Vec<_>>(),
                Kind::Switch(_) => ["on", "off"].map(|v| (v.to_string(), json!(v))).to_vec(),
            };
            for (value, shown) in values {
                assert_eq!(state(&after(DELIVERED, &[(s.key, &value)]), false)[s.key]["value"], shown, "{} = {value}", s.key);
            }
        }
        let c = after(DELIVERED, &[("go_on_s", "0.6000000000000001"), ("letter_ms", "40")]);
        assert_eq!((c.session.go_on_s, c.keyboard.letter_ms), (0.6, 40));
        // neither beside the slider nor something else
        let c = Config::delivered();
        for (id, value) in [("size", "50"), ("size", "0"), ("size", "large"), ("letter_ms", "1"), ("ask_every_ms", "-500"), ("ask_first", "1"), ("max_parallel", "3")] {
            assert!(chosen(id, value, &c).is_none(), "{id} = {value}");
        }
    }

    #[test]
    fn what_stands_in_the_file_is_shown_as_it_is() {
        let c = Config::of_text("[mouse]\nsize = 64\n[session]\ngo_on_s = 3600\nask_first = false\n[provider.openai]\neffort = \"xhigh\"").unwrap();
        let s = state(&c, true);
        assert_eq!((&s["size"]["value"], &s["size"]["usual"], &s["size"]["max"], &s["go_on_s"]["value"], &s["ask_first"]["value"]), (&json!(64.0), &json!(18.0), &json!(48.0), &json!(3600.0), &json!("off")));
        assert_eq!(s["effort"], json!({"value": "xhigh", "usual": "none", "options": ["none", "low", "medium", "high", "xhigh"]}));
        for (text, says) in [("[mouse]\nsize = 65", "[mouse] size 取值范围为 12–64，当前为 65"), ("[live]\nask_every_ms = 400", "[live] ask_every_ms 应为 0 或 500–60000，当前为 400"), ("[session]\ngo_on_s = -1", "取值范围为 0–3600")] {
            assert!(Config::of_text(text).unwrap_err().contains(says), "{text}");
        }
    }

    #[test]
    fn what_belongs_to_a_model_goes_with_it() {
        let c = Config::delivered();
        let s = state(&c, true);
        assert_eq!((&s["effort"]["options"], &s["precise"]), (&json!(["none", "low", "medium", "high"]), &Value::Null));
        assert!(chosen("precise", "on", &c).is_none() && chosen("think", "on", &c).is_none() && chosen("effort", "max", &c).is_none());
        let nobody = state(&c, false);
        assert!(["effort", "think", "precise"].iter().all(|k| nobody.get(k).is_none()));
        let deepseek = with_line(DELIVERED, "model", "provider", "\"deepseek\"").unwrap();
        let c = after(&deepseek, &[("effort", "max"), ("precise", "on")]);
        assert_eq!((c.provider.effort.as_str(), c.provider.precise, c.named("openai").unwrap().effort.as_str()), ("max", true, "none"), "only its own");
        let s = state(&c, true);
        assert_eq!((&s["effort"]["value"], &s["effort"]["options"], &s["precise"]["value"]), (&json!("max"), &json!(["none", "low", "high", "max"]), &json!("on")));
    }

    #[test]
    fn a_service_of_the_users_own_offers_what_was_found_out() {
        let with = |depth, least: &str| Depths::with(Api::Custom, Some(Manner { depth, least: least.into(), ..Manner::new(Format::Chat) }));
        assert_eq!(with(Depth::Effort, "none"), Depths::Words(vec!["none", "low", "medium", "high"]));
        assert_eq!(with(Depth::Reasoning, "low"), Depths::Words(vec!["low", "medium", "high"]), "it never does without");
        assert_eq!([with(Depth::Thinking, ""), with(Depth::Enable, ""), with(Depth::Silent, ""), Depths::with(Api::Custom, None)], [Depths::Switch, Depths::Switch, Depths::Fixed, Depths::Fixed]);
        let shown = |effort: &str, can| thinking(&Provider { effort: effort.into(), ..Provider::default() }, &can);
        assert_eq!(shown("none", with(Depth::Reasoning, "low")).unwrap().1, json!({"value": "low", "usual": "low", "options": ["low", "medium", "high"]}));
        assert_eq!([shown("none", Depths::Switch), shown(LONGER, Depths::Switch)].map(|s| s.unwrap().1["value"].clone()), ["off", "on"]);
        assert!(shown("none", Depths::Fixed).is_none());
    }
}
