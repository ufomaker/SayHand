//! OpenCode (https://opencode.ai/docs/go) wants to know of every question which conversation it belongs to, and turns down whoever does not
//! say so. It also asks every program to give its name. Nobody else is told either of the two.
use reqwest::Url;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, USER_AGENT};
use std::sync::Arc;

const SESSION: HeaderName = HeaderName::from_static("x-opencode-session");
const NAME: &str = concat!("SayHand/", env!("CARGO_PKG_VERSION"));

/// One conversation, from its first question on. It goes by a random number, which says nothing about the user or this computer.
#[derive(Clone, Debug, PartialEq)]
pub struct Talk(Arc<str>);

impl Talk {
    pub fn begin() -> Self {
        Self(crate::wincrypt::random::<16>().iter().map(|b| format!("{b:02x}")).collect::<String>().into())
    }

    /// What goes along with everything that is sent to this address. Empty for everybody but OpenCode.
    pub fn papers(&self, address: &str) -> HeaderMap {
        let theirs = Url::parse(address).is_ok_and(|u| u.host_str().is_some_and(|h| h == "opencode.ai" || h.ends_with(".opencode.ai")));
        if !theirs {
            return HeaderMap::new();
        }
        let number = HeaderValue::from_str(&self.0).expect("only digits and letters");
        [(SESSION, number), (USER_AGENT, HeaderValue::from_static(NAME))].into_iter().collect()
    }
}
