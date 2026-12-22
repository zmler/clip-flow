use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::{mpsc, RwLock};
use uuid::Uuid;

use crate::device::{self, DeviceInfo, DeviceRecord, DeviceView, TrustedDevice};
use crate::security::{peer_fingerprint, short_code, SecurityContext};
use crate::sharing::Sharing;
use crate::storage::AppConfig;
use crate::sync::ClipSync;

use connection::Direction;
use protocol::{encode_frame, FrameHeader, HelloPayload};

pub mod connection;
pub mod discovery;
pub mod framing;
pub mod protocol;
pub mod server;

pub const EVENT_DEVICES: &str = "device-list-updated";
pub const EVENT_PAIRED: &str = "pairing-updated";
pub const EVENT_TEST_MESSAGE: &str = "test-message";

/// 发现来源的设备超过该时长未再收到广播，视为离线
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(15);
/// 离线且无连接的设备在该时长后从列表移除
const DISCOVERY_FORGET: Duration = Duration::from_secs(120);

#[derive(Debug, Clone)]
pub struct LocalIdentity {
    pub device_id: String,
    pub device_name: String,
    pub tcp_port: u16,
    pub udp_port: u16,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetInterfaceView {
    pub name: String,
    pub ip: String,
    pub netmask: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalInfoView {
    pub device_id: String,
    pub device_name: String,
    pub tcp_port: u16,
    pub udp_port: u16,
    pub fingerprint: String,
    pub short_code: String,
    pub interfaces: Vec<NetInterfaceView>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestMessageEvent {
    pub device_id: String,
    pub device_name: String,
    pub text: String,
    pub timestamp: i64,
}

/// 配对确认结果，由连接任务与前端命令共享
#[derive(Debug, Clone, Copy)]
pub enum PairDecision {
    Accept,
    Reject,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustCheck {
    Trusted,
    Untrusted,
    /// 设备已配对但证书指纹不一致，视为身份异常
    Mismatch,
}

/// 待用户确认的配对请求（保留与连接任务的决策通道）
pub struct PendingPairing {
    pub info: DeviceInfo,
    pub remote_addr: SocketAddr,
    pub direction: Direction,
    pub conn_id: Uuid,
    pub fingerprint: String,
    pub decision_tx: mpsc::UnboundedSender<PairDecision>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingPairingView {
    pub device_id: String,
    pub device_name: String,
    pub ip: String,
    pub tcp_port: u16,
    pub fingerprint: String,
    pub short_code: String,
    pub role: String,
    pub created_at: i64,
}

/// 控制消息队列容量：心跳、配对、剪贴板等小消息
pub const CONTROL_QUEUE: usize = 16;
/// 文件块队列容量：8 × 256 KiB ≈ 2 MiB 在途数据，形成发送背压
pub const DATA_QUEUE: usize = 8;

struct PeerHandle {
    conn_id: Uuid,
    control: mpsc::Sender<Vec<u8>>,
    data: mpsc::Sender<Vec<u8>>,
}

pub struct NetworkManager {
    app: AppHandle,
    local: LocalIdentity,
    security: Arc<SecurityContext>,
    clip_sync: Arc<ClipSync>,
    sharing: Arc<Sharing>,
    trust_path: PathBuf,
    peers: RwLock<HashMap<String, PeerHandle>>,
    devices: RwLock<HashMap<String, DeviceRecord>>,
    trusted: RwLock<HashMap<String, TrustedDevice>>,
    pending: RwLock<HashMap<String, PendingPairing>>,
}

impl NetworkManager {
    pub fn new(
        app: AppHandle,
        config: AppConfig,
        security: Arc<SecurityContext>,
        clip_sync: Arc<ClipSync>,
        sharing: Arc<Sharing>,
        trust_path: PathBuf,
    ) -> Self {
        let trusted_list = device::load_trusted(&trust_path);
        let mut devices = HashMap::new();
        for trusted in &trusted_list {
            let mut record = DeviceRecord::new(trusted.device_name.clone());
            record.alias = trusted.alias.clone();
            record.ip = trusted.last_ip.clone();
            record.tcp_port = trusted.last_port;
            record.trusted = true;
            record.source = "paired".to_string();
            devices.insert(trusted.device_id.clone(), record);
        }
        let trusted = trusted_list
            .into_iter()
            .map(|item| (item.device_id.clone(), item))
            .collect();

        Self {
            app,
            local: LocalIdentity {
                device_id: config.device_id,
                device_name: config.device_name,
                tcp_port: config.tcp_port,
                udp_port: config.udp_port,
            },
            security,
            clip_sync,
            sharing,
            trust_path,
            peers: RwLock::new(HashMap::new()),
            devices: RwLock::new(devices),
            trusted: RwLock::new(trusted),
            pending: RwLock::new(HashMap::new()),
        }
    }

    pub fn local(&self) -> &LocalIdentity {
        &self.local
    }

    pub fn security(&self) -> &Arc<SecurityContext> {
        &self.security
    }

    pub fn clip_sync(&self) -> &Arc<ClipSync> {
        &self.clip_sync
    }

    pub fn sharing(&self) -> &Arc<Sharing> {
        &self.sharing
    }

    pub fn local_info(&self) -> LocalInfoView {
        LocalInfoView {
            device_id: self.local.device_id.clone(),
            device_name: self.local.device_name.clone(),
            tcp_port: self.local.tcp_port,
            udp_port: self.local.udp_port,
            fingerprint: self.security.fingerprint.clone(),
            short_code: short_code(&self.security.fingerprint),
            interfaces: net_interfaces(),
        }
    }

    pub fn hello_payload(&self) -> HelloPayload {
        HelloPayload {
            device_id: self.local.device_id.clone(),
            device_name: self.local.device_name.clone(),
            tcp_port: self.local.tcp_port,
        }
    }

    /// 构造一帧完整字节（头部 + JSON 载荷）
    pub fn build_frame<T: Serialize>(&self, message_type: &str, payload: &T) -> Vec<u8> {
        let header = FrameHeader::new(&self.local.device_id, message_type);
        let payload_bytes = serde_json::to_vec(payload).unwrap_or_default();
        encode_frame(&header, &payload_bytes)
    }

    /// 构造无载荷帧（心跳、配对控制等）
    pub fn empty_frame(&self, message_type: &str) -> Vec<u8> {
        let header = FrameHeader::new(&self.local.device_id, message_type);
        encode_frame(&header, &[])
    }

    pub async fn send_raw(&self, device_id: &str, bytes: Vec<u8>) -> Result<(), String> {
        let sender = {
            let peers = self.peers.read().await;
            peers.get(device_id).map(|peer| peer.control.clone())
        }
        .ok_or_else(|| "设备未连接".to_string())?;
        sender
            .send(bytes)
            .await
            .map_err(|_| "发送失败：连接已关闭".to_string())
    }

    /// 控制消息非阻塞发送：队列满时丢弃，避免慢设备拖慢其它设备
    pub async fn try_send_raw(&self, device_id: &str, bytes: Vec<u8>) {
        let sender = {
            let peers = self.peers.read().await;
            peers.get(device_id).map(|peer| peer.control.clone())
        };
        if let Some(sender) = sender {
            if sender.try_send(bytes).is_err() {
                tracing::debug!(device_id = %device_id, "控制队列已满，丢弃消息");
            }
        }
    }

    /// 作为文件块同一有序通道发送的消息（如传输完成），避免被小消息插队
    pub async fn send_json_ordered<T: Serialize>(
        &self,
        device_id: &str,
        message_type: &str,
        payload: &T,
    ) -> Result<(), String> {
        let bytes = self.build_frame(message_type, payload);
        let sender = {
            let peers = self.peers.read().await;
            peers.get(device_id).map(|peer| peer.data.clone())
        }
        .ok_or_else(|| "设备未连接".to_string())?;
        sender
            .send(bytes)
            .await
            .map_err(|_| "发送失败：连接已关闭".to_string())
    }

    pub async fn send_json<T: Serialize>(
        &self,
        device_id: &str,
        message_type: &str,
        payload: &T,
    ) -> Result<(), String> {
        let bytes = self.build_frame(message_type, payload);
        self.send_raw(device_id, bytes).await
    }

    pub async fn peer_ids(&self) -> Vec<String> {
        self.peers.read().await.keys().cloned().collect()
    }

    /// 向所有已配对在线设备广播一条二进制载荷消息（控制队列满时丢弃）
    pub async fn broadcast_raw(&self, message_type: &str, payload: Vec<u8>) {
        let header = FrameHeader::new(&self.local.device_id, message_type);
        let bytes = encode_frame(&header, &payload);
        let senders: Vec<mpsc::Sender<Vec<u8>>> = {
            let peers = self.peers.read().await;
            peers.values().map(|peer| peer.control.clone()).collect()
        };
        if senders.is_empty() {
            tracing::debug!(message_type, "没有在线设备，消息未发送");
            return;
        }
        for sender in senders {
            if sender.try_send(bytes.clone()).is_err() {
                tracing::debug!(message_type, "控制队列已满，丢弃广播");
            }
        }
    }

    /// 向指定已配对设备发送一条文件块消息（有界队列形成背压）
    pub async fn send_binary(
        &self,
        device_id: &str,
        message_type: &str,
        payload: Vec<u8>,
    ) -> Result<(), String> {
        let header = FrameHeader::new(&self.local.device_id, message_type);
        let bytes = encode_frame(&header, &payload);
        let sender = {
            let peers = self.peers.read().await;
            peers.get(device_id).map(|peer| peer.data.clone())
        }
        .ok_or_else(|| "设备未连接".to_string())?;
        sender
            .send(bytes)
            .await
            .map_err(|_| "发送失败：连接已关闭".to_string())
    }

    /// 向所有已配对在线设备广播一条消息（控制队列满时丢弃）
    pub async fn broadcast_json<T: Serialize>(&self, message_type: &str, payload: &T) {
        let bytes = self.build_frame(message_type, payload);
        let senders: Vec<mpsc::Sender<Vec<u8>>> = {
            let peers = self.peers.read().await;
            peers.values().map(|peer| peer.control.clone()).collect()
        };
        if senders.is_empty() {
            tracing::debug!(message_type, "没有在线设备，消息未发送");
            return;
        }
        for sender in senders {
            if sender.try_send(bytes.clone()).is_err() {
                tracing::debug!(message_type, "控制队列已满，丢弃广播");
            }
        }
    }

    pub async fn check_trust(&self, device_id: &str, fingerprint: &str) -> TrustCheck {
        let trusted = self.trusted.read().await;
        match trusted.get(device_id) {
            None => TrustCheck::Untrusted,
            Some(entry) if entry.fingerprint.eq_ignore_ascii_case(fingerprint) => {
                TrustCheck::Trusted
            }
            Some(_) => TrustCheck::Mismatch,
        }
    }

    /// 注册已配对的对端；同一设备已有连接时返回 false（保留先建立的连接）
    pub async fn register_peer(
        &self,
        info: DeviceInfo,
        remote_addr: SocketAddr,
        direction: Direction,
        control: mpsc::Sender<Vec<u8>>,
        data: mpsc::Sender<Vec<u8>>,
        conn_id: Uuid,
    ) -> bool {
        let is_trusted = self.trusted.read().await.contains_key(&info.device_id);
        if !is_trusted {
            tracing::warn!(device = %info.device_name, "未配对设备不允许注册为同步对端");
            return false;
        }

        {
            let mut peers = self.peers.write().await;
            if peers.contains_key(&info.device_id) {
                return false;
            }
            peers.insert(
                info.device_id.clone(),
                PeerHandle {
                    conn_id,
                    control,
                    data,
                },
            );
        }

        let mut devices = self.devices.write().await;
        let record = devices
            .entry(info.device_id.clone())
            .or_insert_with(|| DeviceRecord::new(info.device_name.clone()));
        record.device_name = info.device_name;
        record.ip = Some(remote_addr.ip().to_string());
        record.tcp_port = Some(info.tcp_port);
        record.remote_addr = Some(remote_addr.to_string());
        record.online = true;
        record.connected = true;
        record.trusted = true;
        record.last_seen = Instant::now();
        if record.source.is_empty() {
            record.source = match direction {
                Direction::Outbound => "manual".to_string(),
                Direction::Inbound => "connected".to_string(),
            };
        }
        true
    }

    pub async fn unregister_peer(&self, device_id: &str, conn_id: Uuid) {
        {
            let mut peers = self.peers.write().await;
            if peers.get(device_id).map(|peer| peer.conn_id) == Some(conn_id) {
                peers.remove(device_id);
            }
        }
        if let Some(record) = self.devices.write().await.get_mut(device_id) {
            record.connected = false;
            record.last_seen = Instant::now();
        }
    }

    pub async fn touch(&self, device_id: &str) {
        if let Some(record) = self.devices.write().await.get_mut(device_id) {
            record.online = true;
            record.last_seen = Instant::now();
        }
    }

    /// 记录 UDP 广播发现；返回列表是否发生可见变化
    pub async fn note_discovered(
        &self,
        device_id: String,
        device_name: String,
        ip: String,
        tcp_port: u16,
    ) -> bool {
        if device_id == self.local.device_id {
            return false;
        }
        let mut devices = self.devices.write().await;
        let changed;
        match devices.get_mut(&device_id) {
            Some(record) => {
                changed = !record.online
                    || record.ip.as_deref() != Some(ip.as_str())
                    || record.device_name != device_name;
                record.online = true;
                record.last_seen = Instant::now();
                record.device_name = device_name;
                record.ip = Some(ip);
                record.tcp_port = Some(tcp_port);
            }
            None => {
                let mut record = DeviceRecord::new(device_name);
                record.ip = Some(ip);
                record.tcp_port = Some(tcp_port);
                record.online = true;
                record.source = "discovery".to_string();
                devices.insert(device_id, record);
                changed = true;
            }
        }
        changed
    }

    pub async fn device_views(&self) -> Vec<DeviceView> {
        let devices = self.devices.read().await;
        let mut views: Vec<DeviceView> = devices
            .iter()
            .map(|(device_id, record)| record.view(device_id))
            .collect();
        views.sort_by(|a, b| {
            b.trusted
                .cmp(&a.trusted)
                .then_with(|| b.connected.cmp(&a.connected))
                .then_with(|| a.device_name.cmp(&b.device_name))
        });
        views
    }

    /// 标记超时设备离线并清理过期记录；返回是否有变化
    pub async fn prune_devices(&self) -> bool {
        let mut devices = self.devices.write().await;
        let mut changed = false;
        let mut expired = Vec::new();

        for (device_id, record) in devices.iter_mut() {
            if record.connected {
                continue;
            }
            if record.online && record.last_seen.elapsed() > DISCOVERY_TIMEOUT {
                record.online = false;
                changed = true;
            }
            // 已配对设备保留在列表中，只有未配对的发现记录会过期移除
            if !record.online && !record.trusted && record.last_seen.elapsed() > DISCOVERY_FORGET {
                expired.push(device_id.clone());
            }
        }
        for device_id in expired {
            devices.remove(&device_id);
            changed = true;
        }
        changed
    }

    pub async fn disconnect(&self, device_id: &str) {
        let mut peers = self.peers.write().await;
        if peers.remove(device_id).is_some() {
            tracing::info!(device_id = %device_id, "已主动断开设备");
        }
        drop(peers);
        if let Some(record) = self.devices.write().await.get_mut(device_id) {
            record.connected = false;
            record.last_seen = Instant::now();
        }
    }

    pub async fn emit_devices(&self) {
        let views = self.device_views().await;
        if let Err(err) = self.app.emit(EVENT_DEVICES, views) {
            tracing::warn!(error = %err, "设备列表事件发送失败");
        }
        crate::app::tray::refresh(&self.app);
    }

    pub fn emit_test_message(&self, device_id: String, device_name: String, text: String) {
        let event = TestMessageEvent {
            device_id,
            device_name,
            text,
            timestamp: protocol::now_millis(),
        };
        if let Err(err) = self.app.emit(EVENT_TEST_MESSAGE, event) {
            tracing::warn!(error = %err, "测试消息事件发送失败");
        }
    }

    // ---------- 配对 ----------

    /// 写入可信设备（首次配对或刷新地址）
    pub async fn save_trusted(
        &self,
        info: &DeviceInfo,
        fingerprint: &str,
        addr: SocketAddr,
    ) {
        let list = {
            let mut trusted = self.trusted.write().await;
            let entry = trusted
                .entry(info.device_id.clone())
                .or_insert_with(|| TrustedDevice {
                    device_id: info.device_id.clone(),
                    device_name: info.device_name.clone(),
                    alias: None,
                    fingerprint: fingerprint.to_string(),
                    last_ip: Some(addr.ip().to_string()),
                    last_port: Some(info.tcp_port),
                    paired_at: protocol::now_millis(),
                });
            entry.device_name = info.device_name.clone();
            entry.fingerprint = fingerprint.to_string();
            entry.last_ip = Some(addr.ip().to_string());
            entry.last_port = Some(info.tcp_port);
            trusted.values().cloned().collect::<Vec<_>>()
        };
        if let Err(err) = device::save_trusted(&self.trust_path, &list) {
            tracing::warn!(error = %err, "可信设备写入失败");
        }
    }

    /// 已配对设备连接成功后刷新最近地址
    pub async fn note_trusted_connected(&self, info: &DeviceInfo, addr: SocketAddr) {
        let list = {
            let mut trusted = self.trusted.write().await;
            let Some(entry) = trusted.get_mut(&info.device_id) else {
                return;
            };
            entry.device_name = info.device_name.clone();
            entry.last_ip = Some(addr.ip().to_string());
            entry.last_port = Some(info.tcp_port);
            trusted.values().cloned().collect::<Vec<_>>()
        };
        if let Err(err) = device::save_trusted(&self.trust_path, &list) {
            tracing::warn!(error = %err, "可信设备写入失败");
        }
    }

    pub async fn add_pending(&self, pending: PendingPairing) {
        let mut map = self.pending.write().await;
        // 同一设备重复发起连接时以最新连接为准
        map.insert(pending.info.device_id.clone(), pending);
    }

    pub async fn remove_pending(&self, device_id: &str, conn_id: Option<Uuid>) {
        let mut map = self.pending.write().await;
        if conn_id.is_none() || map.get(device_id).map(|item| item.conn_id) == conn_id {
            map.remove(device_id);
        }
    }

    pub async fn pending_views(&self) -> Vec<PendingPairingView> {
        let map = self.pending.read().await;
        let mut views: Vec<PendingPairingView> = map
            .values()
            .map(|pending| PendingPairingView {
                device_id: pending.info.device_id.clone(),
                device_name: pending.info.device_name.clone(),
                ip: pending.remote_addr.ip().to_string(),
                tcp_port: pending.info.tcp_port,
                fingerprint: pending.fingerprint.clone(),
                short_code: short_code(&pending.fingerprint),
                role: match pending.direction {
                    Direction::Inbound => "inbound".to_string(),
                    Direction::Outbound => "outbound".to_string(),
                },
                created_at: pending.created_at,
            })
            .collect();
        views.sort_by_key(|view| view.created_at);
        views
    }

    pub async fn emit_pending(&self) {
        let views = self.pending_views().await;
        if let Err(err) = self.app.emit(EVENT_PAIRED, views) {
            tracing::warn!(error = %err, "配对状态事件发送失败");
        }
    }

    /// 前端确认/拒绝配对：把决策交给持有该连接的连接任务执行
    pub async fn decide_pairing(&self, device_id: &str, accept: bool) -> Result<(), String> {
        let sender = {
            let map = self.pending.read().await;
            map.get(device_id)
                .map(|pending| pending.decision_tx.clone())
        }
        .ok_or_else(|| "配对请求不存在或已处理".to_string())?;

        sender
            .send(if accept {
                PairDecision::Accept
            } else {
                PairDecision::Reject
            })
            .map_err(|_| "配对连接已断开".to_string())
    }

    pub async fn remove_trusted(&self, device_id: &str) -> Result<(), String> {
        let list = {
            let mut trusted = self.trusted.write().await;
            trusted.remove(device_id);
            trusted.values().cloned().collect::<Vec<_>>()
        };
        device::save_trusted(&self.trust_path, &list).map_err(|err| err.to_string())?;

        self.disconnect(device_id).await;
        if let Some(record) = self.devices.write().await.get_mut(device_id) {
            record.trusted = false;
        }
        self.emit_devices().await;
        Ok(())
    }

    /// 设置设备别名（仅本地展示，不改变对端设备名）
    pub async fn set_alias(&self, device_id: &str, alias: Option<String>) -> Result<(), String> {
        let normalized = alias
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());

        let list = {
            let mut trusted = self.trusted.write().await;
            let Some(entry) = trusted.get_mut(device_id) else {
                return Err("该设备尚未配对，无法设置别名".to_string());
            };
            entry.alias = normalized.clone();
            trusted.values().cloned().collect::<Vec<_>>()
        };
        device::save_trusted(&self.trust_path, &list).map_err(|err| err.to_string())?;

        if let Some(record) = self.devices.write().await.get_mut(device_id) {
            record.alias = normalized.clone();
        }
        self.emit_devices().await;
        tracing::info!(device_id = %device_id, alias = ?normalized, "设备别名已更新");
        Ok(())
    }

    /// 已配对但离线设备的自动重连目标；仅由设备 ID 较小的一侧主动发起，避免互相重复连接
    pub async fn reconnect_targets(&self) -> Vec<SocketAddr> {
        let trusted = self.trusted.read().await;
        let peers = self.peers.read().await;
        let mut targets = Vec::new();
        for (device_id, entry) in trusted.iter() {
            if peers.contains_key(device_id) || self.local.device_id >= *device_id {
                continue;
            }
            if let (Some(ip), Some(port)) = (&entry.last_ip, entry.last_port) {
                if let Ok(addr) = format!("{ip}:{port}").parse() {
                    targets.push(addr);
                }
            }
        }
        targets
    }

    /// 手动连接：TCP 建链后完成 TLS 握手，再交给连接任务做配对校验
    pub async fn connect(self: &Arc<Self>, addr: SocketAddr) -> Result<(), String> {
        let stream = tokio::time::timeout(
            Duration::from_secs(5),
            tokio::net::TcpStream::connect(addr),
        )
        .await
        .map_err(|_| "连接超时".to_string())?
        .map_err(|err| format!("连接失败：{err}"))?;

        let connector = tokio_rustls::TlsConnector::from(self.security.client_config.clone());
        let stream = tokio::time::timeout(
            Duration::from_secs(10),
            connector.connect(self.security.server_name(), stream),
        )
        .await
        .map_err(|_| "TLS 握手超时".to_string())?
        .map_err(|err| format!("TLS 握手失败：{err}"))?;

        let fingerprint = peer_fingerprint(stream.get_ref().1.peer_certificates())
            .ok_or_else(|| "对端未提供证书".to_string())?;
        let remote = stream
            .get_ref()
            .0
            .peer_addr()
            .map_err(|err| format!("获取对端地址失败：{err}"))?;

        tracing::info!(address = %remote, "TLS 连接已建立，开始握手");

        let manager = self.clone();
        tauri::async_runtime::spawn(async move {
            connection::handle_connection(manager, stream, remote, Direction::Outbound, fingerprint)
                .await;
        });
        Ok(())
    }
}

/// 启动 TCP 服务、UDP 发现、心跳、超时清理与自动重连
pub fn spawn_background(manager: Arc<NetworkManager>) {
    server::spawn(manager.clone());
    discovery::spawn(manager.clone());
    spawn_heartbeat(manager.clone());
    spawn_prune(manager.clone());
    spawn_reconnect(manager);
}

fn spawn_heartbeat(manager: Arc<NetworkManager>) {
    tauri::async_runtime::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(5));
        loop {
            ticker.tick().await;
            for device_id in manager.peer_ids().await {
                let bytes = manager.empty_frame(protocol::MSG_HEARTBEAT);
                manager.try_send_raw(&device_id, bytes).await;
            }
        }
    });
}

fn spawn_prune(manager: Arc<NetworkManager>) {
    tauri::async_runtime::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(5));
        loop {
            ticker.tick().await;
            if manager.prune_devices().await {
                manager.emit_devices().await;
            }
        }
    });
}

fn spawn_reconnect(manager: Arc<NetworkManager>) {
    const MIN_DELAY: Duration = Duration::from_secs(5);
    const MAX_DELAY: Duration = Duration::from_secs(60);
    const IDLE_DELAY: Duration = Duration::from_secs(10);

    tauri::async_runtime::spawn(async move {
        let mut delay = MIN_DELAY;
        let mut first = true;
        loop {
            if !first {
                tokio::time::sleep(delay).await;
            }
            first = false;

            let targets = manager.reconnect_targets().await;
            if targets.is_empty() {
                // 无待重连设备时保持低频检查，连接断开后能较快触发
                delay = MIN_DELAY;
                tokio::time::sleep(IDLE_DELAY).await;
                continue;
            }

            let mut any_success = false;
            for addr in targets {
                match manager.connect(addr).await {
                    Ok(()) => any_success = true,
                    Err(err) => {
                        tracing::debug!(address = %addr, error = %err, "自动重连失败");
                    }
                }
            }
            // 指数退避：5s → 10s → 20s → 40s → 60s 上限，成功后重置
            delay = if any_success {
                MIN_DELAY
            } else {
                (delay * 2).min(MAX_DELAY)
            };
        }
    });
}

fn net_interfaces() -> Vec<NetInterfaceView> {
    match if_addrs::get_if_addrs() {
        Ok(list) => list
            .into_iter()
            .filter_map(|iface| match iface.addr {
                if_addrs::IfAddr::V4(v4) if !v4.ip.is_loopback() => Some(NetInterfaceView {
                    name: iface.name,
                    ip: v4.ip.to_string(),
                    netmask: v4.netmask.to_string(),
                }),
                _ => None,
            })
            .collect(),
        Err(err) => {
            tracing::warn!(error = %err, "枚举本机网卡失败");
            Vec::new()
        }
    }
}

/// 发现报文目标：全局广播 + 各网卡按掩码计算的定向广播（多网卡场景）
pub(crate) fn broadcast_targets() -> Vec<Ipv4Addr> {
    let mut targets = vec![Ipv4Addr::BROADCAST];
    if let Ok(list) = if_addrs::get_if_addrs() {
        for iface in list {
            if let if_addrs::IfAddr::V4(v4) = iface.addr {
                if v4.ip.is_loopback() {
                    continue;
                }
                let mask = u32::from(v4.netmask);
                if mask == 0 {
                    continue;
                }
                let broadcast = Ipv4Addr::from(u32::from(v4.ip) | !mask);
                if !targets.contains(&broadcast) {
                    targets.push(broadcast);
                }
            }
        }
    }
    targets
}
