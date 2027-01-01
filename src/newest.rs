//! Whether there is a newer version. The address of the newest release on GitHub leads on to another one that ends with its number: one short
//! answer, without a sign-in and without the limit the interface for programs has. Nothing about the user is sent, and nothing is downloaded:
//! they are told, and get it themselves.
use anyhow::{Context, Result};
use std::sync::Mutex;
use std::time::Duration;

/// Leads on to the newest release. Trial versions that are marked as such are left out by GitHub.
pub const LATEST: &str = "https://github.com/Lenfaa/SayHand/releases/latest";
/// The start has more important things to do.
const AT_FIRST: Duration = Duration::from_secs(15);
const EVERY: Duration = Duration::from_secs(24 * 3600);
/// So long after nobody answered.
const AGAIN: Duration = Duration::from_secs(3600);

type Number = [u32; 3];

static NEWEST: Mutex<Option<Number>> = Mutex::new(None);

/// The number of this version, for the user.
pub const OURS: &str = env!("CARGO_PKG_VERSION");

/// The newer version there is, as far as anybody has found out.
pub fn newer() -> Option<String> {
    let newest = (*NEWEST.lock().unwrap())?;
    (Some(newest) > number(OURS)).then(|| newest.map(|n| n.to_string()).join("."))
}

/// Look again and again, as long as the program runs. `wanted`: whether the user has nothing against it. `found`: there is one now.
pub async fn watch(wanted: impl Fn() -> bool, found: impl Fn()) {
    tokio::time::sleep(AT_FIRST).await;
    loop {
        let mut next = EVERY;
        if wanted() {
            match ask(LATEST).await {
                Ok(n) => {
                    let before = newer();
                    *NEWEST.lock().unwrap() = Some(n);
                    if newer() != before {
                        found();
                    }
                }
                // no line, or GitHub cannot be reached from here: that is nothing the user has to know
                Err(_) => next = AGAIN,
            }
        }
        tokio::time::sleep(next).await;
    }
}

async fn ask(url: &str) -> Result<Number> {
    let client = crate::proxy::client().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(15)).user_agent("sayhand").build()?;
    let r = client.head(url).send().await?;
    let to = r.headers().get("location").and_then(|l| l.to_str().ok()).with_context(|| format!("HTTP {}", r.status()))?;
    let tag = to.split_once("/releases/tag/").map(|(_, tag)| tag);
    tag.and_then(number).context("no number")
}

/// "v0.4.0" or "0.4.0". Anything else is not one of ours.
fn number(tag: &str) -> Option<Number> {
    let all: Option<Vec<u32>> = tag.strip_prefix('v').unwrap_or(tag).split('.').map(|n| n.parse().ok()).collect();
    all?.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn numbers_are_compared_as_numbers() {
        assert_eq!((number("v0.4.0"), number("0.10.2")), (Some([0, 4, 0]), Some([0, 10, 2])));
        assert!(number("v0.10.0") > number("v0.9.9") && number("v1.0.0") > number("v0.99.0") && number(OURS).is_some());
        for no in ["", "v", "v1", "v1.2", "v1.2.3.4", "v0.4.0-beta", "latest", "v0.4.x", "v-1.0.0"] {
            assert_eq!(number(no), None, "{no}");
        }
    }

    /// Somewhere that answers every request like this.
    async fn place(answer: &'static str) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = l.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let mut b = [0; 2048];
                let n = s.read(&mut b).await.unwrap_or(0);
                assert!(b[..n].starts_with(b"HEAD "), "the page itself is of no use");
                let _ = s.write_all(answer.as_bytes()).await;
            }
        });
        format!("http://{at}/releases/latest")
    }

    /// Goes online: cargo test -- --ignored github_itself
    #[tokio::test]
    #[ignore]
    async fn github_itself_knows_the_number() {
        assert!(ask(LATEST).await.unwrap() >= [0, 3, 0]);
    }

    #[tokio::test]
    async fn the_number_stands_in_the_address_it_leads_on_to() {
        let to = place("HTTP/1.1 302 Found\r\nlocation: https://github.com/Lenfaa/SayHand/releases/tag/v7.8.9\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").await;
        assert_eq!(ask(&to).await.unwrap(), [7, 8, 9]);
        for other in [
            "HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            "HTTP/1.1 302 Found\r\nlocation: https://github.com/login\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            "HTTP/1.1 302 Found\r\nlocation: https://github.com/a/b/releases/tag/nightly\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            "HTTP/1.1 429 Too Many Requests\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
        ] {
            let to = place(other).await;
            assert!(ask(&to).await.is_err(), "{other}");
        }
    }
}
