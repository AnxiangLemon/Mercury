//! Keep the export order fixed, but release the store lock before encoding
//! bodies, reading files or writing to the destination.
use super::{
    CaptureStore, EXPORT_SCHEMA_SNIFF, PERSIST_VERSION, PersistedSession, PersistedWsFrame,
};
use crate::types::CaptureRequest;
use base64::{display::Base64Display, engine::general_purpose::STANDARD as B64};
use chrono::{DateTime, Utc};
use mercury_core::atomic_write_with;
use serde::{
    Serialize, Serializer,
    ser::{Error, SerializeSeq},
};
use std::cell::Cell;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::{fmt, fs, io};

pub(super) fn write_json(path: &Path, data: &impl Serialize) -> Result<(), String> {
    atomic_write_with(path, |file| {
        let mut writer = BufWriter::with_capacity(64 * 1024, file);
        serde_json::to_writer_pretty(&mut writer, data)?;
        writer.flush()
    })
}

pub(super) struct ExportRows<'a> {
    pub(super) store: &'a CaptureStore,
    pub(super) keys: Vec<(String, i64)>,
    reset: u64,
}

impl<'a> ExportRows<'a> {
    pub(super) fn new(store: &'a CaptureStore, ids: Option<&[String]>) -> Self {
        let state = store.sessions.read();
        let reset = store.reset_revision();
        let keys = ids
            .unwrap_or(&state.order)
            .iter()
            .filter_map(|id| state.by_id.get(id).map(|row| (id.clone(), row.seq)))
            .collect();
        Self { store, keys, reset }
    }

    pub(super) fn check_reset(&self) -> Result<(), &'static str> {
        if self.reset != self.store.reset_revision() {
            return Err("导出期间历史已清空或替换，请重新导出");
        }
        Ok(())
    }

    pub(super) fn read<T>(
        &self,
        key: &(String, i64),
        project: impl FnOnce(&CaptureRequest) -> T,
    ) -> Result<T, &'static str> {
        let state = self.store.sessions.read();
        self.check_reset()?;
        let row = state
            .by_id
            .get(&key.0)
            .filter(|row| row.seq == key.1)
            .ok_or("导出期间会话已过期或被移除，请重新导出")?;
        Ok(project(row))
    }
}

/// Bytes never share the full export's lifetime. File contents are opened
/// after dropping the store lock, and only when serializing the given field.
pub(super) enum Body {
    Inline(Vec<u8>),
    File(PathBuf),
}

impl Body {
    fn source(store: &CaptureStore, raw: &[u8], filename: Option<&str>) -> Self {
        match filename {
            Some(name) => Self::File(store.body_dir().join(name)),
            None => Self::Inline(raw.to_vec()),
        }
    }

    pub(super) fn into_bytes(self) -> io::Result<Vec<u8>> {
        match self {
            Self::Inline(bytes) => Ok(bytes),
            Self::File(path) => fs::read(path),
        }
    }
}

impl Serialize for Body {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Inline(data) => serializer.collect_str(&Base64Display::new(data, &B64)),
            Self::File(path) => {
                let file = fs::File::open(path).map_err(S::Error::custom)?;
                let data = FileBase64 {
                    len: file.metadata().map_err(S::Error::custom)?.len(),
                    file,
                    error: Cell::new(None),
                };
                let result = serializer.collect_str(&data)?;
                if let Some(error) = data.error.take() {
                    return Err(S::Error::custom(error));
                }
                Ok(result)
            }
        }
    }
}

/// Feed the JSON writer one base64 string, keeping even a large spilled body
/// out of memory. Only the final chunk may require base64 padding.
struct FileBase64 {
    file: fs::File,
    len: u64,
    error: Cell<Option<io::Error>>,
}

impl fmt::Display for FileBase64 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut reader = &self.file;
        let mut left = self.len;
        let mut buf = [0u8; 3 * 16 * 1024];
        while left > 0 {
            let n = left.min(buf.len() as u64) as usize;
            if let Err(error) = reader.read_exact(&mut buf[..n]) {
                // fmt::Error is reserved for a failure in the formatter itself.
                // Return input errors through Serialize, aborting the temp file.
                self.error.set(Some(error));
                break;
            }
            write!(f, "{}", Base64Display::new(&buf[..n], &B64))?;
            left -= n as u64;
        }
        Ok(())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot<'a> {
    export_schema: &'static str,
    version: i32,
    saved_at: DateTime<Utc>,
    seq_counter: u64,
    sessions: ExportRows<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Session<'a> {
    #[serde(flatten)]
    metadata: PersistedSession,
    req_body_b64: Body,
    resp_body_b64: Body,
    ws_messages: Frames<'a>,
}

struct Frames<'a> {
    source: &'a ExportRows<'a>,
    key: &'a (String, i64),
    indices: Vec<usize>,
}

#[derive(Serialize)]
struct Frame {
    #[serde(flatten)]
    metadata: PersistedWsFrame,
    #[serde(rename = "contentB64", skip_serializing_if = "Option::is_none")]
    data: Option<Body>,
}

impl Serialize for Frames<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.indices.len()))?;
        for (position, &index) in self.indices.iter().enumerate() {
            let frame = self
                .source
                .read(self.key, |row| {
                    // A live ring can advance between writes. Never substitute a
                    // newer message for one that has fallen out of the window.
                    let frames = &row.ws_messages;
                    let msg = frames
                        .get(position)
                        .filter(|m| m.index == index)
                        .or_else(|| {
                            let pos = frames.binary_search_by_key(&index, |m| m.index).ok()?;
                            frames.get(pos)
                        })?;
                    Some(Frame {
                        metadata: PersistedWsFrame {
                            index: msg.index,
                            frame_type: msg.frame_type,
                            from_client: msg.from_client,
                            timestamp: msg.timestamp,
                            size: msg.size,
                            text: msg.text.clone(),
                            binary: msg.binary,
                            truncated: msg.truncated,
                            content_b64: String::new(),
                        },
                        data: (!msg.content_raw.is_empty())
                            .then(|| Body::Inline(msg.content_raw.clone())),
                    })
                })
                .map_err(S::Error::custom)?
                .ok_or_else(|| {
                    S::Error::custom("导出期间 WebSocket 消息已被淘汰，请停止抓包后重试")
                })?;
            seq.serialize_element(&frame)?;
        }
        seq.end()
    }
}

impl Serialize for ExportRows<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.keys.len()))?;
        for key in &self.keys {
            let item = self
                .read(key, |row| Session {
                    metadata: CaptureStore::persisted_metadata(row, true),
                    req_body_b64: Body::source(
                        self.store,
                        &row.req_body_raw,
                        row.req_body_file.as_deref(),
                    ),
                    resp_body_b64: Body::source(
                        self.store,
                        &row.resp_body_raw,
                        row.resp_body_file.as_deref(),
                    ),
                    ws_messages: Frames {
                        source: self,
                        key,
                        indices: row
                            .ws_messages
                            .iter()
                            .map(|message| message.index)
                            .collect(),
                    },
                })
                .map_err(S::Error::custom)?;
            seq.serialize_element(&item)?;
        }
        self.check_reset().map_err(S::Error::custom)?;
        seq.end()
    }
}

impl CaptureStore {
    pub fn write_snapshot_to_file(
        &self,
        path: &Path,
        ids: Option<&[String]>,
    ) -> Result<usize, String> {
        let sessions = ExportRows::new(self, ids);
        let count = sessions.keys.len();
        let snapshot = Snapshot {
            export_schema: EXPORT_SCHEMA_SNIFF,
            version: PERSIST_VERSION,
            saved_at: Utc::now(),
            seq_counter: self.seq_counter.load(Ordering::Relaxed),
            sessions,
        };
        write_json(path, &snapshot)?;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::har::write_har_to_file;
    use crate::types::{BODY_PREVIEW_LIMIT, WsFrame};
    use base64::Engine;
    use mercury_core::Context;
    use serde_json::Value;

    fn fixture() -> (tempfile::TempDir, CaptureStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        (dir, store)
    }

    fn row(id: &str, seq: i64, size: usize) -> CaptureRequest {
        CaptureRequest {
            id: id.into(),
            seq,
            method: "POST".into(),
            host: "local.invalid".into(),
            url: format!("https://local.invalid/{id}"),
            scheme: "https".into(),
            status_code: 200,
            req_body_raw: vec![0, 255],
            request_size: 2,
            resp_body_raw: vec![b'x'; size],
            response_size: size,
            total_size: 2 + size,
            ..Default::default()
        }
    }

    fn frame(index: usize, size: usize) -> WsFrame {
        WsFrame {
            index,
            frame_type: 2,
            from_client: false,
            timestamp: Utc::now(),
            size: size + 7,
            text: String::new(),
            binary: true,
            content_hex: String::new(),
            truncated: true,
            content_raw: vec![index as u8; size],
        }
    }

    #[test]
    fn spilled_base64_keeps_padding_and_fails_if_the_input_shrinks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("payload.bin");
        let body = Body::File(path.clone());
        for len in [98_304, 98_305, 98_306] {
            let data = (0..len).map(|n| n as u8).collect::<Vec<_>>();
            fs::write(&path, &data).unwrap();
            let mut output = Vec::new();
            serde_json::to_writer(&mut output, &body).unwrap();
            assert_eq!(
                serde_json::from_slice::<String>(&output).unwrap(),
                B64.encode(&data)
            );
        }

        struct TruncateOnWrite(fs::File);
        impl Write for TruncateOnWrite {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.0.set_len(1)?;
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let file = fs::OpenOptions::new().write(true).open(path).unwrap();
        assert!(serde_json::to_writer(TruncateOnWrite(file), &body).is_err());
    }

    #[test]
    fn evicted_ws_messages_are_never_replaced_by_newer_frames() {
        let (_dir, store) = fixture();
        store.upsert(row("ws", 1, 0)).unwrap();
        store.append_ws_frame("ws", frame(41, 5)).unwrap();
        store.append_ws_frame("ws", frame(43, 5)).unwrap();
        let source = ExportRows::new(&store, None);
        let frames = Frames {
            source: &source,
            key: &source.keys[0],
            indices: vec![41, 43],
        };
        store
            .sessions
            .write()
            .by_id
            .get_mut("ws")
            .unwrap()
            .ws_messages
            .pop_front();
        assert!(serde_json::to_writer(io::sink(), &frames).is_err());
    }

    #[test]
    fn har_keeps_order_binary_content_and_redacted_host_grouping() {
        let (dir, store) = fixture();
        let path = dir.path().join("archive.har");
        store.upsert(row("late", 3, 4)).unwrap();
        let mut early = row("early", 1, BODY_PREVIEW_LIMIT + 4);
        early.resp_body_raw[0] = 0;
        let binary = B64.encode(&early.resp_body_raw);
        store.upsert(early).unwrap();
        assert_eq!(write_har_to_file(&store, &path, false).unwrap(), 2);
        let full: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let entries = &full["log"]["entries"];
        assert_eq!(entries[0]["request"]["url"], "https://local.invalid/early");
        assert_eq!(
            entries[0]["request"]["postData"]["text"],
            B64.encode([0, 255])
        );
        assert_eq!(entries[0]["response"]["content"]["encoding"], "base64");
        assert_eq!(entries[0]["response"]["content"]["text"], binary);
        assert_eq!(entries[1]["response"]["content"]["text"], "xxxx");
        assert_eq!(write_har_to_file(&store, &path, true).unwrap(), 2);
        let redacted: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        for entry in redacted["log"]["entries"].as_array().unwrap() {
            assert_eq!(entry["request"]["url"], "https://host-1.example.invalid/");
            assert!(entry["request"].get("postData").is_none());
            assert!(entry["response"]["content"].get("text").is_none());
        }
    }

    #[test]
    fn snapshots_keep_selection_order_disk_bodies_and_stable_ws_indices() {
        let (dir, store) = fixture();
        let path = dir.path().join("sessions.json");
        store
            .upsert(row("http", 1, BODY_PREVIEW_LIMIT + 1))
            .unwrap();
        store.upsert(row("skip", 2, 3)).unwrap();
        store.upsert(row("ws", 3, 0)).unwrap();
        for index in [41, 43] {
            store.append_ws_frame("ws", frame(index, 5)).unwrap();
        }
        let ids = ["ws".into(), "missing".into(), "http".into()];
        assert_eq!(store.write_snapshot_to_file(&path, Some(&ids)).unwrap(), 2);
        let data: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let rows = &data["sessions"];
        assert_eq!(rows[0]["id"], "ws");
        assert_eq!(rows[0]["wsMessages"][0]["contentB64"], B64.encode([41; 5]));
        assert_eq!(rows[0]["wsMessages"][1]["index"], 43);
        assert_eq!(rows[1]["id"], "http");
        assert_eq!(rows[1]["responseBodyOnDisk"], false);
        assert_eq!(rows[1]["responseFile"], "");
        assert_eq!(rows[1]["reqBodyB64"], B64.encode([0, 255]));
        assert_eq!(store.read_snapshot_from_file(&path).unwrap(), (2, false));
        let ws = store.get_raw_session("ws").unwrap();
        assert_eq!(ws.ws_messages[1].content_raw, [43; 5]);
        assert!(ws.ws_messages[1].truncated);
        assert_eq!(ws.ws_messages[1].size, 12);
        assert_eq!(
            store
                .read_body_bytes("http", true, BODY_PREVIEW_LIMIT as u64, 1)
                .unwrap()
                .0,
            b"x"
        );
    }

    #[test]
    fn missing_late_body_aborts_both_full_exports_but_not_redaction() {
        let (dir, store) = fixture();
        let path = dir.path().join("out.json");
        fs::write(&path, b"original").unwrap();
        store.upsert(row("first", 1, 90_000)).unwrap();
        store
            .upsert(row("last", 2, BODY_PREVIEW_LIMIT + 1))
            .unwrap();
        let file = store
            .get_raw_session("last")
            .unwrap()
            .resp_body_file
            .unwrap();
        fs::remove_file(store.body_dir().join(file)).unwrap();
        assert!(store.write_snapshot_to_file(&path, None).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert!(write_har_to_file(&store, &path, false).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"original");
        assert_eq!(write_har_to_file(&store, &path, true).unwrap(), 2);
        let data = fs::read_to_string(path).unwrap();
        assert!(!data.contains("local.invalid"));
        assert!(!data.contains("postData"));
    }

    #[test]
    fn same_id_and_seq_after_replace_or_clear_cannot_mix_into_an_export() {
        let (dir, store) = fixture();
        store.upsert(row("same", 1, 16)).unwrap();
        let path = dir.path().join("old.json");
        store.write_snapshot_to_file(&path, None).unwrap();
        let rows = ExportRows::new(&store, None);
        store.read_snapshot_from_file(&path).unwrap();
        assert!(serde_json::to_writer(std::io::sink(), &rows).is_err());
        let rows = ExportRows::new(&store, None);
        store.clear().unwrap();
        store.upsert(row("same", 1, 16)).unwrap();
        assert!(serde_json::to_writer(std::io::sink(), &rows).is_err());
    }

    #[test]
    fn large_export_drops_the_read_lock_and_does_not_add_live_records() {
        let (_dir, store) = fixture();
        store.set_persist_bodies(false).unwrap();
        for n in 1..=128 {
            store.upsert(row(&format!("r{n}"), n, 64 * 1024)).unwrap();
        }
        store.upsert(row("many-frames", 129, 0)).unwrap();
        let batch = (1..=32).map(|n| frame(n, 256 * 1024)).collect();
        store
            .append_ws_batch("many-frames", 129, batch, Default::default())
            .unwrap()
            .unwrap();
        struct Probe<'a> {
            store: &'a CaptureStore,
            bytes: usize,
            inserted: bool,
        }
        impl Write for Probe<'_> {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                assert!(self.store.sessions.try_write().is_some());
                assert!(buf.len() <= 64 * 1024, "base64 must be written in chunks");
                self.bytes += buf.len();
                if !self.inserted && self.bytes > 4096 {
                    self.store.upsert(row("after", 130, 1)).unwrap();
                    self.inserted = true;
                }
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let rows = ExportRows::new(&store, None);
        let mut probe = Probe {
            store: &store,
            bytes: 0,
            inserted: false,
        };
        serde_json::to_writer(&mut probe, &rows).unwrap();
        assert!(probe.bytes > 20 * 1024 * 1024);
        assert!(probe.inserted);
        assert_eq!(rows.keys.len(), 129);
        assert_eq!(store.session_count(), 130);
    }
}
