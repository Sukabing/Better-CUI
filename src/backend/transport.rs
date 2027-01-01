//! 后端 HTTP 和 WebSocket 使用同一份进程级信任配置。不要向系统安装证书，
//! 也不要在握手失败后改发到明文地址。节点目录、上传和预览走同一客户端工厂。
use anyhow::{Context, Result, ensure};
use std::{
    io::Read,
    net::{TcpStream, ToSocketAddrs},
    sync::OnceLock,
    time::{Duration, Instant},
};
use tungstenite::{Connector, WebSocket, stream::MaybeTlsStream};
use ureq::tls::{Certificate, RootCerts, TlsConfig, TlsProvider};

/// 用户显式提供的 CA 替代当前进程的默认根证书集，所有后端请求保持相同策略。
/// 启动后不重新读取文件，避免一次任务的命令和进度连接在运行中切换信任来源。
static ROOT: OnceLock<Vec<u8>> = OnceLock::new();

pub(crate) fn configure() -> Result<()> {
    let Some(path) = std::env::var_os("BETTER_CUI_CA_CERT") else {
        return Ok(());
    };
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .context("无法打开 BETTER_CUI_CA_CERT 指定的 CA 证书")?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        !bytes.is_empty() && bytes.len() <= 1024 * 1024,
        "CA 证书为空或超过 1 MiB"
    );
    native_tls::Certificate::from_der(&bytes)
        .context("BETTER_CUI_CA_CERT 需要 DER 格式 CA 证书")?;
    ensure!(ROOT.set(bytes).is_ok(), "重复配置 CA 证书");
    Ok(())
}

/// 代理和重定向都不从环境推断。即使网关返回 307，也不应把包含输入图片、
/// 账号或工作流的请求重发到另一主机或另一个协议。
pub(crate) fn agent(timeout: Duration) -> ureq::Agent {
    let roots = match ROOT.get() {
        None => RootCerts::PlatformVerifier,
        Some(der) => RootCerts::new_with_certs(&[Certificate::from_der(der)]),
    };
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(roots)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(timeout))
        .max_redirects(0)
        .proxy(None)
        .build()
        .into()
}

/// ComfyUI 可以挂载在反向代理子目录。不能用 join("/ws")，会丢掉路径前缀。
fn endpoint(base: &str, client: &str) -> Result<url::Url> {
    ensure!(crate::valid_server(base), "后端地址无效");
    let mut url = url::Url::parse(base)?;
    let scheme = if url.scheme() == "https" { "wss" } else { "ws" };
    url.set_scheme(scheme)
        .map_err(|_| anyhow::anyhow!("无法构造进度连接"))?;
    url.path_segments_mut()
        .map_err(|_| anyhow::anyhow!("后端地址无效"))?
        .pop_if_empty()
        .push("ws");
    url.query_pairs_mut().append_pair("clientId", client);
    Ok(url)
}

/// 单次握手，拒绝 WS 重定向。进度连接失败时调用方继续使用原地址的历史查询。
/// 握手的超时与运行时短轮询分开设置，包含 TLS 的底层 TCP 也要能及时返回。
pub(super) fn progress(base: &str, client: &str) -> Result<WebSocket<MaybeTlsStream<TcpStream>>> {
    let url = endpoint(base, client)?;
    let host = url
        .host_str()
        .context("进度地址缺少主机")?
        .trim_matches(['[', ']']);
    let port = url.port_or_known_default().context("进度地址缺少端口")?;
    let addresses = (host, port).to_socket_addrs()?;
    let timeout = Duration::from_secs(5);
    let start = Instant::now();
    let stream = addresses
        .into_iter()
        .find_map(|addr| {
            TcpStream::connect_timeout(&addr, timeout.checked_sub(start.elapsed())?).ok()
        })
        .context("进度连接失败")?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let connector = if url.scheme() == "wss" {
        let mut builder = native_tls::TlsConnector::builder();
        if let Some(ca) = ROOT.get() {
            builder
                .disable_built_in_roots(true)
                .add_root_certificate(native_tls::Certificate::from_der(ca)?);
        }
        Connector::NativeTls(builder.build()?)
    } else {
        Connector::Plain
    };
    let (mut socket, _) =
        tungstenite::client_tls_with_config(url.as_str(), stream, None, Some(connector))
            .map_err(|e| anyhow::anyhow!("进度握手失败 · {e}"))?;
    let tcp = match socket.get_mut() {
        MaybeTlsStream::Plain(tcp) => tcp,
        MaybeTlsStream::NativeTls(tls) => tls.get_mut(),
        _ => anyhow::bail!("未知进度连接类型"),
    };
    tcp.set_read_timeout(Some(Duration::from_millis(400)))?;
    Ok(socket)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_keeps_prefix_and_scheme() -> Result<()> {
        for (base, want) in [
            (
                "https://localhost:8443/comfy/",
                "wss://localhost:8443/comfy/ws",
            ),
            ("https://example.org/a%20b", "wss://example.org/a%20b/ws"),
            ("http://[::1]:8188", "ws://[::1]:8188/ws"),
            ("http://localhost", "ws://localhost/ws"),
        ] {
            assert_eq!(
                endpoint(base, "id%+&")?.as_str(),
                format!("{want}?clientId=id%25%2B%26")
            );
        }
        Ok(())
    }

    #[test]
    fn invalid_servers_never_form_a_socket() {
        for base in [
            "ws://localhost",
            "https://name@host",
            "http://host#id",
            "https://host/?token=x",
            "https:///bad",
            "http://x\\other",
            "https://x\n/path",
            "https://",
            "https://@x",
            "https://x:0",
        ] {
            assert!(!crate::valid_server(base), "{base:?}");
            assert!(endpoint(base, "id").is_err());
        }
    }
}
