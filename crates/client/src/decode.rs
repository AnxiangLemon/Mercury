use async_compression::tokio::bufread::{
    BrotliDecoder, DeflateDecoder, GzipDecoder, ZlibDecoder, ZstdDecoder,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use encoding_rs::{Encoding, GB18030};
use futures_util::TryStreamExt;
use mercury_core::Context;
use serde_json::{Value, json};
use std::io::{self, Cursor};
use tokio::io::{AsyncRead, AsyncReadExt, BufReader};
use tokio_util::io::StreamReader;

const RAW_LIMIT: usize = 2 << 20;
const DECODED_LIMIT: usize = 10 << 20;
const EVENT_LIMIT: usize = 8 << 20;

type Reader<'a> = Box<dyn AsyncRead + Unpin + Send + 'a>;

// HTTP deflate is usually zlib-wrapped. A few servers send a raw deflate stream.
async fn decoder<'a>(mut source: Reader<'a>, encoding: &str) -> io::Result<Reader<'a>> {
    let mut depth = 0;
    for name in encoding
        .to_ascii_lowercase()
        .split(',')
        .rev()
        .map(str::trim)
    {
        if matches!(name, "" | "identity") {
            continue;
        }
        depth += 1;
        if depth > 4 {
            return Err(io::Error::other("压缩层数过多"));
        }
        let mut input = BufReader::new(source);
        source = match name {
            "gzip" | "x-gzip" => {
                let mut decoder = GzipDecoder::new(input);
                decoder.multiple_members(true);
                Box::new(decoder)
            }
            "br" => Box::new(BrotliDecoder::new(input)),
            "zstd" => {
                let mut decoder = ZstdDecoder::with_params(
                    input,
                    &[async_compression::zstd::DParameter::window_log_max(24)],
                );
                decoder.multiple_members(true);
                Box::new(decoder)
            }
            "deflate" => {
                let mut prefix = [0; 2];
                input.read_exact(&mut prefix).await?;
                let zlib = prefix[0] & 15 == 8 && u16::from_be_bytes(prefix).is_multiple_of(31);
                let reader = BufReader::new(Cursor::new(prefix).chain(input));
                if zlib {
                    Box::new(ZlibDecoder::new(reader))
                } else {
                    Box::new(DeflateDecoder::new(reader))
                }
            }
            _ => return Err(io::Error::other(format!("不支持 Content-Encoding：{name}"))),
        };
    }
    Ok(source)
}

pub async fn decompress(data: &[u8], coding: &str, limit: usize) -> io::Result<Vec<u8>> {
    let reader = decoder(Box::new(data), coding).await?;
    let mut decoded = vec![];
    let n = limit as u64 + 1;
    if let Err(e) = reader.take(n).read_to_end(&mut decoded).await {
        if !coding.trim().eq_ignore_ascii_case("deflate") {
            return Err(e);
        }
        // Some raw payloads coincidentally begin with a zlib header.
        decoded.clear();
        DeflateDecoder::new(data)
            .take(n)
            .read_to_end(&mut decoded)
            .await?;
    }
    Ok(decoded)
}

pub async fn body(
    mut response: reqwest::Response,
    coding: &str,
    out: &mut Value,
) -> Result<Vec<u8>, String> {
    let mut raw = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("读取响应失败：{}", e.without_url()))?
    {
        let n = chunk.len().min(RAW_LIMIT - raw.len());
        raw.extend_from_slice(&chunk[..n]);
        if n != chunk.len() {
            out["truncated"] = Value::Bool(true);
            break;
        }
    }
    if coding.is_empty() || coding.eq_ignore_ascii_case("identity") || raw.is_empty() {
        return Ok(raw);
    }
    match decompress(&raw, coding, DECODED_LIMIT).await {
        Ok(mut data) => {
            if data.len() > DECODED_LIMIT {
                out["decompressedTruncated"] = Value::Bool(true);
                data.truncate(DECODED_LIMIT);
            }
            Ok(data)
        }
        Err(e) => {
            // Keep the exact bytes available to the hex view even for an invalid stream.
            out["decodeError"] = Value::String(e.to_string());
            Ok(raw)
        }
    }
}

fn text(data: &[u8], content_type: &str) -> Option<(String, String)> {
    if data.is_empty() {
        return None;
    }
    if let Some((encoding, skip)) = Encoding::for_bom(data) {
        let (s, _) = encoding.decode_without_bom_handling(&data[skip..]);
        return Some((s.into_owned(), encoding.name().to_ascii_lowercase()));
    }
    if let Ok(mime) = content_type.parse::<mime::Mime>()
        && let Some(label) = mime.get_param(mime::CHARSET)
        && let Some(encoding) = Encoding::for_label(label.as_str().as_bytes())
    {
        let (s, _) = encoding.decode_without_bom_handling(data);
        return Some((s.into_owned(), label.as_str().to_ascii_lowercase()));
    }
    if let Ok(s) = std::str::from_utf8(data) {
        return Some((s.into(), "utf-8".into()));
    }
    if data.iter().take(512).any(|&b| b == 0) {
        return None;
    }
    let s = GB18030.decode_without_bom_handling_and_without_replacement(data)?;
    Some((s.into_owned(), "gb18030".into()))
}

pub fn present(out: &mut Value, mut data: Vec<u8>, content_type: &str, stream: bool) {
    if stream && data.len() > RAW_LIMIT {
        data.truncate(RAW_LIMIT);
        out["truncated"] = Value::Bool(true);
    }
    out["size"] = json!(data.len());
    let (body, charset) = text(&data, content_type).unwrap_or_default();
    if body.as_bytes() != data {
        out["bodyBase64"] = Value::String(STANDARD.encode(data));
    }
    out["charset"] = Value::String(charset);
    out["body"] = Value::String(body);
}

#[derive(Default)]
pub(super) struct Event {
    pub(super) count: usize,
    pub(super) bytes: usize,
    id: String,
    kind: String,
    data: String,
}

impl Event {
    fn line(&mut self, line: &str, ctx: &Context, request_id: &str) -> Result<(), String> {
        if line.is_empty() {
            // Only a data field dispatches an event. The ID carries across events.
            if self.data.pop().is_some() {
                self.count += 1;
                self.bytes += self.data.len();
                ctx.emit(
                    "request-stream",
                    json!({
                        "requestId": request_id, "type": "event", "at": crate::now_ms(),
                        "event": self.kind, "id": self.id, "data": self.data, "bytes": self.data.len(),
                    }),
                );
                self.data.clear();
            }
            self.kind.clear();
            return Ok(());
        }
        let (field, raw) = line.split_once(':').unwrap_or((line, ""));
        let value = raw.strip_prefix(' ').unwrap_or(raw);
        match field {
            "data" => {
                if self.data.len() + value.len() > EVENT_LIMIT {
                    return Err("SSE 事件超过 8 MiB".into());
                }
                self.data.push_str(value);
                self.data.push('\n');
            }
            "event" => self.kind = value.into(),
            "id" if !value.contains('\0') => self.id = value.into(),
            _ => {}
        }
        Ok(())
    }
}

pub async fn stream(
    response: reqwest::Response,
    coding: &str,
    raw: &mut Vec<u8>,
    ctx: &Context,
    request_id: &str,
    event: &mut Event,
) -> Result<(), String> {
    let bytes = response
        .bytes_stream()
        .map_err(|e| io::Error::other(e.without_url()));
    let mut source = decoder(Box::new(StreamReader::new(bytes)), coding)
        .await
        .map_err(|e| e.to_string())?;
    let mut buf = [0; 8192];
    let mut pending = vec![];
    let mut cr = false;
    let mut first = true;
    loop {
        let n = source.read(&mut buf).await.map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        let keep = (RAW_LIMIT + 1 - raw.len()).min(n);
        raw.extend_from_slice(&buf[..keep]);
        for &b in &buf[..n] {
            if !(cr && b == b'\n') {
                if matches!(b, b'\n' | b'\r') {
                    let line = String::from_utf8_lossy(&pending);
                    let line = if first {
                        line.trim_start_matches('\u{feff}')
                    } else {
                        line.as_ref()
                    };
                    first = false;
                    event.line(line, ctx, request_id)?;
                    pending.clear();
                } else {
                    if pending.len() >= EVENT_LIMIT {
                        return Err("SSE 单行超过 8 MiB".into());
                    }
                    pending.push(b);
                }
            }
            cr = b == b'\r';
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{
        Compression,
        write::{DeflateEncoder, GzEncoder, ZlibEncoder},
    };
    use std::io::Write;

    #[tokio::test]
    async fn both_deflate_variants_and_layer_order() {
        let input = b"mercury client data";
        let mut wrapped = ZlibEncoder::new(vec![], Compression::default());
        let mut raw = DeflateEncoder::new(vec![], Compression::default());
        wrapped.write_all(input).unwrap();
        raw.write_all(input).unwrap();
        for payload in [wrapped.finish().unwrap(), raw.finish().unwrap()] {
            assert_eq!(decompress(&payload, "Deflate", 500).await.unwrap(), input);
            let mut outer = GzEncoder::new(vec![], Compression::default());
            outer.write_all(&payload).unwrap();
            let layers = outer.finish().unwrap();
            assert_eq!(
                decompress(&layers, "deflate, gzip", 500).await.unwrap(),
                input
            );
            assert_eq!(
                decompress(&layers, "deflate, gzip", 3).await.unwrap().len(),
                4
            );
        }
    }

    #[tokio::test]
    async fn consecutive_gzip_members_and_zstd_frames_obey_one_limit() {
        use async_compression::tokio::bufread::ZstdEncoder;
        let mut gzip = Vec::new();
        let mut zstd = Vec::new();
        for row in [b"first\n".as_slice(), b"second\n"] {
            let mut member = GzEncoder::new(&mut gzip, Compression::default());
            member.write_all(row).unwrap();
            member.finish().unwrap();
            ZstdEncoder::new(row).read_to_end(&mut zstd).await.unwrap();
        }
        for (coding, raw) in [("gzip", &gzip), ("x-gzip", &gzip), ("zstd", &zstd)] {
            assert_eq!(
                decompress(raw, coding, 128).await.unwrap(),
                b"first\nsecond\n"
            );
            assert_eq!(decompress(raw, coding, 7).await.unwrap(), b"first\nse");
        }
    }

    #[test]
    fn bom_takes_priority_and_original_bytes_remain_available() {
        let mut out = json!({});
        let data = vec![255, 254, 65, 0, 66, 0];
        present(&mut out, data.clone(), "text/plain; charset=utf-8", false);
        assert_eq!(out["charset"], "utf-16le");
        assert_eq!(out["body"], "AB");
        assert_eq!(out["bodyBase64"], STANDARD.encode(data));
        let mut out = json!({});
        present(
            &mut out,
            vec![b'a'; RAW_LIMIT + 4],
            "text/event-stream",
            true,
        );
        assert_eq!(out["truncated"], true);
        assert_eq!(out["size"], RAW_LIMIT);
    }

    #[tokio::test]
    async fn brotli_and_zstd_decode_with_limits() {
        use async_compression::tokio::bufread::{BrotliEncoder, ZstdEncoder};
        let input = b"hello from Mercury";
        let mut br = Vec::new();
        let mut zstd = Vec::new();
        BrotliEncoder::new(input.as_slice())
            .read_to_end(&mut br)
            .await
            .unwrap();
        ZstdEncoder::new(input.as_slice())
            .read_to_end(&mut zstd)
            .await
            .unwrap();
        for (coding, raw) in [("br", br), ("zstd", zstd)] {
            assert_eq!(decompress(&raw, coding, 128).await.unwrap(), input);
            assert_eq!(decompress(&raw, coding, 5).await.unwrap(), b"hello ");
        }
    }
}
