//! The services the user has brought along. Each of them has a name, an address and a key of its own, and remembers which of its models does the
//! work and which one writes down what is said. Both are chosen from the same list, each for itself, see `accounts`.
use reqwest::Url;

/// The names of all keys that were entered for such a service begin with this; any other the user has put there themselves.
const OURS: &str = "SAYHAND_";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Service {
    /// Its section in the settings. It never changes, whatever becomes of the name and the address.
    pub id: String,
    /// For the user.
    pub name: String,
    pub url: String,
    /// The name its key is kept under, if it has one.
    pub key_env: String,
    /// The one that works, and the one that hears. Empty: none has been chosen yet.
    pub model: String,
    pub speech_model: String,
}

/// Nobody gives a variable this name for another program. Windows does not tell capitals from small letters here.
pub fn is_ours(name: &str) -> bool {
    name.get(..OURS.len()).is_some_and(|n| n.eq_ignore_ascii_case(OURS))
}

impl Service {
    pub fn key_name(id: &str) -> String {
        format!("{OURS}KEY_{}", id.to_ascii_uppercase())
    }

    /// Nobody else uses this key: it was entered for this service.
    pub fn key_is_its_own(&self) -> bool {
        is_ours(&self.key_env)
    }

    /// An id becomes a part of the name of a variable and of a file.
    pub fn may_be(id: &str) -> bool {
        !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    }

    /// An id for a new one, after its address, so that somebody who reads the settings knows which one it is.
    pub fn id_for(url: &str, taken: impl Fn(&str) -> bool) -> String {
        let host: String = host(url).to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
        let host = if Self::may_be(&host) { host } else { "own".into() };
        std::iter::once(host.clone()).chain((2..).map(|n| format!("{host}_{n}"))).find(|id| !taken(id)).expect("there is no end of numbers")
    }

    pub fn host(&self) -> String {
        host(&self.url)
    }

    /// Both addresses lead to the same place.
    pub fn is_at(&self, url: &str) -> bool {
        place(url).is_some_and(|p| place(&self.url) == Some(p))
    }
}

fn read(url: &str) -> Option<Url> {
    let url = url.trim();
    // the same computer answers when speech goes over a line that stays open
    let line = url.strip_prefix("wss://").map(|r| format!("https://{r}")).or(url.strip_prefix("ws://").map(|r| format!("http://{r}")));
    Url::parse(line.as_deref().unwrap_or(url)).ok().filter(|u| u.origin().is_tuple())
}

/// Where an address leads to, whatever comes behind it. A key that was entered for one place goes nowhere else.
pub fn place(url: &str) -> Option<String> {
    read(url).map(|u| u.origin().ascii_serialization())
}

pub fn host(url: &str) -> String {
    read(url).and_then(|u| Some(u.host_str()?.to_string() + &u.port().map_or(String::new(), |p| format!(":{p}")))).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_goes_nowhere_else() {
        let own = Service { url: "https://a.example/v1".into(), ..Service::default() };
        for same in ["https://A.example/v2/ ", "https://a.example:443", "wss://a.example/v1/realtime"] {
            assert!(own.is_at(same), "{same}");
        }
        for other in ["https://b.example/v1", "http://a.example/v1", "ws://a.example/v1", "https://a.example:8443/v1", "https://a.example.b.example", "https://a.example@b.example/", "a.example", ""] {
            assert!(!own.is_at(other), "{other}");
        }
        assert!(!Service::default().is_at(""), "nowhere is no place");
    }

    #[test]
    fn a_new_one_is_called_after_its_address() {
        let of = |url: &str, there: &[&str]| Service::id_for(url, |id| there.contains(&id));
        assert_eq!(of("https://OpenRouter.ai/api/v1", &[]), "openrouter_ai");
        assert_eq!(of("https://openrouter.ai/api/v1", &["openrouter_ai", "openrouter_ai_2"]), "openrouter_ai_3");
        assert_eq!(of("http://127.0.0.1:11434/v1", &[]), "127_0_0_1_11434");
        assert_eq!((of("http://[::1]:8000", &[]).as_str(), of("", &[]).as_str()), ("___1__8000", "own"));
        assert_eq!(Service::key_name("openrouter_ai_3"), "SAYHAND_KEY_OPENROUTER_AI_3");
        assert!(["", "a.b", "a-b", "千问", "a b"].iter().all(|id| !Service::may_be(id)));
    }
}
