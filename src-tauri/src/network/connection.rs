use std::net::SocketAddr;
use std::sync::Arc;

use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;
use uuid::Uuid;

use super::framing::read_frame;
use super::protocol::{
    now_millis, ClipboardTextPayload, ErrorPayload, HelloPayload, ShareAcceptPayload,
    ShareOfferPayload, ShareRejectPayload, TestMessagePayload, TransferCompletePayload,
    MSG_CLIPBOARD_IMAGE, MSG_CLIPBOARD_TEXT, MSG_ERROR, MSG_FILE_CHUNK, MSG_HEARTBEAT, MSG_HELLO,
    MSG_HELLO_ACK, MSG_PAIR_ACCEPT, MSG_PAIR_REJECT, MSG_PAIR_REQUEST, MSG_SHARE_ACCEPT,
    MSG_SHARE_OFFER, MSG_SHARE_REJECT, MSG_TEST, MSG_TRANSFER_COMPLETE, PROTOCOL_NAME,
    PROTOCOL_VERSION,
};
use super::{
    NetworkManager, PairDecision, PendingPairing, TrustCheck, CONTROL_QUEUE, DATA_QUEUE,
};
use crate::device::DeviceInfo;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Inbound,
    Outbound,
}

impl Direction {
    fn as_str(&self) -> &'static str {
        match self {
            Direction::Inbound => "inbound",
            Direction::Outbound => "outbound",
        }
    }
}

/// 处理一条已建立 TLS 的连接：hello 交换身份 → 已配对直接放行，未配对进入待确认。
pub async fn handle_connection<S>(
    manager: Arc<NetworkManager>,
    stream: S,
    remote_addr: SocketAddr,
    direction: Direction,
    peer_fingerprint: String,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut reader, mut writer) = tokio::io::split(stream);
    // 控制消息与文件块分队列：控制优先，文件块队列有界以形成发送背压
    let (control_tx, mut control_rx) = mpsc::channel::<Vec<u8>>(CONTROL_QUEUE);
    let (data_tx, mut data_rx) = mpsc::channel::<Vec<u8>>(DATA_QUEUE);

    // 单写任务串行发送，避免多任务写帧交错
    let writer_task = tokio::spawn(async move {
        loop {
            let bytes = tokio::select! {
                biased;
                Some(bytes) = control_rx.recv() => bytes,
                Some(bytes) = data_rx.recv() => bytes,
                else => break,
            };
            if let Err(err) = writer.write_all(&bytes).await {
                tracing::debug!(error = %err, "连接写入失败，结束写任务");
                break;
            }
        }
        let _ = writer.shutdown().await;
    });

    let hello = manager.hello_payload();
    if control_tx
        .send(manager.build_frame(MSG_HELLO, &hello))
        .await
        .is_err()
    {
        writer_task.abort();
        return;
    }
    tracing::info!(
        remote = %remote_addr,
        direction = direction.as_str(),
        fingerprint = %&peer_fingerprint[..peer_fingerprint.len().min(16)],
        "TLS 连接就绪，交换握手信息"
    );

    let (decision_tx, mut decision_rx) = mpsc::unbounded_channel::<PairDecision>();

    let mut info: Option<DeviceInfo> = None;
    let mut conn_id: Option<Uuid> = None;
    let mut paired = false;
    let mut ack_sent = false;

    loop {
        tokio::select! {
            frame = read_frame(&mut reader) => {
                let frame = match frame {
                    Ok(frame) => frame,
                    Err(err) => {
                        tracing::debug!(remote = %remote_addr, error = %err, "连接读取结束");
                        break;
                    }
                };

                if frame.header.protocol != PROTOCOL_NAME || frame.header.version != PROTOCOL_VERSION {
                    tracing::warn!(remote = %remote_addr, "协议或版本不匹配，关闭连接");
                    break;
                }

                match frame.header.message_type.as_str() {
                    MSG_HELLO | MSG_HELLO_ACK => {
                        let payload: HelloPayload = match serde_json::from_slice(&frame.payload) {
                            Ok(payload) => payload,
                            Err(err) => {
                                tracing::warn!(remote = %remote_addr, error = %err, "hello 载荷非法");
                                break;
                            }
                        };

                        if payload.device_id == manager.local().device_id {
                            tracing::warn!(remote = %remote_addr, "检测到与本机相同的设备 ID，关闭连接");
                            break;
                        }

                        if info.is_none() {
                            let device = DeviceInfo {
                                device_id: payload.device_id.clone(),
                                device_name: payload.device_name.clone(),
                                tcp_port: payload.tcp_port,
                            };
                            match manager.check_trust(&device.device_id, &peer_fingerprint).await {
                                TrustCheck::Trusted => {
                                    let id = Uuid::new_v4();
                                    if !manager
                                        .register_peer(device.clone(), remote_addr, direction, control_tx.clone(), data_tx.clone(), id)
                                        .await
                                    {
                                        tracing::warn!(device = %device.device_name, "设备已存在连接，关闭重复连接");
                                        break;
                                    }
                                    manager.note_trusted_connected(&device, remote_addr).await;
                                    conn_id = Some(id);
                                    paired = true;
                                    manager.emit_devices().await;
                                    tracing::info!(device = %device.device_name, "已配对设备连接建立");
                                }
                                TrustCheck::Untrusted => {
                                    let id = Uuid::new_v4();
                                    conn_id = Some(id);
                                    manager
                                        .add_pending(PendingPairing {
                                            info: device.clone(),
                                            remote_addr,
                                            direction,
                                            conn_id: id,
                                            fingerprint: peer_fingerprint.clone(),
                                            decision_tx: decision_tx.clone(),
                                            created_at: now_millis(),
                                        })
                                        .await;
                                    manager.emit_pending().await;
                                    // 由接收方发起正式配对请求，发起方等待确认
                                    if direction == Direction::Inbound {
                                        let _ = control_tx
                                            .send(manager.empty_frame(MSG_PAIR_REQUEST))
                                            .await;
                                    }
                                    tracing::info!(device = %device.device_name, "未配对设备请求连接，等待用户确认");
                                }
                                TrustCheck::Mismatch => {
                                    tracing::warn!(
                                        device = %device.device_name,
                                        remote = %remote_addr,
                                        "证书指纹与已配对记录不一致，拒绝连接"
                                    );
                                    break;
                                }
                            }
                            info = Some(device);
                        }

                        if frame.header.message_type == MSG_HELLO && !ack_sent {
                            ack_sent = true;
                            let _ = control_tx
                                .send(manager.build_frame(MSG_HELLO_ACK, &hello))
                                .await;
                        }
                        if paired {
                            manager.touch(&payload.device_id).await;
                        }
                    }
                    MSG_PAIR_REQUEST => {
                        tracing::info!(remote = %remote_addr, "收到配对请求");
                    }
                    MSG_PAIR_ACCEPT => {
                        if !paired {
                            if let Some(device) = info.clone() {
                                manager.save_trusted(&device, &peer_fingerprint, remote_addr).await;
                                if let Some(id) = conn_id {
                                    if manager
                                        .register_peer(device.clone(), remote_addr, direction, control_tx.clone(), data_tx.clone(), id)
                                        .await
                                    {
                                        paired = true;
                                    }
                                }
                                manager.remove_pending(&device.device_id, conn_id).await;
                                manager.emit_pending().await;
                                manager.emit_devices().await;
                                tracing::info!(device = %device.device_name, "对端已确认配对");
                            }
                        }
                    }
                    MSG_PAIR_REJECT => {
                        if let Some(device) = info.as_ref() {
                            manager.remove_pending(&device.device_id, conn_id).await;
                            manager.emit_pending().await;
                            tracing::info!(device = %device.device_name, "对端拒绝配对，关闭连接");
                        }
                        break;
                    }
                    MSG_HEARTBEAT => {
                        if let (true, Some(device)) = (paired, info.as_ref()) {
                            manager.touch(&device.device_id).await;
                        }
                    }
                    MSG_TEST => {
                        if let (true, Some(device), Ok(payload)) = (
                            paired,
                            info.as_ref(),
                            serde_json::from_slice::<TestMessagePayload>(&frame.payload),
                        ) {
                            tracing::info!(
                                device = %device.device_name,
                                bytes = payload.text.len(),
                                "收到测试消息"
                            );
                            manager.emit_test_message(
                                device.device_id.clone(),
                                device.device_name.clone(),
                                payload.text,
                            );
                            manager.touch(&device.device_id).await;
                        } else if !paired {
                            tracing::debug!("未配对连接的消息已忽略");
                        }
                    }
                    MSG_CLIPBOARD_TEXT => {
                        if let (true, Some(device), Ok(payload)) = (
                            paired,
                            info.as_ref(),
                            serde_json::from_slice::<ClipboardTextPayload>(&frame.payload),
                        ) {
                            if payload.origin_device_id != device.device_id {
                                tracing::warn!(device = %device.device_name, "文字事件来源不一致，已忽略");
                            } else if payload.text.len() > crate::sync::MAX_TEXT_BYTES {
                                tracing::warn!(device = %device.device_name, "文字事件超出限制，已忽略");
                            } else {
                                manager.touch(&device.device_id).await;
                                manager
                                    .clip_sync()
                                    .handle_remote_text(
                                        &device.device_id,
                                        &device.device_name,
                                        payload,
                                    )
                                    .await;
                            }
                        } else if !paired {
                            tracing::debug!("未配对连接的文字事件已忽略");
                        }
                    }
                    MSG_CLIPBOARD_IMAGE => {
                        if let (true, Some(device)) = (paired, info.as_ref()) {
                            manager.touch(&device.device_id).await;
                            manager
                                .clip_sync()
                                .handle_remote_image(
                                    &device.device_id,
                                    &device.device_name,
                                    &frame.payload,
                                )
                                .await;
                        } else {
                            tracing::debug!("未配对连接的图片事件已忽略");
                        }
                    }
                    MSG_SHARE_OFFER => {
                        if let (true, Some(device), Ok(payload)) = (
                            paired,
                            info.as_ref(),
                            serde_json::from_slice::<ShareOfferPayload>(&frame.payload),
                        ) {
                            manager
                                .sharing()
                                .handle_offer(
                                    manager.clone(),
                                    &device.device_id,
                                    &device.device_name,
                                    payload,
                                )
                                .await;
                        } else if !paired {
                            tracing::debug!("未配对连接的共享清单已忽略");
                        }
                    }
                    MSG_SHARE_ACCEPT => {
                        if let (true, Some(device), Ok(payload)) = (
                            paired,
                            info.as_ref(),
                            serde_json::from_slice::<ShareAcceptPayload>(&frame.payload),
                        ) {
                            manager
                                .sharing()
                                .handle_accept(manager.clone(), &device.device_id, payload)
                                .await;
                        } else if !paired {
                            tracing::debug!("未配对连接的共享接受请求已忽略");
                        }
                    }
                    MSG_SHARE_REJECT => {
                        if let (true, Ok(payload)) = (
                            paired,
                            serde_json::from_slice::<ShareRejectPayload>(&frame.payload),
                        ) {
                            manager.sharing().handle_reject(&payload.share_id).await;
                        }
                    }
                    MSG_FILE_CHUNK => {
                        if paired {
                            manager.sharing().handle_chunk(&frame.payload).await;
                        } else {
                            tracing::debug!("未配对连接的文件块已忽略");
                        }
                    }
                    MSG_TRANSFER_COMPLETE => {
                        if let (true, Some(device), Ok(payload)) = (
                            paired,
                            info.as_ref(),
                            serde_json::from_slice::<TransferCompletePayload>(&frame.payload),
                        ) {
                            manager
                                .sharing()
                                .handle_complete(manager.clone(), &device.device_id, payload)
                                .await;
                        }
                    }
                    MSG_ERROR => {
                        if let (true, Ok(payload)) = (
                            paired,
                            serde_json::from_slice::<ErrorPayload>(&frame.payload),
                        ) {
                            manager.sharing().handle_error(payload).await;
                        }
                    }
                    other => {
                        tracing::debug!(message_type = other, "暂未处理的消息类型");
                    }
                }
            }
            decision = decision_rx.recv() => {
                match decision {
                    Some(PairDecision::Accept) => {
                        if let Some(device) = info.clone() {
                            manager.save_trusted(&device, &peer_fingerprint, remote_addr).await;
                            if let Some(id) = conn_id {
                                if manager
                                    .register_peer(device.clone(), remote_addr, direction, control_tx.clone(), data_tx.clone(), id)
                                    .await
                                {
                                    paired = true;
                                }
                            }
                            let _ = control_tx
                                .send(manager.empty_frame(MSG_PAIR_ACCEPT))
                                .await;
                            manager.remove_pending(&device.device_id, conn_id).await;
                            manager.emit_pending().await;
                            manager.emit_devices().await;
                            tracing::info!(device = %device.device_name, "本机已确认配对");
                        }
                    }
                    Some(PairDecision::Reject) => {
                        if let Some(device) = info.as_ref() {
                            let _ = control_tx
                                .send(manager.empty_frame(MSG_PAIR_REJECT))
                                .await;
                            manager.remove_pending(&device.device_id, conn_id).await;
                            manager.emit_pending().await;
                            tracing::info!(device = %device.device_name, "本机拒绝配对，关闭连接");
                        }
                        break;
                    }
                    None => {}
                }
            }
        }
    }

    if let Some(device) = info {
        match conn_id {
            Some(id) if paired => {
                manager.unregister_peer(&device.device_id, id).await;
                manager.emit_devices().await;
            }
            Some(id) => {
                manager.remove_pending(&device.device_id, Some(id)).await;
                manager.emit_pending().await;
            }
            None => {}
        }
        tracing::info!(device = %device.device_name, "连接已结束");
    }
    writer_task.abort();
}
