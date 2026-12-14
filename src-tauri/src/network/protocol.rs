use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const PROTOCOL_NAME: &str = "clipflow";
pub const PROTOCOL_VERSION: u32 = 1;

pub const MSG_HELLO: &str = "hello";
pub const MSG_HELLO_ACK: &str = "hello_ack";
pub const MSG_HEARTBEAT: &str = "heartbeat";
pub const MSG_PAIR_REQUEST: &str = "pair_request";
pub const MSG_PAIR_ACCEPT: &str = "pair_accept";
pub const MSG_PAIR_REJECT: &str = "pair_reject";
pub const MSG_CLIPBOARD_TEXT: &str = "clipboard.text";
pub const MSG_CLIPBOARD_IMAGE: &str = "clipboard.image";
pub const MSG_SHARE_OFFER: &str = "share.offer";
pub const MSG_SHARE_ACCEPT: &str = "share.accept";
pub const MSG_SHARE_REJECT: &str = "share.reject";
pub const MSG_FILE_CHUNK: &str = "file_chunk";
pub const MSG_TRANSFER_COMPLETE: &str = "transfer.complete";
pub const MSG_ERROR: &str = "error";
/// P0-2 联调用的测试消息；后续阶段由 clipboard.* / share.* 取代
pub const MSG_TEST: &str = "test.message";

pub const MAX_HEADER_LEN: usize = 64 * 1024;
pub const MAX_PAYLOAD_LEN: usize = 32 * 1024 * 1024;

/// 帧头：4 字节大端长度 + 本 JSON + 4 字节载荷长度 + 二进制载荷
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FrameHeader {
    pub protocol: String,
    pub version: u32,
    pub message_id: String,
    pub sender_device_id: String,
    #[serde(rename = "type")]
    pub message_type: String,
    pub timestamp: i64,
    pub payload_length: usize,
}

impl FrameHeader {
    pub fn new(sender_device_id: &str, message_type: &str) -> Self {
        Self {
            protocol: PROTOCOL_NAME.to_string(),
            version: PROTOCOL_VERSION,
            message_id: uuid::Uuid::new_v4().to_string(),
            sender_device_id: sender_device_id.to_string(),
            message_type: message_type.to_string(),
            timestamp: now_millis(),
            payload_length: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Frame {
    pub header: FrameHeader,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelloPayload {
    pub device_id: String,
    pub device_name: String,
    pub tcp_port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestMessagePayload {
    pub text: String,
}

/// 文字剪贴板事件（字段对齐 PRD 6.4，文字内容随 JSON 传输）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardTextPayload {
    pub event_id: String,
    pub origin_device_id: String,
    pub sequence: u64,
    pub content_type: String,
    pub content_hash: String,
    pub size: usize,
    pub format: String,
    pub text: String,
}

/// 图片事件元数据：载荷 = [4B meta 长度][meta JSON][PNG 二进制]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardImageMeta {
    pub event_id: String,
    pub origin_device_id: String,
    pub sequence: u64,
    pub content_type: String,
    pub content_hash: String,
    pub size: usize,
    pub format: String,
    pub width: u32,
    pub height: u32,
}

pub fn pack_image(meta: &ClipboardImageMeta, png: &[u8]) -> Vec<u8> {
    let meta_bytes = serde_json::to_vec(meta).unwrap_or_default();
    let mut buf = Vec::with_capacity(4 + meta_bytes.len() + png.len());
    buf.extend_from_slice(&(meta_bytes.len() as u32).to_be_bytes());
    buf.extend_from_slice(&meta_bytes);
    buf.extend_from_slice(png);
    buf
}

pub fn unpack_image(payload: &[u8]) -> Option<(ClipboardImageMeta, Vec<u8>)> {
    if payload.len() < 4 {
        return None;
    }
    let meta_len = u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]) as usize;
    if meta_len == 0 || payload.len() < 4 + meta_len {
        return None;
    }
    let meta: ClipboardImageMeta = serde_json::from_slice(&payload[4..4 + meta_len]).ok()?;
    Some((meta, payload[4 + meta_len..].to_vec()))
}

/// 单个共享文件清单项
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareFileMeta {
    pub file_id: String,
    pub name: String,
    pub size: u64,
    pub hash: String,
    /// 文件夹分享时的相对路径（含根目录名，使用 / 分隔）；单文件分享为空
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareOfferPayload {
    pub share_id: String,
    pub device_id: String,
    pub device_name: String,
    pub files: Vec<ShareFileMeta>,
    pub created_at: i64,
}

/// 接收方确认下载；P0-6 中「接受清单」即触发传输（下载请求合并于此）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareAcceptPayload {
    pub share_id: String,
    pub file_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShareRejectPayload {
    pub share_id: String,
    pub reason: Option<String>,
}

/// 文件块元数据：载荷 = [4B meta 长度][meta JSON][二进制块]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChunkMeta {
    pub share_id: String,
    pub file_id: String,
    pub offset: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferCompletePayload {
    pub share_id: String,
    pub file_id: String,
    pub size: u64,
    pub hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorPayload {
    pub share_id: Option<String>,
    pub file_id: Option<String>,
    pub message: String,
}

pub fn pack_chunk(meta: &FileChunkMeta, data: &[u8]) -> Vec<u8> {
    let meta_bytes = serde_json::to_vec(meta).unwrap_or_default();
    let mut buf = Vec::with_capacity(4 + meta_bytes.len() + data.len());
    buf.extend_from_slice(&(meta_bytes.len() as u32).to_be_bytes());
    buf.extend_from_slice(&meta_bytes);
    buf.extend_from_slice(data);
    buf
}

pub fn unpack_chunk(payload: &[u8]) -> Option<(FileChunkMeta, Vec<u8>)> {
    if payload.len() < 4 {
        return None;
    }
    let meta_len = u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]) as usize;
    if meta_len == 0 || payload.len() < 4 + meta_len {
        return None;
    }
    let meta: FileChunkMeta = serde_json::from_slice(&payload[4..4 + meta_len]).ok()?;
    Some((meta, payload[4 + meta_len..].to_vec()))
}

/// 按协议编码一帧
pub fn encode_frame(header: &FrameHeader, payload: &[u8]) -> Vec<u8> {
    let mut header = header.clone();
    header.payload_length = payload.len();
    let header_bytes = serde_json::to_vec(&header).unwrap_or_default();

    let mut buf = Vec::with_capacity(8 + header_bytes.len() + payload.len());
    buf.extend_from_slice(&(header_bytes.len() as u32).to_be_bytes());
    buf.extend_from_slice(&header_bytes);
    buf.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    buf.extend_from_slice(payload);
    buf
}

pub fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}
