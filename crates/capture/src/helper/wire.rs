//! Shared wire limits. A newline ends a control message; a zero length ends a
//! frame stream. A closed transport is never an implicit successful terminator.
use super::NicFramePacket;
use serde::Serialize;
use std::io::{self, BufRead, Read, Write};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt};

pub(super) const AUTH_LIMIT: usize = 128;
pub(super) const REQUEST_LIMIT: usize = 256 * 1024;
pub(super) const RESPONSE_LIMIT: usize = 1024 * 1024;
const META_BYTES: usize = 14;
const MAX_FRAME_BYTES: usize = 131_072;

fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

fn decode_line(mut buf: Vec<u8>, limit: usize) -> io::Result<String> {
    if buf.last() != Some(&b'\n') {
        if buf.len() > limit {
            return Err(invalid("管道控制行过长"));
        }
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "控制消息传输中断",
        ));
    }
    buf.pop();
    String::from_utf8(buf).map_err(|_| invalid("控制消息编码无效"))
}

pub(super) fn read_control_line(reader: &mut impl BufRead, limit: usize) -> io::Result<String> {
    let mut buf = Vec::new();
    Read::take(reader, limit as u64 + 1).read_until(b'\n', &mut buf)?;
    decode_line(buf, limit)
}

pub(super) async fn read_reply(
    reader: &mut (impl AsyncBufRead + Unpin),
    limit: usize,
) -> io::Result<String> {
    let mut buf = Vec::new();
    AsyncReadExt::take(reader, limit as u64 + 1)
        .read_until(b'\n', &mut buf)
        .await?;
    decode_line(buf, limit)
}

pub(super) fn json_line(val: &impl Serialize, limit: usize) -> io::Result<Vec<u8>> {
    struct Bounded(Vec<u8>, usize);
    impl Write for Bounded {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if buf.len() > self.1 - self.0.len() {
                return Err(invalid("管道控制消息过长"));
            }
            self.0.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut output = Bounded(Vec::new(), limit);
    serde_json::to_writer(&mut output, val)?;
    output.0.push(b'\n');
    Ok(output.0)
}

pub(super) fn write_binary_frame(
    writer: &mut impl Write,
    ts: SystemTime,
    orig_len: usize,
    link_type: u16,
    data: &[u8],
) -> io::Result<()> {
    let ns = i64::try_from(ts.duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos())
        .map_err(|_| invalid("帧时间戳过大"))?;
    let orig_len = u32::try_from(orig_len).map_err(|_| invalid("原始帧长度过大"))?;
    let total = META_BYTES
        .checked_add(data.len())
        .filter(|&n| n <= MAX_FRAME_BYTES)
        .ok_or_else(|| invalid("帧载荷过长"))?;
    let mut hdr = [0u8; 4 + META_BYTES];
    hdr[0..4].copy_from_slice(&(total as u32).to_le_bytes());
    hdr[4..12].copy_from_slice(&ns.to_le_bytes());
    hdr[12..16].copy_from_slice(&orig_len.to_le_bytes());
    hdr[16..18].copy_from_slice(&link_type.to_le_bytes());
    writer.write_all(&hdr)?;
    writer.write_all(data)?;
    writer.flush()
}

pub(super) async fn next_frame(
    reader: &mut (impl AsyncRead + Unpin),
) -> io::Result<Option<NicFramePacket>> {
    let total = reader.read_u32_le().await? as usize;
    if total == 0 {
        return Ok(None);
    }
    if !(META_BYTES..=MAX_FRAME_BYTES).contains(&total) {
        return Err(invalid("提权抓包流帧长异常"));
    }
    let ns = reader.read_i64_le().await?;
    let orig_len = reader.read_u32_le().await? as usize;
    let link_type = reader.read_u16_le().await?;
    let timestamp = UNIX_EPOCH
        .checked_add(Duration::from_nanos(ns.max(0) as u64))
        .ok_or_else(|| invalid("帧时间戳异常"))?;
    let mut data = vec![0; total - META_BYTES];
    reader.read_exact(&mut data).await?;
    Ok(Some(NicFramePacket {
        timestamp,
        orig_len,
        link_type,
        data,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bounded_lines_require_a_delimiter_and_keep_following_data() {
        for limit in [AUTH_LIMIT, REQUEST_LIMIT, RESPONSE_LIMIT] {
            let mut data = vec![b'a'; limit];
            data.extend_from_slice(b"\nnext\n");
            let mut sync = data.as_slice();
            let mut asynchronous = data.as_slice();
            assert_eq!(read_control_line(&mut sync, limit).unwrap().len(), limit);
            assert_eq!(
                read_reply(&mut asynchronous, limit).await.unwrap().len(),
                limit
            );
            assert_eq!(sync, b"next\n");
            assert_eq!(sync, asynchronous);
        }
        for line in [b"1234".as_slice(), b"12345\n", b""] {
            let mut sync = line;
            let mut asynchronous = line;
            assert!(read_control_line(&mut sync, 4).is_err());
            assert!(read_reply(&mut asynchronous, 4).await.is_err());
        }
        assert_eq!(json_line(&"ok", 4).unwrap(), b"\"ok\"\n");
        assert!(json_line(&"ok", 3).is_err());
    }

    #[tokio::test]
    async fn stream_distinguishes_normal_end_from_partial_or_short_reads() {
        let mut encoded = Vec::new();
        let time = UNIX_EPOCH + Duration::from_secs(42);
        write_binary_frame(&mut encoded, time, 9, 101, b"abc").unwrap();
        for end in 0..encoded.len() {
            assert!(next_frame(&mut &encoded[..end]).await.is_err(), "end={end}");
        }
        encoded.extend_from_slice(&[0; 4]);
        let mut wire = encoded.as_slice();
        let packet = next_frame(&mut wire).await.unwrap().unwrap();
        assert_eq!(
            (packet.timestamp, packet.orig_len, packet.link_type),
            (time, 9, 101)
        );
        assert_eq!(packet.data, b"abc");
        assert!(next_frame(&mut wire).await.unwrap().is_none());
        assert!(next_frame(&mut wire).await.is_err());
    }

    #[tokio::test]
    async fn length_bounds_are_symmetric() {
        for n in [1, 13, (MAX_FRAME_BYTES + 1) as u32, u32::MAX] {
            assert!(next_frame(&mut &n.to_le_bytes()[..]).await.is_err());
        }
        let mut bytes = Vec::new();
        let mut body = vec![0; MAX_FRAME_BYTES - META_BYTES];
        write_binary_frame(&mut bytes, UNIX_EPOCH, u32::MAX as usize, 1, &body).unwrap();
        let read = next_frame(&mut bytes.as_slice()).await.unwrap().unwrap();
        assert_eq!(read.data.len(), body.len());
        body.push(1);
        assert!(write_binary_frame(&mut bytes, UNIX_EPOCH, body.len(), 1, &body).is_err());
        #[cfg(target_pointer_width = "64")]
        assert!(write_binary_frame(&mut bytes, UNIX_EPOCH, usize::MAX, 1, b"x").is_err());
    }
}
