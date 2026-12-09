use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::net::UdpSocket;

use super::protocol::{PROTOCOL_NAME, PROTOCOL_VERSION};
use super::{broadcast_targets, NetworkManager};

const ANNOUNCE_INTERVAL: Duration = Duration::from_secs(3);

#[derive(Debug, Serialize, Deserialize)]
struct DiscoveryAnnounce {
    protocol: String,
    version: u32,
    kind: String,
    device_id: String,
    device_name: String,
    tcp_port: u16,
    udp_port: u16,
}

/// 启动 UDP 广播发现；失败只记录日志，不影响手动 IP 连接
pub fn spawn(manager: Arc<NetworkManager>) {
    let port = manager.local().udp_port;
    tauri::async_runtime::spawn(async move {
        let socket = match UdpSocket::bind(("0.0.0.0", port)).await {
            Ok(socket) => Arc::new(socket),
            Err(err) => {
                tracing::error!(port, error = %err, "UDP 发现端口监听失败，仍可手动连接");
                return;
            }
        };
        if let Err(err) = socket.set_broadcast(true) {
            tracing::warn!(error = %err, "开启 UDP 广播失败");
        }
        tracing::info!(port, "UDP 发现服务已启动");

        let recv_socket = socket.clone();
        let recv_manager = manager.clone();
        tauri::async_runtime::spawn(async move {
            recv_loop(recv_socket, recv_manager).await;
        });

        let mut ticker = tokio::time::interval(ANNOUNCE_INTERVAL);
        loop {
            ticker.tick().await;
            let announce = DiscoveryAnnounce {
                protocol: PROTOCOL_NAME.to_string(),
                version: PROTOCOL_VERSION,
                kind: "announce".to_string(),
                device_id: manager.local().device_id.clone(),
                device_name: manager.local().device_name.clone(),
                tcp_port: manager.local().tcp_port,
                udp_port: manager.local().udp_port,
            };
            let bytes = match serde_json::to_vec(&announce) {
                Ok(bytes) => bytes,
                Err(_) => continue,
            };
            for target in broadcast_targets() {
                if let Err(err) = socket.send_to(&bytes, (target, port)).await {
                    tracing::debug!(target = %target, error = %err, "发现广播发送失败");
                }
            }
        }
    });
}

async fn recv_loop(socket: Arc<UdpSocket>, manager: Arc<NetworkManager>) {
    let mut buf = vec![0u8; 4096];
    loop {
        let (len, from) = match socket.recv_from(&mut buf).await {
            Ok(value) => value,
            Err(err) => {
                tracing::warn!(error = %err, "UDP 接收失败");
                continue;
            }
        };

        let announce: DiscoveryAnnounce = match serde_json::from_slice(&buf[..len]) {
            Ok(announce) => announce,
            Err(_) => continue,
        };
        if announce.protocol != PROTOCOL_NAME
            || announce.version != PROTOCOL_VERSION
            || announce.kind != "announce"
        {
            continue;
        }
        if announce.device_id == manager.local().device_id {
            continue;
        }

        let changed = manager
            .note_discovered(
                announce.device_id,
                announce.device_name,
                from.ip().to_string(),
                announce.tcp_port,
            )
            .await;
        if changed {
            manager.emit_devices().await;
        }
    }
}
