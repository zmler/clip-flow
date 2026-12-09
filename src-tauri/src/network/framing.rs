use std::io;

use tokio::io::AsyncReadExt;

use super::protocol::{Frame, FrameHeader, MAX_HEADER_LEN, MAX_PAYLOAD_LEN};

/// 读取一帧；对端关闭或数据非法时返回错误，由调用方结束连接。
pub async fn read_frame<R: AsyncReadExt + Unpin>(reader: &mut R) -> io::Result<Frame> {
    let header_len = reader.read_u32().await? as usize;
    if header_len == 0 || header_len > MAX_HEADER_LEN {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "帧头长度非法"));
    }

    let mut header_buf = vec![0u8; header_len];
    reader.read_exact(&mut header_buf).await?;
    let header: FrameHeader = serde_json::from_slice(&header_buf)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;

    let payload_len = reader.read_u32().await? as usize;
    if payload_len > MAX_PAYLOAD_LEN || payload_len != header.payload_length {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "载荷长度非法"));
    }

    let mut payload = vec![0u8; payload_len];
    if payload_len > 0 {
        reader.read_exact(&mut payload).await?;
    }

    Ok(Frame { header, payload })
}
