use crate::types::{WsFrame, is_binary_body};
use chrono::Utc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const MAX_CAPTURED_WS_FRAME_BYTES: usize = 4 << 20;
const MAX_DEFLATE_SCAN_BYTES: usize = 32 << 20;

/// Negotiated RFC 7692 `permessage-deflate` parameters from the 101 response.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WsDeflateConfig {
    pub enabled: bool,
    pub client_no_context_takeover: bool,
    pub server_no_context_takeover: bool,
}

impl WsDeflateConfig {
    pub fn from_response_headers(headers: &http::HeaderMap) -> Self {
        let mut extensions = Vec::new();
        for value in headers.get_all("sec-websocket-extensions") {
            let Ok(line) = value.to_str() else {
                return Self::default();
            };
            for ext in line.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                extensions.push(ext);
            }
        }
        // Only decode when permessage-deflate is the sole negotiated framing extension.
        let [ext] = extensions.as_slice() else {
            return Self::default();
        };
        let mut parts = ext.split(';').map(str::trim);
        if !parts
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case("permessage-deflate"))
        {
            return Self::default();
        }
        let mut cfg = Self {
            enabled: true,
            ..Self::default()
        };
        for param in parts {
            let key = param.split('=').next().unwrap_or("").trim();
            if key.eq_ignore_ascii_case("client_no_context_takeover") {
                cfg.client_no_context_takeover = true;
            } else if key.eq_ignore_ascii_case("server_no_context_takeover") {
                cfg.server_no_context_takeover = true;
            }
        }
        cfg
    }
}

/// Relay upgraded WebSocket streams byte-for-byte in both directions while tapping every RFC 6455 frame.
pub async fn relay_websocket<C, S, F>(client: C, server: S, on_frame: F)
where
    C: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    F: Fn(WsFrame) + Send + Sync + 'static,
{
    relay_websocket_with_deflate(client, server, WsDeflateConfig::default(), on_frame).await;
}

/// Relay upgraded WebSocket streams untouched while optionally decoding RFC 7692 frames for capture.
pub async fn relay_websocket_with_deflate<C, S, F>(
    client: C,
    server: S,
    deflate: WsDeflateConfig,
    on_frame: F,
) where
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
        let mut parser = WsStreamParser::with_deflate(true, deflate);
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
                    parser.feed(slice, |frame_type, payload, size, truncated| {
                        let idx = cnt1.fetch_add(1, Ordering::Relaxed) + 1;
                        cb1(build_ws_frame(
                            idx, frame_type, true, payload, size, truncated,
                        ));
                    });
                }
            }
        }
    };

    let cb2 = cb;
    let cnt2 = counter;
    let s2c = async move {
        let mut parser = WsStreamParser::with_deflate(false, deflate);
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
                    parser.feed(slice, |frame_type, payload, size, truncated| {
                        let idx = cnt2.fetch_add(1, Ordering::Relaxed) + 1;
                        cb2(build_ws_frame(
                            idx, frame_type, false, payload, size, truncated,
                        ));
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
    truncated: bool,
) -> WsFrame {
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

struct Inflater {
    decompress: flate2::Decompress,
    no_context_takeover: bool,
    message_decoded: usize,
    failed: bool,
}

impl Inflater {
    fn new(no_context_takeover: bool) -> Self {
        Self {
            decompress: flate2::Decompress::new(false),
            no_context_takeover,
            message_decoded: 0,
            failed: false,
        }
    }

    fn begin_message(&mut self) {
        self.message_decoded = 0;
    }

    fn feed_chunk(
        &mut self,
        mut input: &[u8],
        flush: flate2::FlushDecompress,
        out: &mut Vec<u8>,
        truncated: &mut bool,
    ) -> bool {
        if self.failed {
            *truncated = true;
            return false;
        }
        let mut scratch = [0u8; 8192];
        loop {
            let before_in = self.decompress.total_in();
            let before_out = self.decompress.total_out();
            let status = match self.decompress.decompress(input, &mut scratch, flush) {
                Ok(status) => status,
                Err(_) => {
                    self.failed = true;
                    *truncated = true;
                    return false;
                }
            };
            let consumed = (self.decompress.total_in() - before_in) as usize;
            let produced = (self.decompress.total_out() - before_out) as usize;
            input = &input[consumed..];
            if produced > 0 {
                let room = MAX_CAPTURED_WS_FRAME_BYTES.saturating_sub(out.len());
                let take = produced.min(room);
                out.extend_from_slice(&scratch[..take]);
                if take < produced {
                    *truncated = true;
                }
                self.message_decoded = self.message_decoded.saturating_add(produced);
                if self.message_decoded > MAX_DEFLATE_SCAN_BYTES {
                    // Bound CPU per message on extreme compression ratios.
                    self.failed = true;
                    *truncated = true;
                    return false;
                }
            }
            if input.is_empty() && produced < scratch.len() {
                break;
            }
            if consumed == 0 && produced == 0 {
                if matches!(status, flate2::Status::BufError | flate2::Status::Ok)
                    && !input.is_empty()
                {
                    self.failed = true;
                    *truncated = true;
                    return false;
                }
                break;
            }
        }
        true
    }

    fn finish_message(&mut self, out: &mut Vec<u8>, truncated: &mut bool) {
        if self.feed_chunk(
            &[0x00, 0x00, 0xff, 0xff],
            flate2::FlushDecompress::Sync,
            out,
            truncated,
        ) && self.no_context_takeover
        {
            self.decompress.reset(false);
        }
    }
}

/// Incremental RFC 6455 frame parser that handles partial reads, masking, fragmented messages,
/// and optional RFC 7692 `permessage-deflate` payload decompression.
#[derive(Default)]
struct WsStreamParser {
    header: Vec<u8>,
    current: Option<FrameState>,
    message: Vec<u8>,
    opcode: Option<u8>,
    compressed: bool,
    truncated: bool,
    inflater: Option<Inflater>,
    // Count all data fragments on the wire, without retaining the tail or control frames.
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
    #[cfg(test)]
    fn new(_from_client: bool) -> Self {
        Self::default()
    }

    fn with_deflate(from_client: bool, deflate: WsDeflateConfig) -> Self {
        let inflater = deflate.enabled.then(|| {
            let no_takeover = if from_client {
                deflate.client_no_context_takeover
            } else {
                deflate.server_no_context_takeover
            };
            Inflater::new(no_takeover)
        });
        Self {
            inflater,
            ..Self::default()
        }
    }

    fn feed(&mut self, mut input: &[u8], mut emit: impl FnMut(i32, Vec<u8>, usize, bool)) {
        let mut unmask_buf = [0u8; 8192];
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
                let rsv1 = self.header[0] & 0x40 != 0;
                if matches!(opcode, 1 | 2) {
                    self.opcode = Some(opcode);
                    self.message.clear();
                    self.message_size = 0;
                    self.truncated = false;
                    self.compressed = false;
                    if rsv1 && let Some(inflater) = self.inflater.as_mut() {
                        if inflater.failed {
                            self.truncated = true;
                        } else {
                            inflater.begin_message();
                            self.compressed = true;
                        }
                    }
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
                if self.compressed {
                    if let Some(inflater) = self.inflater.as_mut()
                        && !inflater.failed
                    {
                        if part.mask == [0; 4] {
                            inflater.feed_chunk(
                                &input[..count],
                                flate2::FlushDecompress::None,
                                &mut self.message,
                                &mut self.truncated,
                            );
                        } else {
                            let mut pos = 0;
                            while pos < count && !inflater.failed {
                                let chunk = (count - pos).min(unmask_buf.len());
                                for (i, b) in input[pos..pos + chunk].iter().enumerate() {
                                    unmask_buf[i] = b ^ part.mask[(part.offset + pos + i) & 3];
                                }
                                inflater.feed_chunk(
                                    &unmask_buf[..chunk],
                                    flate2::FlushDecompress::None,
                                    &mut self.message,
                                    &mut self.truncated,
                                );
                                pos += chunk;
                            }
                        }
                    } else {
                        self.truncated = true;
                    }
                } else {
                    let take = count.min(MAX_CAPTURED_WS_FRAME_BYTES - self.message.len());
                    self.message.extend(
                        input[..take]
                            .iter()
                            .enumerate()
                            .map(|(i, b)| b ^ part.mask[(part.offset + i) & 3]),
                    );
                    if take < count {
                        self.truncated = true;
                    }
                }
                self.message_size = self.message_size.saturating_add(count);
                part.offset = (part.offset + (count & 3)) & 3;
            }
            input = &input[count..];
            part.remaining -= count as u64;
            if part.remaining == 0 {
                let complete = part.data && part.fin;
                self.current = None;
                if complete && let Some(opcode) = self.opcode.take() {
                    if self.compressed
                        && let Some(inflater) = self.inflater.as_mut()
                    {
                        inflater.finish_message(&mut self.message, &mut self.truncated);
                    }
                    let truncated = self.truncated;
                    self.compressed = false;
                    self.truncated = false;
                    emit(
                        i32::from(opcode),
                        std::mem::take(&mut self.message),
                        self.message_size,
                        truncated,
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
        let mut record =
            |_, message: Vec<u8>, size, truncated| seen.push((message.len(), size, truncated));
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
        assert_eq!(
            seen,
            [(MAX_CAPTURED_WS_FRAME_BYTES, wire, true), (0, 0, false)]
        );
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
        parser.feed(&combined, |ty, payload, _, _| got.push((ty, payload)));
        assert_eq!(got.len(), 2);
        assert_eq!(got[0], (1, b"hi".to_vec()));
        assert_eq!(got[1], (2, vec![0xAA, 0xBB, 0xCC]));
    }
}
