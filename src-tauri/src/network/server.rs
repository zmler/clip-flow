use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

use super::connection::{handle_connection, Direction};
use super::NetworkManager;
use crate::security::peer_fingerprint;

/// 监听 0.0.0.0:<tcp_port>，接受 TLS 入站连接
pub fn spawn(manager: Arc<NetworkManager>) {
    let port = manager.local().tcp_port;
    let acceptor = manager.security().acceptor();
    tauri::async_runtime::spawn(async move {
        let listener = match TcpListener::bind(("0.0.0.0", port)).await {
            Ok(listener) => listener,
            Err(err) => {
                tracing::error!(port, error = %err, "TCP 端口监听失败，仍可使用出站手动连接");
                return;
            }
        };
        tracing::info!(port, "TCP 服务已监听 0.0.0.0（TLS 双向认证）");

        loop {
            match listener.accept().await {
                Ok((stream, addr)) => {
                    let manager = manager.clone();
                    let acceptor = acceptor.clone();
                    tauri::async_runtime::spawn(async move {
                        accept_tls(manager, acceptor, stream, addr).await;
                    });
                }
                Err(err) => tracing::warn!(error = %err, "接受入站连接失败"),
            }
        }
    });
}

async fn accept_tls(
    manager: Arc<NetworkManager>,
    acceptor: TlsAcceptor,
    stream: TcpStream,
    addr: SocketAddr,
) {
    if let Err(err) = stream.set_nodelay(true) {
        tracing::warn!(error = %err, "设置 TCP_NODELAY 失败");
    }

    let tls = match tokio::time::timeout(Duration::from_secs(10), acceptor.accept(stream)).await {
        Ok(Ok(tls)) => tls,
        Ok(Err(err)) => {
            tracing::warn!(remote = %addr, error = %err, "TLS 握手失败");
            return;
        }
        Err(_) => {
            tracing::warn!(remote = %addr, "TLS 握手超时");
            return;
        }
    };

    let Some(fingerprint) = peer_fingerprint(tls.get_ref().1.peer_certificates()) else {
        tracing::warn!(remote = %addr, "对端未提供证书，关闭连接");
        return;
    };

    handle_connection(manager, tls, addr, Direction::Inbound, fingerprint).await;
}
