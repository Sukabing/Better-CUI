//! REST 和实时预览共用一个后端地址。允许反向代理前缀，禁止携带登录信息、
//! 令牌或重定向，避免把工作流、媒体或任务 ID 发往另一个地址。
use anyhow::{Context, Result, ensure};
use native_tls::TlsConnector;
use std::{
    net::TcpStream,
    time::{Duration, Instant},
};
use tungstenite::{WebSocket, stream::MaybeTlsStream};
use ureq::{
    Agent, Body, SendBody,
    http::{Request, Response},
    middleware::MiddlewareNext,
    tls::{RootCerts, TlsConfig, TlsProvider},
};
use url::Url;

pub(crate) fn server_base(input: &str) -> Result<String> {
    let input = input.trim();
    let invalid = "请输入 http:// 或 https:// 开头的后端地址";
    let (scheme, rest) = input.split_once("://").context(invalid)?;
    let authority = rest.split('/').next().unwrap_or_default();
    ensure!(
        (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
            && !authority.is_empty()
            && !input.contains('\\')
            && !input.chars().any(char::is_control),
        "{invalid}"
    );
    let url = Url::parse(input).context(invalid)?;
    ensure!(url.host().is_some() && url.port() != Some(0), "{invalid}");
    ensure!(
        !authority.contains('@')
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "后端地址不能包含登录信息、查询参数或片段"
    );
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

// max_redirects(0) 会把 3xx 响应交给调用方，不能把其中的 JSON 当作成功回执。
fn reject_redirect(
    request: Request<SendBody>,
    next: MiddlewareNext,
) -> Result<Response<Body>, ureq::Error> {
    let response = next.handle(request)?;
    if response.status().is_redirection() {
        return Err(ureq::Error::StatusCode(response.status().as_u16()));
    }
    Ok(response)
}

pub(crate) fn http_with_timeout(timeout: Duration) -> Agent {
    agent(timeout, RootCerts::PlatformVerifier)
}

fn agent(timeout: Duration, roots: RootCerts) -> Agent {
    Agent::config_builder()
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(roots)
                .build(),
        )
        .timeout_global(Some(timeout))
        .proxy(None)
        .max_redirects(0)
        .middleware(reject_redirect)
        .build()
        .into()
}

pub(crate) fn http() -> Agent {
    http_with_timeout(Duration::from_secs(30))
}

fn progress_url(base: &str, client: &str) -> Result<Url> {
    let mut url = Url::parse(&format!("{}/ws", server_base(base)?))?;
    let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    url.set_scheme(scheme)
        .map_err(|_| anyhow::anyhow!("无效 WebSocket 地址"))?;
    url.query_pairs_mut().append_pair("clientId", client);
    Ok(url)
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

pub(super) fn progress_socket(base: &str, client: &str) -> Result<Socket> {
    let url = progress_url(base, client)?;
    connect(&url, TlsConnector::new)
}

// 先给 TCP、TLS 和升级握手设超时。直接升级已连接的流，不自动跟随重定向。
fn connect(
    url: &Url,
    tls: impl FnOnce() -> Result<TlsConnector, native_tls::Error>,
) -> Result<Socket> {
    let timeout = Duration::from_secs(5);
    let addresses = url.socket_addrs(|| None)?;
    let start = Instant::now();
    let tcp = addresses
        .iter()
        .find_map(|addr| {
            TcpStream::connect_timeout(addr, timeout.checked_sub(start.elapsed())?).ok()
        })
        .context("无法连接实时预览")?;
    tcp.set_nodelay(true)?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.set_write_timeout(Some(timeout))?;
    let stream = if url.scheme() == "wss" {
        // 证书中的 IPv6 地址不带 URL 的方括号。
        let host = url
            .host_str()
            .context("缺少后端主机名")?
            .trim_matches(['[', ']']);
        MaybeTlsStream::NativeTls(tls()?.connect(host, tcp)?)
    } else {
        MaybeTlsStream::Plain(tcp)
    };
    let (socket, _) = tungstenite::client(url.as_str(), stream)?;
    // 即使后端长时间不推送消息，也要定期回到 /history 和 /queue 轮询。
    let tcp = match socket.get_ref() {
        MaybeTlsStream::Plain(tcp) => tcp,
        MaybeTlsStream::NativeTls(stream) => stream.get_ref(),
        _ => anyhow::bail!("不支持的实时预览连接"),
    };
    tcp.set_read_timeout(Some(Duration::from_millis(400)))?;
    Ok(socket)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    #[test]
    fn server_and_progress_use_the_same_origin_and_prefix() -> Result<()> {
        assert_eq!(
            server_base(" HTTP://LOCALHOST:8188/ ")?,
            "http://localhost:8188"
        );
        assert_eq!(
            progress_url("http://127.0.0.1:8188", "a+b&c")?.as_str(),
            "ws://127.0.0.1:8188/ws?clientId=a%2Bb%26c"
        );
        assert_eq!(
            progress_url("https://[::1]:8443/nodes/a%20b///", "run")?.as_str(),
            "wss://[::1]:8443/nodes/a%20b/ws?clientId=run"
        );
        assert_eq!(
            progress_url("https://example.org:443/proxy", "run")?.as_str(),
            "wss://example.org/proxy/ws?clientId=run"
        );
        for input in [
            "",
            "https://",
            "https:///example.org",
            "file:///tmp/workflow",
            "wss://example.org/ws",
            "https://@example.org",
            "http://name:pass@example.org",
            "https://example.org/a?token=123",
            "https://example.org/#x",
            "https://host\\other",
            "http://host:0",
            "https://ho\nst",
            "http://[::1",
        ] {
            assert!(!crate::valid_server(input), "{input}");
            assert!(progress_url(input, "client").is_err());
        }
        let agent = http();
        let tls = agent.config().tls_config();
        assert_eq!(tls.provider(), TlsProvider::NativeTls);
        assert!(matches!(tls.root_certs(), RootCerts::PlatformVerifier));
        assert!(!tls.disable_verification());
        Ok(())
    }

    fn read_head(stream: &mut impl std::io::Read) -> Result<String> {
        let mut lines = BufReader::new(stream).lines();
        let request = lines.next().context("missing request")??;
        for line in lines {
            if line?.is_empty() {
                break;
            }
        }
        Ok(request)
    }

    #[test]
    fn neither_channel_follows_redirects_or_uses_a_redirect_body() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let sentinel = TcpListener::bind("127.0.0.1:0")?;
        let target = sentinel.local_addr()?;
        let base = format!("http://{}/prefix", listener.local_addr()?);
        let worker = thread::spawn(move || -> Result<()> {
            for (scheme, path) in [("http", "object_info"), ("ws", "ws?clientId=abc")] {
                let (mut tcp, _) = listener.accept()?;
                tcp.set_read_timeout(Some(Duration::from_secs(3)))?;
                assert_eq!(read_head(&mut tcp)?, format!("GET /prefix/{path} HTTP/1.1"));
                write!(
                    tcp,
                    "HTTP/1.1 307 Redirect\r\nLocation: {scheme}://{target}/other\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
                )?;
            }
            Ok(())
        });
        assert!(crate::backend::catalog(&base).is_err());
        assert!(progress_socket(&base, "abc").is_err());
        worker.join().unwrap()?;
        sentinel.set_nonblocking(true)?;
        assert_eq!(
            sentinel.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        Ok(())
    }

    #[test]
    fn idle_websocket_does_not_block_history_polling() -> Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let base = format!("http://{}", listener.local_addr()?);
        let worker = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tungstenite::accept(tcp).unwrap()
        });
        let socket = progress_socket(&base, "abc")?;
        let _server = worker.join().unwrap();
        let MaybeTlsStream::Plain(tcp) = socket.get_ref() else {
            panic!()
        };
        assert_eq!(tcp.read_timeout()?, Some(Duration::from_millis(400)));
        Ok(())
    }

    #[test]
    #[ignore = "run scripts/test-https.ps1 to create an ephemeral localhost certificate"]
    fn loopback_tls() -> Result<()> {
        use native_tls::{Certificate, Identity, TlsAcceptor};
        let dir = std::path::PathBuf::from(std::env::var("BETTER_CUI_TEST_TLS")?);
        let root = std::fs::read(dir.join("root.der"))?;
        let identity = Identity::from_pkcs12(&std::fs::read(dir.join("server.pfx"))?, "test")?;
        let acceptor = TlsAcceptor::new(identity)?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let base = format!("https://{}/proxy", listener.local_addr()?);
        let worker = thread::spawn(move || -> Result<()> {
            // 两次默认信任库拒绝临时证书，之后仅测试客户端信任本轮根证书。
            for index in 0..4 {
                let (tcp, _) = listener.accept()?;
                tcp.set_read_timeout(Some(Duration::from_secs(5)))?;
                let stream = acceptor.accept(tcp);
                if index < 2 {
                    continue;
                }
                let mut stream = stream?;
                if index == 2 {
                    assert_eq!(read_head(&mut stream)?, "GET /proxy/object_info HTTP/1.1");
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
                    )?;
                } else {
                    let mut socket = tungstenite::accept(stream)?;
                    socket.send(tungstenite::Message::text("progress"))?;
                }
            }
            Ok(())
        });
        assert!(crate::backend::catalog(&base).is_err());
        assert!(progress_socket(&base, "test").is_err());
        let roots =
            RootCerts::new_with_certs(&[ureq::tls::Certificate::from_der(&root).to_owned()]);
        let http = agent(Duration::from_secs(5), roots);
        let catalog = crate::backend::get(&http, &format!("{base}/object_info"))?;
        assert!(catalog.is_object());
        let mut socket = connect(&progress_url(&base, "test")?, || {
            TlsConnector::builder()
                .add_root_certificate(Certificate::from_der(&root)?)
                .build()
        })?;
        assert_eq!(socket.read()?.into_text()?, "progress");
        let MaybeTlsStream::NativeTls(stream) = socket.get_ref() else {
            panic!()
        };
        assert_eq!(
            stream.get_ref().read_timeout()?,
            Some(Duration::from_millis(400))
        );
        worker.join().unwrap()?;
        Ok(())
    }
}
