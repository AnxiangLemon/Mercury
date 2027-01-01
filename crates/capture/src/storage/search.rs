use crate::storage::CaptureStore;
use crate::types::CaptureRequest;
use chrono::{DateTime, Utc};
use regex::bytes::Regex as BytesRegex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use tokio_util::sync::CancellationToken;

const MAX_SEARCH_HITS: usize = 2000;
const DEFAULT_HIT_LIMIT: usize = 500;
pub(crate) const MAX_DECODED_BODY_BYTES: usize = 32 << 20;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SearchQuery {
    pub query: String,
    pub mode: String, // "text" | "regex" | "hex"
    pub case_sensitive: bool,
    pub scopes: Vec<String>, // url | reqHeader | respHeader | reqBody | respBody | ws
    pub limit: usize,
    #[serde(skip)]
    pub skip_headers: HashSet<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchMatch {
    pub scope: String,
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub index: usize,
    pub offset: i64,
    pub before: String,
    pub r#match: String,
    pub after: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub id: String,
    pub seq: i64,
    /// Imported snapshots can reuse both the session ID and its sequence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<DateTime<Utc>>,
    pub method: String,
    pub url: String,
    pub status_code: i32,
    pub app_name: String,
    pub matches: Vec<SearchMatch>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub hits: Vec<SearchHit>,
    pub scanned: usize,
    pub total: usize,
    pub truncated: bool,
    pub failed: usize,
}

fn is_zero_usize(v: &usize) -> bool {
    *v == 0
}

enum Matcher {
    BytesExact(Vec<u8>),
    AsciiInsensitive(Vec<u8>),
    Regex(BytesRegex),
}

impl Matcher {
    fn compile(q: &SearchQuery) -> Result<Self, String> {
        if q.query.is_empty() {
            return Err("搜索内容为空".into());
        }
        match q.mode.as_str() {
            "regex" => {
                let expr = if q.case_sensitive {
                    q.query.clone()
                } else {
                    format!("(?i){}", q.query)
                };
                let re = BytesRegex::new(&expr).map_err(|e| format!("正则无效: {e}"))?;
                if re.is_match(&[]) {
                    return Err("正则会匹配空内容，请写得更具体".into());
                }
                Ok(Self::Regex(re))
            }
            "hex" => {
                let compact: String = q.query.chars().filter(|c| !c.is_whitespace()).collect();
                let raw = hex::decode(&compact).map_err(|_| "Hex 无效".to_owned())?;
                if raw.is_empty() {
                    return Err("Hex 无效".into());
                }
                Ok(Self::BytesExact(raw))
            }
            "" | "text" => {
                if q.case_sensitive {
                    Ok(Self::BytesExact(q.query.as_bytes().to_vec()))
                } else {
                    Ok(Self::AsciiInsensitive(
                        q.query
                            .as_bytes()
                            .iter()
                            .map(|b| b.to_ascii_lowercase())
                            .collect(),
                    ))
                }
            }
            other => Err(format!("未知搜索方式: {other}")),
        }
    }

    fn find(&self, data: &[u8]) -> Option<(usize, usize)> {
        match self {
            Self::BytesExact(needle) => {
                if needle.is_empty() || data.len() < needle.len() {
                    return None;
                }
                data.windows(needle.len())
                    .position(|w| w == needle.as_slice())
                    .map(|i| (i, i + needle.len()))
            }
            Self::AsciiInsensitive(needle) => {
                if needle.is_empty() || data.len() < needle.len() {
                    return None;
                }
                data.windows(needle.len())
                    .position(|w| {
                        w.iter()
                            .zip(needle.iter())
                            .all(|(a, b)| a.to_ascii_lowercase() == *b)
                    })
                    .map(|i| (i, i + needle.len()))
            }
            Self::Regex(re) => re.find(data).map(|m| (m.start(), m.end())),
        }
    }
}

pub fn search_captures(
    store: &CaptureStore,
    query: &SearchQuery,
    cancel: &CancellationToken,
) -> Result<SearchResult, String> {
    let matcher = Matcher::compile(query)?;
    let limit = if query.limit == 0 {
        DEFAULT_HIT_LIMIT
    } else {
        query.limit.min(MAX_SEARCH_HITS)
    };
    let scopes: HashSet<&str> = if query.scopes.is_empty() {
        [
            "url",
            "reqHeader",
            "respHeader",
            "reqBody",
            "respBody",
            "ws",
        ]
        .into_iter()
        .collect()
    } else {
        query.scopes.iter().map(String::as_str).collect()
    };

    let summaries = store.list_summaries();
    let total = summaries.len();
    let mut result = SearchResult {
        hits: Vec::new(),
        scanned: 0,
        total,
        truncated: false,
        failed: 0,
    };

    for summary in summaries.iter().rev() {
        if cancel.is_cancelled() {
            break;
        }
        result.scanned += 1;
        let Some(req) = store.get_raw_session(&summary.id) else {
            continue;
        };
        let mut matches = Vec::new();
        let mut had_error = false;

        if scopes.contains("url")
            && let Some((s, e)) = matcher.find(req.url.as_bytes())
        {
            matches.push(build_match(
                "url",
                0,
                req.url.as_bytes(),
                s,
                e,
                query.mode == "hex",
            ));
        }

        if scopes.contains("reqHeader")
            && let Some(m) = search_headers(
                "reqHeader",
                &req.headers,
                &query.skip_headers,
                &matcher,
                query.mode == "hex",
            )
        {
            matches.push(m);
        }

        if scopes.contains("respHeader")
            && let Some(m) = search_headers(
                "respHeader",
                &req.response_headers,
                &query.skip_headers,
                &matcher,
                query.mode == "hex",
            )
        {
            matches.push(m);
        }

        if scopes.contains("reqBody") {
            match search_body(store, &req, false, &matcher, query.mode == "hex") {
                Ok(Some(m)) => matches.push(m),
                Ok(None) => {}
                Err(()) => had_error = true,
            }
        }

        if scopes.contains("respBody") {
            match search_body(store, &req, true, &matcher, query.mode == "hex") {
                Ok(Some(m)) => matches.push(m),
                Ok(None) => {}
                Err(()) => had_error = true,
            }
        }

        if scopes.contains("ws") {
            for frame in &req.ws_messages {
                let data = if !frame.content_raw.is_empty() {
                    frame.content_raw.as_slice()
                } else {
                    frame.text.as_bytes()
                };
                if let Some((s, e)) = matcher.find(data) {
                    matches.push(build_match(
                        "ws",
                        frame.index,
                        data,
                        s,
                        e,
                        query.mode == "hex",
                    ));
                    break;
                }
            }
        }

        if had_error {
            result.failed += 1;
        }
        if !matches.is_empty() {
            result.hits.push(SearchHit {
                id: req.id,
                seq: req.seq,
                timestamp: Some(req.timestamp),
                method: req.method,
                url: req.url,
                status_code: req.status_code,
                app_name: req.app_name,
                matches,
            });
            if result.hits.len() >= limit {
                result.truncated = true;
                break;
            }
        }
    }

    Ok(result)
}

fn search_headers(
    scope: &str,
    headers: &BTreeMap<String, String>,
    skip: &HashSet<String>,
    matcher: &Matcher,
    as_hex: bool,
) -> Option<SearchMatch> {
    let mut joined = String::new();
    for (k, v) in headers {
        if skip.contains(&k.to_ascii_lowercase()) {
            continue;
        }
        joined.push_str(k);
        joined.push_str(": ");
        joined.push_str(v);
        joined.push('\n');
    }
    let bytes = joined.as_bytes();
    matcher
        .find(bytes)
        .map(|(s, e)| build_match(scope, 0, bytes, s, e, as_hex))
}

fn search_body(
    store: &CaptureStore,
    req: &CaptureRequest,
    response: bool,
    matcher: &Matcher,
    as_hex: bool,
) -> Result<Option<SearchMatch>, ()> {
    let raw = store.read_full_body(req, response).map_err(|_| ())?;
    if raw.is_empty() {
        return Ok(None);
    }
    // Stored captures preserve the original headers even after decoding.
    // Older snapshots may still carry complete content-encoded wire bytes.
    let (headers, try_decode) = if response {
        (
            &req.response_headers,
            !req.response_body_decoded
                && !req.response_body_truncated
                && !req.response_body_decode_failed,
        )
    } else {
        (
            &req.headers,
            !req.request_body_decoded
                && !req.request_body_truncated
                && !req.request_body_decode_failed,
        )
    };
    let decoded = if try_decode {
        maybe_decompress_for_search(&raw, headers)
    } else {
        None
    };
    let target = decoded.as_deref().unwrap_or(&raw);
    let scope = if response { "respBody" } else { "reqBody" };
    Ok(matcher
        .find(target)
        .map(|(s, e)| build_match(scope, 0, target, s, e, as_hex)))
}

/// Editing requires an entire decoded message. Search previews may end at their
/// byte budget, but forwarding that prefix would silently discard the suffix.
pub(crate) fn decode_for_edit(
    raw: &[u8],
    headers: &BTreeMap<String, String>,
    limit: usize,
) -> Result<Vec<u8>, String> {
    match decode_limited(raw, headers, limit)? {
        Some((_, true)) => Err("解压正文超过编辑上限".into()),
        Some((decoded, false)) => Ok(decoded),
        None if raw.len() <= limit => Ok(raw.to_vec()),
        None => Err("正文超过编辑上限".into()),
    }
}

/// None means identity. The flag reports whether the decoded prefix is incomplete.
pub(crate) fn decode_for_capture(
    raw: &[u8],
    headers: &BTreeMap<String, String>,
) -> Result<Option<(Vec<u8>, bool)>, String> {
    decode_limited(raw, headers, MAX_DECODED_BODY_BYTES)
}

fn decode_limited(
    raw: &[u8],
    headers: &BTreeMap<String, String>,
    limit: usize,
) -> Result<Option<(Vec<u8>, bool)>, String> {
    let mut encodings = headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("content-encoding"))
        .map(|(_, v)| v.trim().to_ascii_lowercase());
    let Some(encoding) = encodings.next() else {
        return Ok(None);
    };
    if encodings.next().is_some() || encoding.contains(',') {
        return Err("不支持组合内容编码".into());
    }
    let read_prefix = |reader: &mut dyn Read| -> Result<(Vec<u8>, bool), String> {
        let mut decoded = Vec::new();
        reader
            .take(limit as u64)
            .read_to_end(&mut decoded)
            .map_err(|e| format!("正文解压失败：{e}"))?;
        // Probe one byte separately so an exact fit still checks the trailer,
        // without growing the full output allocation for the extra byte.
        let truncated = reader
            .read(&mut [0])
            .map_err(|e| format!("正文解压失败：{e}"))?
            != 0;
        Ok((decoded, truncated))
    };
    let decoded = match encoding.as_str() {
        "identity" => return Ok(None),
        "gzip" | "x-gzip" => read_prefix(&mut flate2::read::MultiGzDecoder::new(raw))?,
        "br" => {
            let mut reader = brotli::Decompressor::new(raw, 4096);
            let (decoded, truncated) = read_prefix(&mut reader)?;
            if !truncated && (!reader.get_ref().is_empty() || reader.read(&mut [0]).is_err()) {
                return Err("Brotli 正文尾部数据异常".into());
            }
            (decoded, truncated)
        }
        "zstd" => {
            let mut reader = zstd::stream::Decoder::new(raw).map_err(|e| e.to_string())?;
            reader.window_log_max(25).map_err(|e| e.to_string())?;
            read_prefix(&mut reader)?
        }
        "deflate" => decode_deflate(raw, limit)?,
        _ => return Err("不支持此内容编码".into()),
    };
    Ok(Some(decoded))
}

fn decode_deflate(raw: &[u8], limit: usize) -> Result<(Vec<u8>, bool), String> {
    // Accept the legacy raw variant too, but never retry a broken zlib trailer
    // as raw deflate. The Read adapter alone can report EOF on a partial stream.
    let zlib = raw.len() >= 2
        && raw[0] & 0x0f == 8
        && raw[0] >> 4 <= 7
        && u16::from_be_bytes([raw[0], raw[1]]).is_multiple_of(31);
    let mut decoder = flate2::Decompress::new(zlib);
    let mut buf = [0; 8192];
    let mut out = Vec::new();
    loop {
        let offset = decoder.total_in() as usize;
        let remaining = limit - out.len();
        let probe = buf.len().min(remaining.saturating_add(1));
        let status = decoder
            .decompress(
                &raw[offset..],
                &mut buf[..probe],
                flate2::FlushDecompress::None,
            )
            .map_err(|e| format!("正文解压失败：{e}"))?;
        let len = decoder.total_out() as usize;
        if len > limit {
            out.extend_from_slice(&buf[..remaining]);
            return Ok((out, true));
        }
        if len == out.len()
            && decoder.total_in() as usize == offset
            && status != flate2::Status::StreamEnd
        {
            return Err("Deflate 正文不完整".into());
        }
        out.extend_from_slice(&buf[..len - out.len()]);
        if status == flate2::Status::StreamEnd {
            if decoder.total_in() as usize != raw.len() {
                return Err("Deflate 正文尾部数据异常".into());
            }
            return Ok((out, false));
        }
    }
}

pub fn maybe_decompress_for_search(
    raw: &[u8],
    headers: &BTreeMap<String, String>,
) -> Option<Vec<u8>> {
    decode_for_capture(raw, headers)
        .ok()?
        .map(|(bytes, _)| bytes)
}

fn build_match(
    scope: &str,
    index: usize,
    data: &[u8],
    start: usize,
    end: usize,
    as_hex: bool,
) -> SearchMatch {
    let ctx_len = 32;
    let b_start = start.saturating_sub(ctx_len);
    let a_end = (end + ctx_len).min(data.len());
    let (before, matched, after) = if as_hex {
        (
            hex::encode(&data[b_start..start]),
            hex::encode(&data[start..end]),
            hex::encode(&data[end..a_end]),
        )
    } else {
        (
            String::from_utf8_lossy(&data[b_start..start]).into_owned(),
            String::from_utf8_lossy(&data[start..end]).into_owned(),
            String::from_utf8_lossy(&data[end..a_end]).into_owned(),
        )
    };
    SearchMatch {
        scope: scope.to_owned(),
        index,
        offset: start as i64,
        before,
        r#match: matched,
        after,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn search_carries_the_same_timestamp_as_the_session_summary() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(mercury_core::Context::new(dir.path().into()));
        let summary = store
            .upsert(CaptureRequest {
                id: "snapshot".into(),
                seq: 17,
                timestamp: "2026-01-01T00:00:00.123456789Z".parse().unwrap(),
                url: "https://capture.invalid/ABC".into(),
                ..Default::default()
            })
            .unwrap();
        let query = SearchQuery {
            query: "ABC".into(),
            scopes: vec!["url".into()],
            ..Default::default()
        };
        let result = search_captures(&store, &query, &CancellationToken::new()).unwrap();
        let mut hit = serde_json::to_value(&result.hits[0]).unwrap();
        assert_eq!(hit["timestamp"], serde_json::json!(summary.timestamp));
        hit.as_object_mut().unwrap().remove("timestamp");
        assert!(serde_json::from_value::<SearchHit>(hit).is_ok());
    }

    fn compressed(encoding: &str, input: &[u8]) -> Vec<u8> {
        use flate2::write::{DeflateEncoder, GzEncoder, ZlibEncoder};
        let mut data = Vec::new();
        match encoding {
            "gzip" => {
                let mut enc = GzEncoder::new(&mut data, flate2::Compression::fast());
                enc.write_all(input).unwrap();
                enc.finish().unwrap();
            }
            "br" => {
                let mut enc = brotli::CompressorWriter::new(&mut data, 4096, 4, 20);
                enc.write_all(input).unwrap();
            }
            "zstd" => data = zstd::stream::encode_all(input, 1).unwrap(),
            "deflate" => {
                let mut enc = ZlibEncoder::new(&mut data, flate2::Compression::fast());
                enc.write_all(input).unwrap();
                enc.finish().unwrap();
            }
            "raw-deflate" => {
                let mut enc = DeflateEncoder::new(&mut data, flate2::Compression::fast());
                enc.write_all(input).unwrap();
                enc.finish().unwrap();
            }
            _ => unreachable!(),
        }
        data
    }

    #[test]
    fn edits_require_complete_content_within_budget() {
        let body = b"the last byte matters!".repeat(449);
        for name in ["gzip", "br", "zstd", "deflate", "raw-deflate"] {
            let mut packed = compressed(name, &body);
            let encoding = name.trim_start_matches("raw-");
            let headers = BTreeMap::from([("Content-Encoding".into(), encoding.into())]);
            assert_eq!(
                decode_for_edit(&packed, &headers, body.len()).unwrap(),
                body,
                "{name}"
            );
            assert!(
                decode_for_edit(&packed, &headers, body.len() - 1).is_err(),
                "{name}"
            );
            packed.push(0x42);
            assert!(
                decode_for_edit(&packed, &headers, body.len()).is_err(),
                "{name} accepted trailing data"
            );
            packed.pop();
            packed.pop();
            assert!(
                decode_for_edit(&packed, &headers, body.len()).is_err(),
                "{name}"
            );
        }
        assert!(decode_for_edit(b"ab", &BTreeMap::new(), 1).is_err());
        assert_eq!(decode_for_edit(b"ab", &BTreeMap::new(), 2).unwrap(), b"ab");
    }

    #[test]
    fn edits_preserve_gzip_members_and_reject_stacked_or_unknown_encodings() {
        let mut packed = compressed("gzip", b"first");
        packed.extend(compressed("gzip", b"second"));
        let mut headers = BTreeMap::from([("content-encoding".into(), "GZip".into())]);
        assert_eq!(
            decode_for_edit(&packed, &headers, 11).unwrap(),
            b"firstsecond"
        );
        assert!(decode_for_edit(&packed, &headers, 10).is_err());
        for encoding in ["gzip, br", "unknown", "notgzip"] {
            headers.insert("content-encoding".into(), encoding.into());
            assert!(decode_for_edit(&packed, &headers, 11).is_err());
        }
    }

    #[test]
    fn search_decodes_every_gzip_member_and_matches_encoding_tokens_exactly() {
        let mut packed = compressed("gzip", b"first");
        packed.extend(compressed("gzip", b"second"));
        let mut headers = BTreeMap::from([("CONTENT-Encoding".into(), " Gzip ".into())]);
        assert_eq!(
            maybe_decompress_for_search(&packed, &headers).unwrap(),
            b"firstsecond"
        );
        headers.insert("CONTENT-Encoding".into(), "notgzip".into());
        assert!(maybe_decompress_for_search(&packed, &headers).is_none());
    }

    #[test]
    fn search_respects_decoded_and_truncated_flags_and_reads_legacy_bodies() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(mercury_core::Context::new(dir.path().into()));
        let mut packed = compressed("gzip", b"first");
        packed.extend(compressed("gzip", b"second"));
        let headers = BTreeMap::from([("Content-Encoding".into(), "gzip".into())]);
        let mut req = CaptureRequest {
            headers: headers.clone(),
            response_headers: headers,
            req_body_raw: packed.clone(),
            resp_body_raw: packed,
            ..Default::default()
        };
        let plain = Matcher::BytesExact(b"firstsecond".to_vec());
        let gzip_header = Matcher::BytesExact(vec![0x1f, 0x8b]);
        for response in [false, true] {
            assert!(
                search_body(&store, &req, response, &plain, false)
                    .unwrap()
                    .is_some()
            );
        }
        // A gzip file transferred with gzip Content-Encoding remains a gzip file.
        req.request_body_decoded = true;
        req.response_body_truncated = true;
        for response in [false, true] {
            let m = search_body(&store, &req, response, &gzip_header, true)
                .unwrap()
                .unwrap();
            assert_eq!(m.offset, 0);
        }
    }

    #[test]
    fn previews_distinguish_exact_fit_overflow_and_bad_trailers() {
        let body = b"the boundary can straddle a block".repeat(511);
        for name in ["gzip", "br", "zstd", "deflate", "raw-deflate"] {
            let mut packed = compressed(name, &body);
            let encoding = name.trim_start_matches("raw-");
            let headers = BTreeMap::from([("Content-Encoding".into(), encoding.into())]);
            for limit in [0, 1, 8192, body.len() - 1, body.len(), body.len() + 1] {
                let (prefix, truncated) =
                    decode_limited(&packed, &headers, limit).unwrap().unwrap();
                assert_eq!(prefix, body[..limit.min(body.len())], "{name}, {limit}");
                assert_eq!(truncated, body.len() > limit, "{name}, {limit}");
            }
            packed.pop();
            assert!(
                decode_limited(&packed, &headers, body.len()).is_err(),
                "{name}"
            );
        }
    }

    #[test]
    fn capture_budget_applies_across_gzip_members() {
        let headers = BTreeMap::from([("content-encoding".into(), "x-gzip".into())]);
        let mut packed = compressed("gzip", &vec![b'x'; 1 << 20]).repeat(32);
        packed.extend(compressed("gzip", b"y"));
        let (prefix, truncated) = decode_for_capture(&packed, &headers).unwrap().unwrap();
        assert!(truncated);
        assert_eq!(prefix.len(), 32 << 20);
        assert!(prefix.iter().all(|&b| b == b'x'));
    }

    #[test]
    fn capture_only_treats_identity_as_unencoded() {
        let mut headers = BTreeMap::new();
        assert!(decode_for_capture(b"plain", &headers).unwrap().is_none());
        headers.insert("Content-Encoding".into(), "Identity".into());
        assert!(decode_for_capture(b"plain", &headers).unwrap().is_none());
        for name in ["notgzip", "gzip, br", "gzip", "br", "deflate", "zstd"] {
            headers.insert("Content-Encoding".into(), name.into());
            assert!(decode_for_capture(b"bad", &headers).is_err(), "{name}");
        }
    }
}
