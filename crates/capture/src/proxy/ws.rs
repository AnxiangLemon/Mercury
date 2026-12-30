use crate::types::{DETAIL_INLINE_BODY_LIMIT, WsFrame, is_binary_body};
use chrono::Utc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const MAX_CAPTURED_WS_FRAME_BYTES: usize = 4 << 20;

/// Relay upgraded WebSocket streams byte-for-byte in both directions while tapping every RFC 6455 frame.
pub async fn relay_websocket<C, S, F>(client: C, server: S, on_frame: F)
where
    C: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    F: Fn(WsFrame) + Send + Sync + 'static,
{
    let (mut c_read, mut c_write) = tokio::io::split(client);
    let (mut s_read, mut s_write) = tokio::io::split(server);
    let cb = Arc::new(on_frame);
    let counter = Arc::new(AtomicUsize::new(0));

    let cb1 = cb.clone();
    let cnt1 = counter.clone();
    let c2s = async move {
        let mut parser = WsStreamParser::new(true);
        let mut buf = [0u8; 16384];
        loop {
            match c_read.read(&mut buf).await {
                Ok(0) | Err(_) => {
                    let _ = s_write.shutdown().await;
                    break;
                }
                Ok(n) => {
                    let slice = &buf[..n];
                    if s_write.write_all(slice).await.is_err() {
                        break;
                    }
                    parser.feed(slice, |frame_type, payload, truncated| {
                        let idx = cnt1.fetch_add(1, Ordering::Relaxed) + 1;
                        cb1(build_ws_frame(idx, frame_type, true, payload, truncated));
                    });
                }
            }
        }
    };

    let cb2 = cb;
    let cnt2 = counter;
    let s2c = async move {
        let mut parser = WsStreamParser::new(false);
        let mut buf = [0u8; 16384];
        loop {
            match s_read.read(&mut buf).await {
                Ok(0) | Err(_) => {
                    let _ = c_write.shutdown().await;
                    break;
                }
                Ok(n) => {
                    let slice = &buf[..n];
                    if c_write.write_all(slice).await.is_err() {
                        break;
                    }
                    parser.feed(slice, |frame_type, payload, truncated| {
                        let idx = cnt2.fetch_add(1, Ordering::Relaxed) + 1;
                        cb2(build_ws_frame(idx, frame_type, false, payload, truncated));
                    });
                }
            }
        }
    };

    let _ = tokio::join!(c2s, s2c);
}

fn build_ws_frame(
    index: usize,
    frame_type: i32,
    from_client: bool,
    payload: Vec<u8>,
    truncated: bool,
) -> WsFrame {
    let size = payload.len();
    let binary = frame_type == 2 || is_binary_body(&payload);
    let text = if !binary {
        String::from_utf8_lossy(&payload).into_owned()
    } else {
        String::new()
    };
    let content_hex = if size <= DETAIL_INLINE_BODY_LIMIT {
        hex::encode(&payload)
    } else {
        String::new()
    };
    WsFrame {
        index,
        frame_type,
        from_client,
        timestamp: Utc::now(),
        size,
        text,
        binary,
        content_hex,
        truncated,
        content_raw: payload,
    }
}

/// Incremental RFC 6455 frame parser that handles partial reads, masking, and fragmented messages.
#[derive(Default)]
struct WsStreamParser {
    header: Vec<u8>,
    current: Option<FrameState>,
    message: Vec<u8>,
    opcode: Option<u8>,
    truncated: bool,
}

struct FrameState {
    remaining: u64,
    mask: [u8; 4],
    offset: usize,
    data: bool,
    fin: bool,
}

impl WsStreamParser {
    fn new(_from_client: bool) -> Self {
        Self::default()
    }

    fn feed(&mut self, mut input: &[u8], mut emit: impl FnMut(i32, Vec<u8>, bool)) {
        while !input.is_empty() {
            if self.current.is_none() {
                // Only a header (at most 14 bytes) is reassembled. A data frame may
                // be much larger than the preview, so consume its tail in place.
                self.header.push(input[0]);
                input = &input[1..];
                if self.header.len() < 2 {
                    continue;
                }
                let tag = self.header[1] & 0x7f;
                let length_end = match tag {
                    126 => 4,
                    127 => 10,
                    _ => 2,
                };
                let masked = self.header[1] & 0x80 != 0;
                if self.header.len() < length_end + if masked { 4 } else { 0 } {
                    continue;
                }
                let remaining = if tag < 126 {
                    u64::from(tag)
                } else {
                    self.header[2..length_end]
                        .iter()
                        .fold(0u64, |n, b| (n << 8) | u64::from(*b))
                };
                let mut mask = [0; 4];
                if masked {
                    mask.copy_from_slice(&self.header[length_end..]);
                }
                let opcode = self.header[0] & 0xf;
                if matches!(opcode, 1 | 2) {
                    self.opcode = Some(opcode);
                    self.message.clear();
                    self.truncated = false;
                }
                self.current = Some(FrameState {
                    remaining,
                    mask,
                    offset: 0,
                    data: opcode <= 2 && self.opcode.is_some(),
                    fin: self.header[0] & 0x80 != 0,
                });
                self.header.clear();
            }
            let Some(part) = self.current.as_mut() else {
                continue;
            };
            let count = part.remaining.min(input.len() as u64) as usize;
            if part.data {
                let take = count.min(MAX_CAPTURED_WS_FRAME_BYTES - self.message.len());
                self.message.extend(
                    input[..take]
                        .iter()
                        .enumerate()
                        .map(|(i, b)| b ^ part.mask[(part.offset + i) & 3]),
                );
                self.truncated |= take < count;
                part.offset = (part.offset + (count & 3)) & 3;
            }
            input = &input[count..];
            part.remaining -= count as u64;
            if part.remaining == 0 {
                let complete = part.data && part.fin;
                self.current = None;
                if complete && let Some(opcode) = self.opcode.take() {
                    emit(
                        i32::from(opcode),
                        std::mem::take(&mut self.message),
                        self.truncated,
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_frame_skips_tail_and_resumes_at_next_header() {
        let mut parser = WsStreamParser::new(false);
        let mut seen = Vec::new();
        let mut record = |_, message: Vec<u8>, truncated| seen.push((message.len(), truncated));
        let wire = MAX_CAPTURED_WS_FRAME_BYTES * 2;
        let mut hdr = vec![0x82, 127];
        hdr.extend_from_slice(&(wire as u64).to_be_bytes());
        for b in hdr {
            parser.feed(&[b], &mut record);
        }
        for _ in 0..wire / 8192 {
            parser.feed(&[7; 8192], &mut record);
            assert!(parser.header.len() <= 14);
            assert!(parser.message.len() <= MAX_CAPTURED_WS_FRAME_BYTES);
        }
        parser.feed(&[0x81, 0], &mut record);
        assert_eq!(seen, [(MAX_CAPTURED_WS_FRAME_BYTES, true), (0, false)]);
    }

    #[test]
    fn parses_masked_text_and_fragmented_binary() {
        let mut parser = WsStreamParser::new(true);
        // Masked text "hi" with mask [1, 2, 3, 4]
        let frame1 = vec![0x81, 0x82, 1, 2, 3, 4, b'h' ^ 1, b'i' ^ 2];
        // Fragmented binary [0xAA, 0xBB] + [0xCC]
        let frame2 = vec![0x02, 0x02, 0xAA, 0xBB];
        let frame3 = vec![0x80, 0x01, 0xCC];
        let mut combined = Vec::new();
        combined.extend_from_slice(&frame1);
        combined.extend_from_slice(&frame2);
        combined.extend_from_slice(&frame3);

        let mut got = Vec::new();
        parser.feed(&combined, |ty, payload, _| got.push((ty, payload)));
        assert_eq!(got.len(), 2);
        assert_eq!(got[0], (1, b"hi".to_vec()));
        assert_eq!(got[1], (2, vec![0xAA, 0xBB, 0xCC]));
    }
}
