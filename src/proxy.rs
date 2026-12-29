//! Proxy routing for HTTP requests and WebSockets. By default SayHand follows the Windows system proxy so users behind a system-wide proxy
//! can sign in without extra setup; `settings.toml` can also turn proxying off or override the address with an explicit HTTP proxy.
use reqwest::{Client, ClientBuilder, Proxy, Url};
use std::io::{self, ErrorKind};
use std::net::IpAddr;
use std::sync::RwLock;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::{
    Error,
    handshake::client::{Request, Response},
};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, client_async_tls, connect_async};
#[cfg(windows)]
use windows::Win32::Foundation::ERROR_MORE_DATA;
#[cfg(windows)]
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW};
#[cfg(windows)]
use windows::core::{PCWSTR, w};

/// How outbound HTTP and WebSocket connections choose a proxy.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Mode {
    /// Never use a proxy.
    Direct,
    /// Follow the Windows system proxy settings.
    #[default]
    System,
    /// Use this HTTP proxy instead of the Windows system proxy.
    Fixed(Url),
}

/// The Windows system proxy as it stands in Internet Settings.
#[derive(Clone, Debug, PartialEq)]
struct System {
    server: String,
    bypass: String,
}

// Shared by the settings window and the background engine without mutating process environment variables.
static MODE: RwLock<Mode> = RwLock::new(Mode::System);

#[cfg(windows)]
const INTERNET_SETTINGS: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings");

pub fn parse(value: &str) -> Result<Mode, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(Mode::System);
    }
    if value.eq_ignore_ascii_case("none") {
        return Ok(Mode::Direct);
    }
    parse_url(value).map(Mode::Fixed)
}

fn parse_url(value: &str) -> Result<Url, String> {
    let value = value.trim();
    let bad = "请填写 HTTP 代理地址，例如 http://127.0.0.1:7890（不含用户名、密码或路径），留空跟随系统代理，或填 \"none\" 直连";
    let host = value.strip_prefix("http://").unwrap_or(value);
    if host.is_empty() || (host == value && host.rsplit_once(':').is_none_or(|(_, port)| port.parse::<u16>().is_err())) {
        return Err(bad.into());
    }
    if host.strip_suffix('/').unwrap_or(host).contains(['/', '@', '?', '#', '\\']) || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(bad.into());
    }
    let url = Url::parse(&format!("http://{host}")).map_err(|_| bad.to_string())?;
    if url.host().is_none() || url.port() == Some(0) {
        return Err(bad.into());
    }
    Ok(url)
}

pub fn set(mode: Mode) {
    *MODE.write().unwrap() = mode;
}

fn current() -> Mode {
    MODE.read().unwrap().clone()
}

fn local(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

#[cfg(windows)]
fn reg_dword(name: PCWSTR) -> Option<u32> {
    let mut value = 0u32;
    let mut len = size_of::<u32>() as u32;
    let rc = unsafe { RegGetValueW(HKEY_CURRENT_USER, INTERNET_SETTINGS, name, RRF_RT_REG_DWORD, None, Some((&raw mut value).cast()), Some(&mut len)) };
    (rc.0 == 0).then_some(value)
}

#[cfg(windows)]
fn reg_string(name: PCWSTR) -> Option<String> {
    let kinds = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
    let mut buf = [0u16; 512];
    let mut len = std::mem::size_of_val(&buf) as u32;
    let rc = unsafe { RegGetValueW(HKEY_CURRENT_USER, INTERNET_SETTINGS, name, kinds, None, Some(buf.as_mut_ptr().cast()), Some(&mut len)) };
    if rc.0 == 0 {
        return Some(String::from_utf16_lossy(&buf[..(len as usize / 2)]).trim_end_matches('\0').into());
    }
    if rc != ERROR_MORE_DATA {
        return None;
    }
    let mut wide = vec![0u16; (len as usize).div_ceil(2)];
    let rc = unsafe { RegGetValueW(HKEY_CURRENT_USER, INTERNET_SETTINGS, name, kinds, None, Some(wide.as_mut_ptr().cast()), Some(&mut len)) };
    (rc.0 == 0).then(|| String::from_utf16_lossy(&wide[..(len as usize / 2)]).trim_end_matches('\0').into())
}

/// The Windows system proxy as it is now, even if it was toggled after the program started.
#[cfg(windows)]
fn windows_system() -> Option<System> {
    if reg_dword(w!("ProxyEnable")).unwrap_or(0) == 0 {
        return None;
    }
    let server = reg_string(w!("ProxyServer"))?.trim().to_string();
    if server.is_empty() {
        return None;
    }
    let bypass = reg_string(w!("ProxyOverride")).unwrap_or_default();
    Some(System { server, bypass })
}

#[cfg(target_os = "macos")]
fn windows_system() -> Option<System> {
    let (server, bypass) = crate::macos::crypto_bridge::system_proxy()?;
    Some(System { server, bypass })
}

#[cfg(not(any(windows, target_os = "macos")))]
fn windows_system() -> Option<System> {
    None
}

fn normalized_scheme(scheme: &str) -> &str {
    match scheme.to_ascii_lowercase().as_str() {
        "https" | "wss" => "https",
        _ => "http",
    }
}

/// Pick the HTTP proxy for `scheme` from Windows `ProxyServer`, which is either a single address or semicolon-separated `scheme=address` pairs.
fn pick_server(server: &str, scheme: &str) -> Option<Url> {
    let want = normalized_scheme(scheme);
    let (mut matched, mut bare) = (None, None);
    for part in server.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        if let Some((k, v)) = part.split_once('=') {
            if k.trim().eq_ignore_ascii_case(want) {
                matched = parse_url(v).ok();
            }
        } else if bare.is_none() {
            bare = parse_url(part).ok();
        }
    }
    matched.or(bare)
}

/// Case-insensitive wildcard match where `*` matches any sequence of characters.
fn wildcard(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().map(|c| c.to_ascii_lowercase()).collect(), text.chars().map(|c| c.to_ascii_lowercase()).collect());
    let (mut pi, mut ti, mut star, mut mark) = (0, 0, None, 0);
    while ti < t.len() {
        if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            pi += 1;
            mark = ti;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Whether `host` matches any rule in Windows `ProxyOverride`.
fn bypassed(list: &str, scheme: &str, host: &str, port: Option<u16>) -> bool {
    let host = host.trim_matches(['[', ']']);
    let want_scheme = normalized_scheme(scheme);
    for rule in list.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        if rule.eq_ignore_ascii_case("<local>") {
            if !host.contains('.') && !host.contains(':') {
                return true;
            }
            continue;
        }
        let rest = match rule.split_once("://") {
            Some((rule_scheme, rest)) => {
                if normalized_scheme(rule_scheme) != want_scheme {
                    continue;
                }
                rest
            }
            None => rule,
        };
        let rest = rest.split('/').next().unwrap_or(rest);
        let (pattern, rule_port) = if let Some(after) = rest.strip_prefix('[') {
            match after.split_once(']') {
                Some((h, tail)) => (h, tail.strip_prefix(':').and_then(|p| p.parse::<u16>().ok())),
                None => (rest, None),
            }
        } else if rest.matches(':').count() == 1
            && let Some((h, p)) = rest.rsplit_once(':')
            && let Ok(p) = p.parse::<u16>()
        {
            (h, Some(p))
        } else {
            (rest, None)
        };
        if let Some(p) = rule_port
            && port != Some(p)
        {
            continue;
        }
        if wildcard(pattern, host) {
            return true;
        }
    }
    false
}

fn resolve_in(mode: &Mode, system: impl FnOnce() -> Option<System>, scheme: &str, host: &str, port: Option<u16>) -> Option<Url> {
    if local(host) {
        return None;
    }
    match mode {
        Mode::Direct => None,
        Mode::Fixed(url) => Some(url.clone()),
        Mode::System => {
            let sys = system()?;
            if bypassed(&sys.bypass, scheme, host, port) {
                return None;
            }
            pick_server(&sys.server, scheme)
        }
    }
}

fn resolve(scheme: &str, host: &str, port: Option<u16>) -> Option<Url> {
    resolve_in(&current(), windows_system, scheme, host, port)
}

pub fn client() -> ClientBuilder {
    client_with(current, windows_system)
}

#[cfg(target_os = "android")]
#[allow(deprecated)]
fn android_tls_config() -> rustls::ClientConfig {
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let _ = rustls::crypto::ring::default_provider().install_default();
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let mut cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("default TLS protocol versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    // Prefer HTTP/1.1 on Android to avoid HTTP/2 stream protocol resets observed over mobile VPN/TUN tunnels.
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    cfg
}

fn client_with(mode: impl Fn() -> Mode + Send + Sync + 'static, system: impl Fn() -> Option<System> + Send + Sync + 'static) -> ClientBuilder {
    // Proxy::custom disables reqwest's own env/system proxy discovery so Mode::Direct truly connects directly.
    let builder = Client::builder().proxy(Proxy::custom(move |url| {
        let host = url.host_str()?;
        resolve_in(&mode(), &system, url.scheme(), host, url.port_or_known_default())
    }));
    #[cfg(target_os = "android")]
    let builder = builder.tls_backend_preconfigured(android_tls_config());
    builder
}

pub async fn connect(req: Request) -> Result<(WebSocketStream<MaybeTlsStream<TcpStream>>, Response), Error> {
    let scheme = req.uri().scheme_str().unwrap_or("wss");
    let host = req.uri().host().ok_or_else(|| io::Error::other("缺少 WebSocket 主机名"))?;
    let port = req.uri().port_u16().unwrap_or(if scheme == "wss" { 443 } else { 80 });
    let proxy = resolve(scheme, host, Some(port));
    connect_via(req, proxy).await
}

async fn connect_via(req: Request, proxy: Option<Url>) -> Result<(WebSocketStream<MaybeTlsStream<TcpStream>>, Response), Error> {
    let Some(proxy) = proxy else { return connect_async(req).await };
    let host = req.uri().host().ok_or_else(|| io::Error::other("缺少 WebSocket 主机名"))?;
    if local(host) {
        return connect_async(req).await;
    }
    let port = req.uri().port_u16().unwrap_or(if req.uri().scheme_str() == Some("wss") { 443 } else { 80 });
    let socket = tunnel(&proxy, &format!("{host}:{port}")).await?;
    client_async_tls(req, socket).await
}

// Send only the target host:port to the proxy. TLS handshake and certificate verification happen end-to-end inside the tunnel.
async fn tunnel(proxy: &Url, target: &str) -> io::Result<TcpStream> {
    let host = proxy.host_str().unwrap().trim_matches(['[', ']']);
    let mut socket = TcpStream::connect((host, proxy.port().unwrap_or(80))).await?;
    socket.write_all(format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n").as_bytes()).await?;
    let mut header = Vec::new();
    while header.len() < 8192 {
        header.push(socket.read_u8().await?);
        if header.ends_with(b"\r\n\r\n") {
            let line = header.split(|&b| b == b'\n').next().unwrap();
            let mut fields = std::str::from_utf8(line).unwrap_or_default().split_ascii_whitespace();
            if matches!(fields.next(), Some("HTTP/1.0" | "HTTP/1.1"))
                && let Some(code) = fields.next().and_then(|s| s.parse::<u16>().ok())
            {
                return if (200..300).contains(&code) { Ok(socket) } else { Err(io::Error::other(format!("HTTP 代理拒绝连接 ({code})"))) };
            }
            break;
        }
    }
    Err(io::Error::new(ErrorKind::InvalidData, "HTTP 代理响应无效"))
}

#[cfg(test)]
pub fn resolve_for_test(scheme: &str, host: &str, port: Option<u16>) -> Option<Url> {
    resolve(scheme, host, port)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;

    #[test]
    fn only_an_http_address_without_credentials() {
        assert_eq!(parse("").unwrap(), Mode::System);
        assert_eq!(parse("   ").unwrap(), Mode::System);
        assert_eq!(parse("none").unwrap(), Mode::Direct);
        assert_eq!(parse(" NONE ").unwrap(), Mode::Direct);
        for address in ["127.0.0.1:7890", "http://127.0.0.1:7890", "http://localhost/", "http://[::1]:8080", "[::1]:8080"] {
            assert!(matches!(parse(address).unwrap(), Mode::Fixed(_)), "{address}");
        }
        for address in ["invalid", "http://", "socks5://localhost", "http://a:b@host", "http://host:0", "http://host:65536", "http://host/x", "http://host?q", "http://host#x"] {
            assert!(parse(address).is_err(), "{address}");
        }
        assert!(local("localhost") && local("127.0.0.2") && local("[::1]"));
        assert!(!local("localhost.example.com"));
    }

    #[test]
    fn windows_system_proxy_and_override_modes_are_resolved() {
        let sys = || Some(System {
            server: "http=127.0.0.1:7890;https=127.0.0.1:7891;socks=127.0.0.1:7892".into(),
            bypass: "localhost;127.*;*.local;api.deepseek.com;https://direct.example:8443;<local>".into(),
        });
        assert_eq!(resolve_in(&Mode::System, sys, "https", "api.openai.com", Some(443)).unwrap().as_str(), "http://127.0.0.1:7891/");
        assert_eq!(resolve_in(&Mode::System, sys, "wss", "api.openai.com", Some(443)).unwrap().as_str(), "http://127.0.0.1:7891/");
        assert_eq!(resolve_in(&Mode::System, sys, "http", "api.openai.com", Some(80)).unwrap().as_str(), "http://127.0.0.1:7890/");
        assert_eq!(resolve_in(&Mode::System, sys, "ws", "api.openai.com", Some(80)).unwrap().as_str(), "http://127.0.0.1:7890/");
        // bare ProxyServer applies to every scheme
        let bare = || Some(System { server: "127.0.0.1:7897".into(), bypass: String::new() });
        assert_eq!(resolve_in(&Mode::System, bare, "https", "api.openai.com", Some(443)).unwrap().as_str(), "http://127.0.0.1:7897/");
        // socks-only is ignored because only HTTP proxies are supported
        let socks = || Some(System { server: "socks=127.0.0.1:1080".into(), bypass: String::new() });
        assert_eq!(resolve_in(&Mode::System, socks, "https", "api.openai.com", Some(443)), None);
        // bypass rules and loopback
        for (scheme, host, port) in [
            ("https", "localhost", Some(443)),
            ("https", "127.0.0.1", Some(443)),
            ("https", "api.deepseek.com", Some(443)),
            ("https", "printer.local", Some(443)),
            ("https", "intranet", Some(443)),
            ("https", "direct.example", Some(8443)),
        ] {
            assert_eq!(resolve_in(&Mode::System, sys, scheme, host, port), None, "{scheme}://{host}:{port:?}");
        }
        assert!(resolve_in(&Mode::System, sys, "https", "direct.example", Some(443)).is_some());
        assert!(resolve_in(&Mode::System, sys, "http", "direct.example", Some(8443)).is_some());
        // explicit proxy overrides Windows system proxy; direct turns proxying off completely
        let fixed = parse("127.0.0.1:9000").unwrap();
        assert_eq!(resolve_in(&fixed, sys, "https", "api.deepseek.com", Some(443)).unwrap().as_str(), "http://127.0.0.1:9000/");
        assert_eq!(resolve_in(&fixed, sys, "https", "127.0.0.1", Some(443)), None);
        assert_eq!(resolve_in(&Mode::Direct, sys, "https", "api.openai.com", Some(443)), None);
    }

    async fn receive(listener: TcpListener, starts: &str, reply: &str) -> TcpStream {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            header.push(socket.read_u8().await.unwrap());
        }
        let header = String::from_utf8(header).unwrap();
        assert!(header.starts_with(starts), "{header}");
        assert!(!header.to_lowercase().contains("authorization"));
        socket.write_all(reply.as_bytes()).await.unwrap();
        socket
    }

    #[tokio::test]
    async fn http_and_websocket_go_through_the_proxy() {
        let run = async {
            // Fixed mode routes HTTP through the configured proxy
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let proxy = parse_url(&format!("http://{addr}")).unwrap();
            let serve = receive(listener, "GET http://example.invalid/models HTTP/1.1", "HTTP/1.1 204 No Content\r\n\r\n");
            let ask = client_with(move || Mode::Fixed(proxy.clone()), || None).build().unwrap().get("http://example.invalid/models").send();
            let (_, response) = tokio::join!(serve, ask);
            assert_eq!(response.unwrap().status(), 204);

            // System mode follows the Windows system proxy
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let sys_addr = listener.local_addr().unwrap().to_string();
            let serve = receive(listener, "GET http://example.invalid/models HTTP/1.1", "HTTP/1.1 204 No Content\r\n\r\n");
            let ask = client_with(|| Mode::System, move || Some(System { server: sys_addr.clone(), bypass: String::new() }))
                .build()
                .unwrap()
                .get("http://example.invalid/models")
                .send();
            let (_, response) = tokio::join!(serve, ask);
            assert_eq!(response.unwrap().status(), 204);

            for code in [200, 407] {
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let proxy = Some(parse_url(&format!("http://{}", listener.local_addr().unwrap())).unwrap());
                let serve = async {
                    let reply = format!("HTTP/1.1 {code} Test\r\n\r\n");
                    let socket = receive(listener, "CONNECT example.invalid:8080 HTTP/1.1", &reply).await;
                    if code == 200 {
                        tokio_tungstenite::accept_async(socket).await.unwrap();
                    }
                };
                let mut req = "ws://example.invalid:8080/live".into_client_request().unwrap();
                req.headers_mut().insert("authorization", "Bearer test".parse().unwrap());
                let (_, result) = tokio::join!(serve, connect_via(req, proxy));
                if code == 200 {
                    result.unwrap();
                } else {
                    assert!(result.unwrap_err().to_string().contains("407"));
                }
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), run).await.unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_system_proxy_reads_and_parses_cleanly() {
        let live = windows_system();
        if let Some(sys) = &live {
            assert!(!sys.server.is_empty());
        }
        // Verify resolver handles macOS SCDynamicStoreCopyProxies-style entries
        let sys = || Some(System {
            server: "http=127.0.0.1:12450;https=127.0.0.1:12450".into(),
            bypass: "*.local;169.254/16;<local>".into(),
        });
        assert_eq!(resolve_in(&Mode::System, sys, "https", "api.deepseek.com", Some(443)).unwrap().as_str(), "http://127.0.0.1:12450/");
        assert_eq!(resolve_in(&Mode::System, sys, "https", "127.0.0.1", Some(1234)), None);
        assert_eq!(resolve_in(&Mode::System, sys, "https", "printer.local", Some(443)), None);
        assert_eq!(resolve_in(&Mode::System, sys, "https", "intranet", Some(443)), None);
    }
}
