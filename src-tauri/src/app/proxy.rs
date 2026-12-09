use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

const PROXY_VARS: [&str; 6] = [
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "ALL_PROXY",
    "all_proxy",
];

/// 若环境中配置了不可用的代理，清除代理变量，避免系统更新等功能被失效代理阻断。
/// 仅在代理端口无法建立 TCP 连接时回退为直连；可用代理保持原样。
pub fn use_direct_if_proxy_unreachable() {
    let Some(raw) = first_proxy() else {
        return;
    };
    let Some((host, port)) = parse_proxy(&raw) else {
        return;
    };
    if proxy_reachable(&host, port) {
        return;
    }
    for key in PROXY_VARS {
        std::env::remove_var(key);
    }
    tracing::warn!(proxy = %raw, "配置的代理不可用，已自动改为直连");
}

fn first_proxy() -> Option<String> {
    PROXY_VARS.iter().find_map(|key| {
        std::env::var(key)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    })
}

fn parse_proxy(raw: &str) -> Option<(String, u16)> {
    let without_scheme = raw.split_once("://").map(|(_, rest)| rest).unwrap_or(raw);
    let authority = without_scheme.split('/').next().unwrap_or(without_scheme);
    let host_port = authority.rsplit_once('@').map(|(_, rest)| rest).unwrap_or(authority);
    let (host, port) = host_port.rsplit_once(':')?;
    let port: u16 = port.parse().ok()?;
    let host = host.trim_matches(|ch| ch == '[' || ch == ']');
    if host.is_empty() {
        return None;
    }
    Some((host.to_string(), port))
}

fn proxy_reachable(host: &str, port: u16) -> bool {
    let Ok(addrs) = (host, port).to_socket_addrs() else {
        return false;
    };
    addrs.into_iter().any(|addr| {
        TcpStream::connect_timeout(&addr, Duration::from_millis(300)).is_ok()
    })
}
