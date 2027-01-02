//! What went wrong, in the few words the user can do something with, and what they can press then. The whole text of an error goes to the
//! terminal and the log.
use crate::config::Api;
use crate::ui::t;

/// An error with this in it is about a service the user has brought along, whoever else is asked besides.
pub const OWN: &str = "自定义 API：";

/// A key is there and was not sent, because it belongs somewhere else. What stands behind this is for the user to read.
pub const HELD: &str = "API Key 未发送：";

pub fn is_held(e: &anyhow::Error) -> bool {
    format!("{e:#}").contains(HELD)
}

/// The same text without the marks above.
pub fn told(why: &str) -> String {
    why.split_once(HELD).map_or_else(|| why.replace(OWN, ""), |(_, why)| why.into())
}

/// What the user is told. Whatever is none of these keeps the words of the place where it happened.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Trouble {
    /// The key is not accepted.
    Key(Api),
    /// It belongs to another address than the one in the settings, and was not sent.
    Held,
    /// There is no money left on the account.
    Money(Api),
    /// What the ChatGPT plan allows is used up.
    Used,
    /// The ChatGPT account has to be connected anew.
    Login,
    /// Too many requests at once, or too much is asked of the service by everybody.
    Busy(Api),
    /// The service is not offered where the user is.
    Region(Api),
    /// This computer has no connection to the internet.
    Offline,
    /// It has, but the service does not answer.
    Unreachable(Api),
    /// The service that the user has brought along is there, and cannot be used for this: the address, the model or what it can do is wrong.
    Unfit,
    /// The question has arrived, and nothing comes back.
    Quiet(Api),
    /// The microphone delivers silence.
    Silent,
    /// It cannot be opened, or there is none.
    NoMic,
    /// Nothing usable came from the model, again and again.
    Lost,
    /// The user has set how much may be spent.
    Budget,
}

/// What a press on the button beside the words does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cure {
    /// Open the settings, on the page that is about it.
    Settings,
    /// Open this address in the browser.
    Web(&'static str),
    /// Try once more.
    Again,
}

impl Trouble {
    /// What stands behind the text of an error. `api`: whose service was asked. None: it is something else.
    pub fn of(error: &str, api: Api) -> Option<Self> {
        let own = error.contains(OWN);
        let (low, api) = (error.to_lowercase(), if own { Api::Custom } else { api });
        let has = |words: &[&str]| words.iter().any(|w| low.contains(w));
        // a number that stands alone, and not one inside an id
        let code = |n: &str| low.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == n);
        Some(match () {
            // the names and addresses in it may contain any of the words below
            _ if error.contains(HELD) => Self::Held,
            // nobody signs in to a service with a key, whatever it says
            _ if api != Api::Custom && has(&["订阅额度已用完", "usage_limit"]) => Self::Used,
            _ if api != Api::Custom && has(&["login", "已退出登录", "登录被拒绝"]) => Self::Login,
            _ if has(&["insufficient_quota", "credit_balance", "spend_limit", "insufficient balance", "exceeded your current quota", "billing_hard_limit", "余额不足"]) || code("402") => Self::Money(api),
            _ if has(&["country, region", "unsupported_country"]) => Self::Region(api),
            _ if has(&["invalid_api_key", "incorrect api key", "authentication fails", "不是有效的 key"]) || code("401") => Self::Key(api),
            _ if has(&["rate_limit", "overloaded", "server is busy", "server_error"]) || ["429", "500", "502", "503", "529"].iter().any(|n| code(n)) => Self::Busy(api),
            // it was reached, and then nothing came back
            _ if has(&["请求超时", "回答中断", "无响应", "回答超时", "took too long"]) && online() => Self::Quiet(api),
            _ if has(&["error sending request", "dns", "连不上", "connect", "timed out", "os error", "超时", "连接", "中断", "无响应"]) => {
                if online() { Self::Unreachable(api) } else { Self::Offline }
            }
            _ if own => Self::Unfit,
            _ => return None,
        })
    }

    /// Asking again does not help: the user has to do something first.
    pub fn lasts(self) -> bool {
        matches!(self, Self::Key(_) | Self::Held | Self::Money(_) | Self::Used | Self::Login | Self::Region(_) | Self::Unfit)
    }

    pub fn text(self) -> String {
        let who = |a: Api| match a {
            Api::OpenAi => "OpenAI",
            Api::DeepSeek => "DeepSeek",
            Api::Custom => t("自定义 API", "Your API"),
        };
        match self {
            Self::Key(Api::Custom) => t("自定义 API 的 Key 无效", "Your API’s key is invalid").into(),
            Self::Unreachable(Api::Custom) => t("无法连接自定义 API", "Can’t reach your API").into(),
            Self::Key(a) => format!("{} {}", who(a), t("API Key 无效", "API key is invalid")),
            Self::Held => t("API Key 与服务地址不匹配", "API key and address don’t match").into(),
            Self::Money(a) => t(format!("{} 余额不足", who(a)), format!("{} balance is empty", who(a))),
            Self::Used => t("ChatGPT 额度已用完", "ChatGPT usage limit reached").into(),
            Self::Login => t("ChatGPT 登录已失效", "ChatGPT sign-in has expired").into(),
            Self::Busy(a) => t(format!("{} 繁忙", who(a)), format!("{} is busy", who(a))),
            Self::Region(a) => t(format!("{} 在当前地区不可用", who(a)), format!("{} isn’t available here", who(a))),
            Self::Offline => t("网络未连接", "No internet connection").into(),
            Self::Unreachable(a) => t(format!("无法连接 {}", who(a)), format!("Can’t reach {}", who(a))),
            Self::Unfit => t("自定义 API 无法使用", "Your API can’t be used").into(),
            Self::Quiet(a) => t(format!("{} 没有回应", who(a)), format!("{} isn’t responding", who(a))),
            Self::Silent => t("麦克风没有声音", "No sound from the microphone").into(),
            Self::NoMic => t("无法使用麦克风", "The microphone can’t be used").into(),
            Self::Lost => t("未能完成", "Couldn’t finish").into(),
            Self::Budget => t("已达到费用上限", "Spending limit reached").into(),
        }
    }

    pub fn cure(self) -> Option<Cure> {
        Some(match self {
            Self::Key(_) | Self::Held | Self::Login | Self::Region(_) | Self::Unfit | Self::Silent | Self::NoMic => Cure::Settings,
            Self::Money(Api::DeepSeek) => Cure::Web("pay-deepseek"),
            Self::Money(Api::OpenAi) => Cure::Web("pay-api"),
            // where that is paid for is known to nobody here
            Self::Money(Api::Custom) => Cure::Again,
            Self::Used => Cure::Web("usage"),
            Self::Busy(_) | Self::Offline | Self::Unreachable(_) | Self::Quiet(_) | Self::Lost => Cure::Again,
            Self::Budget => return None,
        })
    }

    /// What stands on the button.
    pub fn button(self) -> &'static str {
        match (self, self.cure()) {
            (Self::Money(_), Some(Cure::Web(_))) => t("充值", "Top up"),
            (_, Some(Cure::Settings)) => t("设置", "Settings"),
            (_, Some(Cure::Web(_))) => t("查看", "View"),
            (_, Some(Cure::Again)) => t("重试", "Try again"),
            (_, None) => "",
        }
    }
}

/// Whether Windows has a connection to anywhere.
#[cfg(windows)]
fn online() -> bool {
    #[link(name = "wininet")]
    unsafe extern "system" {
        fn InternetGetConnectedState(flags: *mut u32, reserved: u32) -> i32;
    }
    // tests must not depend on where they run
    cfg!(test) || unsafe { InternetGetConnectedState(&mut 0, 0) } != 0
}

#[cfg(target_os = "macos")]
fn online() -> bool {
    cfg!(test) || crate::macos::crypto_bridge::network_online()
}

#[cfg(not(any(windows, target_os = "macos")))]
fn online() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_told_apart() {
        use Api::{DeepSeek, OpenAi};
        for (text, api, what) in [
            (r#"HTTP 401 Unauthorized: {"error":{"message":"Incorrect API key provided","code":"invalid_api_key"}}"#, OpenAi, Some(Trouble::Key(OpenAi))),
            (r#"HTTP 401 Unauthorized: {"error":{"message":"Authentication Fails"}}"#, DeepSeek, Some(Trouble::Key(DeepSeek))),
            (r#"HTTP 402 Payment Required: {"error":{"message":"Insufficient Balance"}}"#, DeepSeek, Some(Trouble::Money(DeepSeek))),
            (r#"HTTP 429 Too Many Requests: {"error":{"code":"insufficient_quota"}}"#, OpenAi, Some(Trouble::Money(OpenAi))),
            (r#"HTTP 429 Too Many Requests: {"error":{"code":"rate_limit_exceeded"}}"#, OpenAi, Some(Trouble::Busy(OpenAi))),
            (r#"HTTP 403 Forbidden: {"error":{"code":"unsupported_country_region_territory"}}"#, OpenAi, Some(Trouble::Region(OpenAi))),
            ("HTTP 503 Service Unavailable: ", DeepSeek, Some(Trouble::Busy(DeepSeek))),
            ("error sending request for url (https://api.deepseek.com/chat/completions)", DeepSeek, Some(Trouble::Unreachable(DeepSeek))),
            ("请求超时: deadline has elapsed", OpenAi, Some(Trouble::Quiet(OpenAi))),
            ("回答中断: deadline has elapsed", DeepSeek, Some(Trouble::Quiet(DeepSeek))),
            ("连接超时: deadline has elapsed", OpenAi, Some(Trouble::Unreachable(OpenAi))),
            ("ChatGPT 订阅额度已用完，或达到为本程序设置的上限：https://x", OpenAi, Some(Trouble::Used)),
            ("凭据续期失败", OpenAi, None),
            // whoever else is at work
            ("自定义 API：HTTP 401 Key 无效", DeepSeek, Some(Trouble::Key(Api::Custom))),
            ("自定义 API：HTTP 401 Key 无效，或没有权限使用这个模型：please login again", OpenAi, Some(Trouble::Key(Api::Custom))),
            ("自定义 API：连不上", OpenAi, Some(Trouble::Unreachable(Api::Custom))),
            ("自定义 API：回答超时", OpenAi, Some(Trouble::Quiet(Api::Custom))),
            ("gpt-live 需要 API key: API Key 未发送：地址已从 connect.example 改为 login.example:503，请重新填写 API Key。", OpenAi, Some(Trouble::Held)),
            ("自定义 API：这个模型看不了图，不能用来操作电脑", OpenAi, Some(Trouble::Unfit)),
            // part of an id
            ("no such thing: req_a401f4290", OpenAi, None),
            ("无法识别的动作 jump", OpenAi, None),
        ] {
            assert_eq!(Trouble::of(text, api), what, "{text}");
        }
    }

    #[test]
    fn the_words_fit_beside_the_ball() {
        for w in [Trouble::Key(Api::DeepSeek), Trouble::Held, Trouble::Unfit, Trouble::Region(Api::OpenAi), Trouble::Silent, Trouble::Budget] {
            assert!(w.text().chars().count() < 40 && !w.text().contains(['。', '，']));
            assert_eq!(w.cure().is_none(), w.button().is_empty());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_nw_path_monitor_answers_without_hanging() {
        let t0 = std::time::Instant::now();
        let _is_online = crate::macos::crypto_bridge::network_online();
        assert!(t0.elapsed() < std::time::Duration::from_secs(2));
    }
}
