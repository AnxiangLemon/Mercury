use crate::types::{WsFrame, is_binary_body};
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
                    parser.feed(slice, |frame_type, payload, size| {
                        let idx = cnt1.fetch_add(1, Ordering::Relaxed) + 1;
                        cb1(build_ws_frame(idx, frame_type, true, payload, size));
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
                    parser.feed(slice, |frame_type, payload, size| {
                        let idx = cnt2.fetch_add(1, Ordering::Relaxed) + 1;
                        cb2(build_ws_frame(idx, frame_type, false, payload, size));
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
    size: usize,
) -> WsFrame {
    let truncated = payload.len() < size;
    let binary = frame_type == 2 || is_binary_body(&payload);
    let text = if !binary {
        String::from_utf8_lossy(&payload).into_owned()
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
        // The detail/page APIs derive hex from the retained bytes on demand.
        content_hex: String::new(),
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
    // Count all data fragments, without retaining the tail or control frames.
    message_size: usize,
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

    fn feed(&mut self, mut input: &[u8], mut emit: impl FnMut(i32, Vec<u8>, usize)) {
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
                    self.message_size = 0;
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
                self.message_size = self.message_size.saturating_add(count);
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
                        self.message_size,
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn relay_counts_fragmented_payload_even_after_preview_is_full() {
        let (mut client, a) = tokio::io::duplex(8192);
        let (b, mut server) = tokio::io::duplex(8192);
        let (tx, mut received) = tokio::sync::mpsc::unbounded_channel();
        let relay = tokio::spawn(relay_websocket(a, b, move |frame| {
            tx.send(frame).unwrap();
        }));
        // A ping interleaved between fragments must not count toward the data message.
        let mut wire = vec![0x02, 127];
        wire.extend_from_slice(&(MAX_CAPTURED_WS_FRAME_BYTES as u64).to_be_bytes());
        wire.resize(wire.len() + MAX_CAPTURED_WS_FRAME_BYTES, 42);
        wire.extend([0x89, 1, 7, 0x80, 3, 1, 2, 3, 0x81, 1, b'x']);
        let mut forwarded = vec![0; wire.len()];
        let (send, read) = tokio::join!(server.write_all(&wire), client.read_exact(&mut forwarded));
        send.unwrap();
        read.unwrap();
        assert_eq!(wire, forwarded);
        server.shutdown().await.unwrap();
        client.shutdown().await.unwrap();
        relay.await.unwrap();
        let big = received.recv().await.unwrap();
        assert_eq!(big.size, MAX_CAPTURED_WS_FRAME_BYTES + 3);
        assert_eq!(big.content_raw.len(), MAX_CAPTURED_WS_FRAME_BYTES);
        assert!(big.truncated);
        let next = received.recv().await.unwrap();
        assert_eq!(next.size, 1);
        assert!(!next.truncated);
        assert_eq!(next.text, "x");
        assert!(received.recv().await.is_none());
    }

    #[test]
    fn large_frame_skips_tail_and_resumes_at_next_header() {
        let mut parser = WsStreamParser::new(false);
        let mut seen = Vec::new();
        let mut record = |_, message: Vec<u8>, size| seen.push((message.len(), size));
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
        assert_eq!(seen, [(MAX_CAPTURED_WS_FRAME_BYTES, wire), (0, 0)]);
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
