//! Live appends replace only the session counters and the changed tail of the
//! bounded message ring. Snapshot JSON remains self-contained for v3 readers.
use super::*;
use crate::types::{WsDropped, WsPage};

pub(super) const MAX_RETAINED: usize = 2_000;
const DEFAULT_PAGE: usize = 128;
const MAX_PAGE: usize = 256;
const PAGE_BYTES: usize = 4 << 20;

/// Normalize complete sessions on ingress. Incremental appends already have
/// an ordered tail and update the retained-byte total without scanning it.
pub(super) fn prepare_full(req: &mut CaptureRequest) -> Result<(), String> {
    let frames = req.ws_messages.make_contiguous();
    frames.sort_unstable_by_key(|frame| frame.index);
    if frames.windows(2).any(|pair| pair[0].index == pair[1].index) {
        return Err("会话中存在重复的 WebSocket 消息序号".into());
    }
    req.ws_message_count = req
        .ws_message_count
        .max(frames.len().saturating_add(req.ws_dropped_count));
    req.ws_truncated_count = req
        .ws_truncated_count
        .max(frames.iter().filter(|frame| frame.truncated).count());
    req.ws_retained_bytes = req.ws_bytes();
    Ok(())
}

pub(super) fn insert(
    conn: &Connection,
    id: &str,
    frames: &VecDeque<WsFrame>,
) -> Result<(), String> {
    let mut stmt = conn.prepare_cached(
        "INSERT INTO ws_frames
         (session_id,frame_index,frame_type,from_client,seconds,nanos,size,text,binary,truncated,raw)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)"
    ).map_err(|e| format!("准备写入 WebSocket 消息失败：{e}"))?;
    for frame in frames {
        // For a normal UTF-8 message the text and raw bytes are identical.
        // NULL means the text can be reconstructed without loss from the BLOB.
        let text = (frame.text.as_bytes() != frame.content_raw).then_some(frame.text.as_str());
        let written = stmt
            .execute(params![
                id,
                frame.index,
                frame.frame_type,
                frame.from_client,
                frame.timestamp.timestamp(),
                frame.timestamp.timestamp_subsec_nanos(),
                frame.size,
                text,
                frame.binary,
                frame.truncated,
                frame.content_raw,
            ])
            .map_err(|e| format!("写入 WebSocket 消息失败：{e}"))?;
        if written != 1 {
            return Err("未能完整写入 WebSocket 消息".into());
        }
    }
    Ok(())
}

pub(super) fn load(conn: &Connection, req: &mut CaptureRequest) -> Result<(), String> {
    let error = |e: rusqlite::Error| format!("读取 WebSocket 消息失败：{e}");
    let mut stmt = conn
        .prepare_cached(
            "SELECT frame_index,frame_type,from_client,seconds,nanos,size,text,binary,truncated,raw
         FROM ws_frames WHERE session_id=?1 ORDER BY frame_index",
        )
        .map_err(error)?;
    let rows = stmt
        .query_map([&req.id], |row| {
            let raw: Vec<u8> = row.get(9)?;
            let text: Option<String> = row.get(6)?;
            let timestamp = DateTime::from_timestamp(row.get(3)?, row.get(4)?)
                .ok_or(rusqlite::Error::InvalidQuery)?;
            Ok(WsFrame {
                index: row.get(0)?,
                frame_type: row.get(1)?,
                from_client: row.get(2)?,
                timestamp,
                size: row.get(5)?,
                text: text.unwrap_or_else(|| String::from_utf8_lossy(&raw).into_owned()),
                binary: row.get(7)?,
                truncated: row.get(8)?,
                content_raw: raw,
                content_hex: String::new(),
            })
        })
        .map_err(error)?;
    for row in rows {
        req.ws_messages.push_back(row.map_err(error)?);
    }
    req.ws_retained_bytes = req.ws_bytes();
    req.stored_bytes = req.stored_bytes_with_ws(req.ws_retained_bytes);
    Ok(())
}

impl CaptureStore {
    /// Compatibility API: a rejected single frame must not change the counters.
    pub fn append_ws_frame(&self, id: &str, frame: WsFrame) -> Option<CaptureSummary> {
        match self.append_ws(id, None, vec![frame], WsDropped::default()) {
            Ok(summary) => summary,
            Err(err) => {
                self.ctx.emit("sniff-capture-warn", serde_json::json!(err));
                None
            }
        }
    }

    pub(crate) fn append_ws_batch(
        &self,
        id: &str,
        seq: i64,
        frames: Vec<WsFrame>,
        dropped: WsDropped,
    ) -> Result<Option<CaptureSummary>, String> {
        self.append_ws(id, Some(seq), frames, dropped)
    }

    fn append_ws(
        &self,
        id: &str,
        seq: Option<i64>,
        frames: Vec<WsFrame>,
        dropped: WsDropped,
    ) -> Result<Option<CaptureSummary>, String> {
        let policy = self.writer.lock();
        let st = self.sessions.read();
        let Some(req) = st.by_id.get(id) else {
            return Ok(None);
        };
        if seq.is_some_and(|expected| expected != req.seq) {
            return Ok(None);
        }
        let mut summary = req.to_summary();
        let observed = frames.len().saturating_add(dropped.count);
        if observed == 0 {
            return Ok(Some(summary));
        }
        summary.ws_message_count = summary.ws_message_count.saturating_add(observed);
        summary.ws_revision = summary.ws_revision.saturating_add(observed as u64);
        summary.ws_dropped_count = summary.ws_dropped_count.saturating_add(dropped.count);
        summary.ws_truncated_count = summary.ws_truncated_count.saturating_add(dropped.truncated);
        summary.request_size = summary.request_size.saturating_add(dropped.request_bytes);
        summary.response_size = summary.response_size.saturating_add(dropped.response_bytes);

        // Plan evictions against the old ring. No mutation or cloning of its
        // payloads is necessary, including on a failed SQLite transaction.
        let mut held = req.ws_retained_bytes;
        let mut evicted = 0;
        let mut tail = if self.is_temporary() {
            VecDeque::new()
        } else {
            VecDeque::with_capacity(frames.len().min(MAX_RETAINED))
        };
        let mut last = req.ws_messages.back().map(|m| m.index);
        for frame in frames {
            if last.is_some_and(|index| frame.index <= index) {
                if seq.is_none() {
                    return Ok(None);
                }
                return Err("WebSocket 消息序号未递增".into());
            }
            last = Some(frame.index);
            let size = if frame.from_client {
                &mut summary.request_size
            } else {
                &mut summary.response_size
            };
            *size = size.saturating_add(frame.size);
            if frame.truncated {
                summary.ws_truncated_count = summary.ws_truncated_count.saturating_add(1);
            }
            if self.is_temporary() {
                // Task pages expose wire sizes and counts only.
                continue;
            }
            let full = req.ws_messages.len() - evicted + tail.len() >= MAX_RETAINED;
            let credit = if full {
                req.ws_messages
                    .get(evicted)
                    .or_else(|| tail.front())
                    .map_or(0, WsFrame::retained_bytes)
            } else {
                0
            };
            let next = held
                .saturating_sub(credit)
                .saturating_add(frame.retained_bytes());
            if !self.fits_budget(req.stored_bytes, req.stored_bytes_with_ws(next)) {
                if seq.is_none() {
                    return Ok(None);
                }
                summary.ws_dropped_count = summary.ws_dropped_count.saturating_add(1);
                continue;
            }
            if full {
                if evicted < req.ws_messages.len() {
                    evicted += 1;
                } else {
                    tail.pop_front();
                }
            }
            held = next;
            tail.push_back(frame);
        }
        summary.total_size = summary.request_size.saturating_add(summary.response_size);
        summary.ws_retained_count = req.ws_messages.len() - evicted + tail.len();
        let stored_bytes = if self.is_temporary() {
            req.stored_bytes
        } else {
            req.stored_bytes_with_ws(held)
        };
        if self.writes_history() {
            let mut guard = self.db.lock().map_err(|_| "数据库锁异常")?;
            let conn = guard.as_mut().ok_or("会话数据库未打开")?;
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            let persist = policy.persist_bodies && !req.memory_only_bodies;
            Self::write_metadata(&tx, req, summary.clone(), stored_bytes, persist)?;
            if persist {
                if evicted > 0 {
                    tx.execute(
                        "DELETE FROM ws_frames WHERE session_id=?1 AND frame_index<=?2",
                        params![id, req.ws_messages[evicted - 1].index],
                    )
                    .map_err(|e| format!("清理旧 WebSocket 消息失败：{e}"))?;
                }
                if !tail.is_empty() {
                    insert(&tx, id, &tail)?;
                }
            }
            tx.commit()
                .map_err(|e| format!("提交 WebSocket 消息失败：{e}"))?;
        }
        drop(st);
        // The writer guard pins the session across both the transaction and
        // the lock upgrade. A clear, delete or import cannot interleave.
        let mut st = self.sessions.write();
        let req = st
            .by_id
            .get_mut(id)
            .expect("writer pins the WebSocket session");
        req.ws_messages.drain(..evicted);
        req.ws_messages.append(&mut tail);
        req.ws_retained_bytes = held;
        self.store_bytes
            .fetch_add(stored_bytes - req.stored_bytes, Ordering::Relaxed);
        req.stored_bytes = stored_bytes;
        req.request_size = summary.request_size;
        req.response_size = summary.response_size;
        req.total_size = summary.total_size;
        req.ws_message_count = summary.ws_message_count;
        req.ws_truncated_count = summary.ws_truncated_count;
        req.ws_dropped_count = summary.ws_dropped_count;
        req.ws_revision = summary.ws_revision;
        req.revision = self.note_change(id);
        summary.revision = req.revision;
        Ok(Some(summary))
    }

    /// The cursor is a stable frame index, not a position in the rolling deque.
    pub(crate) fn ws_page(
        &self,
        id: &str,
        after: Option<usize>,
        limit: usize,
    ) -> Result<WsPage, String> {
        let st = self.sessions.read();
        let req = st.by_id.get(id).ok_or("会话不存在或已过期")?;
        let ring = &req.ws_messages;
        let (start, reset) = match after {
            None => (0, false),
            Some(index) => match ring.binary_search_by_key(&index, |m| m.index) {
                Ok(i) => (i + 1, false),
                Err(_) => (0, true),
            },
        };
        let limit = if limit == 0 {
            DEFAULT_PAGE
        } else {
            limit.min(MAX_PAGE)
        };
        let mut frames = Vec::with_capacity(limit.min(ring.len() - start));
        let mut used = 0usize;
        for m in ring.range(start..).take(limit) {
            let inline = m.size <= DETAIL_INLINE_BODY_LIMIT
                && m.content_raw.len() <= DETAIL_INLINE_BODY_LIMIT
                && m.content_hex.len() <= 2 * DETAIL_INLINE_BODY_LIMIT;
            let hex_size = if inline {
                m.content_hex.len().max(2 * m.content_raw.len())
            } else {
                0
            };
            used = used.saturating_add(m.text.len()).saturating_add(hex_size);
            if !frames.is_empty() && used > PAGE_BYTES {
                break;
            }
            // A legacy snapshot may contain a message beyond the live parser's
            // cap. Return a valid UTF-8 preview and keep the full chunk source.
            let end = m
                .text
                .floor_char_boundary(PAGE_BYTES.saturating_sub(hex_size));
            let content_hex = if !inline {
                String::new()
            } else if !m.content_hex.is_empty() {
                m.content_hex.clone()
            } else {
                hex::encode(&m.content_raw)
            };
            frames.push(WsFrame {
                index: m.index,
                frame_type: m.frame_type,
                from_client: m.from_client,
                timestamp: m.timestamp,
                size: m.size,
                text: m.text[..end].to_owned(),
                binary: m.binary,
                truncated: m.truncated || end < m.text.len(),
                content_hex,
                content_raw: Vec::new(),
            });
        }
        Ok(WsPage {
            has_more: start + frames.len() < ring.len(),
            frames,
            first_index: ring.front().map(|m| m.index),
            last_index: ring.back().map(|m| m.index),
            reset,
            summary: req.to_summary(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{legacy_snapshot, persisted};
    use super::*;

    fn session(id: &str) -> CaptureRequest {
        CaptureRequest {
            id: id.into(),
            method: "GET".into(),
            protocol: "WebSocket".into(),
            status_code: 101,
            ..Default::default()
        }
    }

    fn fixture() -> (tempfile::TempDir, CaptureStore, i64) {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        let seq = store.upsert(session("ws")).unwrap().seq;
        (dir, store, seq)
    }

    fn frame(index: usize) -> WsFrame {
        let binary = index % 2 == 1;
        WsFrame {
            index,
            frame_type: if binary { 2 } else { 1 },
            from_client: binary,
            timestamp: DateTime::from_timestamp(1_720_000_000, 123_456_789).unwrap(),
            size: if binary { 500 } else { 300 },
            text: if binary {
                String::new()
            } else {
                "a".repeat(300)
            },
            binary,
            truncated: binary,
            content_hex: String::new(),
            content_raw: vec![if binary { 0xff } else { b'a' }; 300],
        }
    }

    fn with_db<T>(store: &CaptureStore, f: impl FnOnce(&Connection) -> T) -> T {
        let db = store.db.lock().unwrap();
        f(db.as_ref().unwrap())
    }

    fn rows(store: &CaptureStore) -> usize {
        with_db(store, |db| {
            db.query_row("SELECT count(*) FROM ws_frames", [], |r| r.get(0))
                .unwrap()
        })
    }

    #[test]
    fn batches_touch_only_new_and_evicted_frames_and_keep_stable_cursors() {
        let (dir, store, seq) = fixture();
        with_db(&store, |db| {
            db.execute_batch(
            "CREATE TEMP TABLE audit (metadata INTEGER, added INTEGER, removed INTEGER);
             INSERT INTO audit VALUES (0,0,0);
             CREATE TEMP TRIGGER meta AFTER UPDATE ON sessions BEGIN UPDATE audit SET metadata=metadata+1; END;
             CREATE TEMP TRIGGER added AFTER INSERT ON ws_frames BEGIN UPDATE audit SET added=added+1; END;
             CREATE TEMP TRIGGER removed AFTER DELETE ON ws_frames BEGIN UPDATE audit SET removed=removed+1; END;
             CREATE TEMP TRIGGER no_update BEFORE UPDATE ON ws_frames BEGIN SELECT RAISE(ABORT,'replaced old payload'); END;"
        ).unwrap()
        });
        for start in (1..=2048).step_by(64) {
            let frames = (start..start + 64).map(frame).collect();
            let summary = store
                .append_ws_batch("ws", seq, frames, WsDropped::default())
                .unwrap()
                .unwrap();
            assert_eq!(summary.revision, store.revision());
            assert_eq!(summary.ws_message_count, start + 63);
            assert_eq!(summary.ws_retained_count, (start + 63).min(MAX_RETAINED));
        }
        assert_eq!(rows(&store), MAX_RETAINED);
        assert!(persisted(&store, "ws").ws_messages.is_empty());
        assert!(
            store
                .get_detail_without_ws("ws")
                .unwrap()
                .ws_messages
                .is_empty()
        );
        let page = store.ws_page("ws", Some(48), 2).unwrap();
        assert!(page.reset && page.has_more);
        assert_eq!((page.first_index, page.last_index), (Some(49), Some(2048)));
        assert_eq!((page.frames[0].index, page.frames[1].index), (49, 50));
        assert_eq!(page.frames[0].content_hex, "ff".repeat(300));
        assert!(page.frames[0].content_raw.is_empty());
        let page = store.ws_page("ws", Some(50), usize::MAX).unwrap();
        assert!(!page.reset && page.has_more);
        assert_eq!(page.frames.len(), MAX_PAGE);
        assert_eq!(page.frames[0].index, 51);
        assert!(
            store
                .ws_page("ws", Some(2048), 0)
                .unwrap()
                .frames
                .is_empty()
        );
        assert!(store.ws_page("ws", Some(2049), 0).unwrap().reset);
        store.patch_dissect("ws", DissectPatch::default()).unwrap();
        let counts: (usize, usize, usize) = with_db(&store, |db| {
            db.query_row("SELECT * FROM audit", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap()
        });
        assert_eq!(counts, (32 + 1, 2048, 48));
        assert_eq!(store.store_bytes(), 2000 * 300);
        drop(store);
        let store = CaptureStore::open(Context::new(dir.path().into()));
        assert_eq!(store.store_bytes(), 2000 * 300);
        let page = store.ws_page("ws", None, 2).unwrap();
        assert!(!page.reset);
        assert_eq!(page.frames[0].timestamp, frame(49).timestamp);
        assert_eq!(page.frames[1].text, frame(50).text);
        assert_eq!(page.frames[0].content_hex, "ff".repeat(300));
        let s = page.summary;
        assert_eq!((s.ws_message_count, s.ws_retained_count), (2048, 2000));
        assert_eq!((s.ws_truncated_count, s.ws_dropped_count), (1024, 0));
        assert_eq!((s.request_size, s.response_size), (1024 * 500, 1024 * 300));
        assert_eq!(
            store
                .get_part_chunk("ws", "ws-hex", 49, 298, 50)
                .unwrap()
                .data,
            "ffff"
        );
        assert!(store.get_part_chunk("ws", "ws-hex", 48, 0, 1).is_err());
    }

    #[test]
    fn complete_session_upsert_normalizes_frames_and_replacement_removes_them() {
        let (dir, store, _) = fixture();
        let mut req = session("ws");
        req.ws_messages = VecDeque::from([frame(7), frame(0)]);
        let summary = store.upsert(req).unwrap();
        assert_eq!(
            (summary.ws_message_count, summary.ws_truncated_count),
            (2, 1)
        );
        assert_eq!(rows(&store), 2);
        assert_eq!(store.store_bytes(), 600);
        drop(store);
        let store = CaptureStore::open(Context::new(dir.path().into()));
        let page = store.ws_page("ws", Some(0), 1).unwrap();
        assert_eq!(page.frames[0].index, 7);
        store.upsert(session("ws")).unwrap();
        assert_eq!(rows(&store), 0);
        assert_eq!(store.store_bytes(), 256);
    }

    #[test]
    fn ring_credits_only_successfully_evicted_payloads_when_full() {
        let (_dir, store, seq) = fixture();
        let mut req = session("ws");
        req.ws_messages = (0..MAX_RETAINED).map(frame).collect();
        store.upsert(req).unwrap();
        store
            .store_bytes
            .store(MAX_CAPTURE_STORE_BYTES, Ordering::Relaxed);
        let mut oversized = frame(MAX_RETAINED);
        oversized.content_raw.push(b'a');
        let page = store
            .append_ws_batch(
                "ws",
                seq,
                vec![oversized, frame(MAX_RETAINED + 1)],
                WsDropped::default(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            (page.ws_retained_count, page.ws_dropped_count),
            (MAX_RETAINED, 1)
        );
        let window = store.ws_page("ws", None, 1).unwrap();
        assert_eq!(
            (window.first_index, window.last_index),
            (Some(1), Some(MAX_RETAINED + 1))
        );
        assert_eq!(store.store_bytes(), MAX_CAPTURE_STORE_BYTES);
        assert_eq!(rows(&store), MAX_RETAINED);
    }

    #[test]
    fn queue_and_budget_drops_keep_wire_totals_and_count_only_retained_data() {
        let (dir, store, seq) = fixture();
        store.append_ws_frame("ws", frame(0)).unwrap();
        store
            .store_bytes
            .store(MAX_CAPTURE_STORE_BYTES - 1, Ordering::Relaxed);
        let mut last = frame(4);
        last.content_raw.truncate(1);
        last.text.truncate(1);
        last.truncated = true;
        let dropped = WsDropped {
            count: 2,
            request_bytes: 99,
            response_bytes: 100,
            truncated: 1,
        };
        let s = store
            .append_ws_batch("ws", seq, vec![frame(1), last], dropped)
            .unwrap()
            .unwrap();
        assert_eq!((s.ws_message_count, s.ws_retained_count), (5, 2));
        assert_eq!((s.ws_truncated_count, s.ws_dropped_count), (3, 3));
        assert_eq!((s.request_size, s.response_size), (599, 700));
        assert_eq!(store.store_bytes(), MAX_CAPTURE_STORE_BYTES);
        let s = store
            .append_ws_batch("ws", seq, Vec::new(), dropped)
            .unwrap()
            .unwrap();
        assert_eq!((s.ws_message_count, s.ws_retained_count), (7, 2));
        assert_eq!((s.ws_truncated_count, s.ws_dropped_count), (4, 5));
        assert_eq!(s.total_size, 1498);
        drop(store);
        let store = CaptureStore::open(Context::new(dir.path().into()));
        assert_eq!(store.store_bytes(), 301);
        let p = store.ws_page("ws", Some(0), 1).unwrap();
        assert!(!p.reset && !p.has_more);
        assert_eq!(p.frames[0].index, 4);
        assert_eq!(
            (p.summary.ws_message_count, p.summary.ws_dropped_count),
            (7, 5)
        );
        assert!(store.ws_page("ws", Some(2), 1).unwrap().reset);
    }

    #[test]
    fn large_frames_are_paged_by_bytes_and_hex_can_be_read_in_chunks() {
        let (_dir, store, seq) = fixture();
        store.set_persist_bodies(false).unwrap();
        let frames = [0, 2]
            .into_iter()
            .map(|index| {
                let mut m = frame(index);
                m.size = PAGE_BYTES / 2 + 1;
                m.text = "x".repeat(m.size);
                m.content_raw = m.text.as_bytes().to_vec();
                m
            })
            .collect();
        store
            .append_ws_batch("ws", seq, frames, WsDropped::default())
            .unwrap()
            .unwrap();
        let first = store.ws_page("ws", None, 10).unwrap();
        assert_eq!(first.frames.len(), 1);
        assert!(first.has_more && first.frames[0].content_hex.is_empty());
        let second = store.ws_page("ws", Some(0), 10).unwrap();
        assert!(!second.has_more && !second.reset);
        assert_eq!(second.frames[0].index, 2);
        assert_eq!(
            store.get_part_chunk("ws", "ws-hex", 2, 0, 2).unwrap().data,
            "7878"
        );
        let mut legacy = frame(4);
        legacy.text = "x".repeat(PAGE_BYTES - 1) + "帧";
        legacy.content_raw = legacy.text.as_bytes().to_vec();
        legacy.size = legacy.content_raw.len();
        store.append_ws_frame("ws", legacy).unwrap();
        let page = store.ws_page("ws", Some(2), 1).unwrap();
        assert!(page.frames[0].truncated);
        assert_eq!(page.frames[0].text.len(), PAGE_BYTES - 1);
        let tail = store
            .get_part_chunk("ws", "ws-hex", 4, (PAGE_BYTES - 1) as i64, 3)
            .unwrap();
        assert_eq!(tail.data, hex::encode("帧"));
    }

    #[test]
    fn failed_batch_or_replacement_preserves_both_live_and_durable_state() {
        let (dir, store, seq) = fixture();
        store.append_ws_frame("ws", frame(0)).unwrap();
        let before = store.revision();
        with_db(&store, |db| {
            db.execute_batch(
                "CREATE TEMP TRIGGER fail_batch BEFORE INSERT ON ws_frames WHEN NEW.frame_index=2
             BEGIN SELECT RAISE(ABORT,'fail second frame'); END;",
            )
            .unwrap()
        });
        assert!(
            store
                .append_ws_batch("ws", seq, vec![frame(1), frame(2)], WsDropped::default())
                .is_err()
        );
        assert_eq!(rows(&store), 1);
        assert_eq!(persisted(&store, "ws").ws_message_count, 1);
        assert_eq!(store.get_summary("ws").unwrap().ws_message_count, 1);
        assert_eq!(store.store_bytes(), 300);
        assert_eq!(store.revision(), before);
        with_db(&store, |db| {
            db.execute_batch("DROP TRIGGER fail_batch").unwrap()
        });
        store.append_ws_frame("ws", frame(1)).unwrap();
        let path = dir.path().join("frames.json");
        store.write_snapshot_to_file(&path, None).unwrap();
        store.append_ws_frame("ws", frame(2)).unwrap();
        let before = store.revision();
        with_db(&store, |db| {
            db.execute_batch(
                "CREATE TEMP TRIGGER skip_frame BEFORE INSERT ON ws_frames WHEN NEW.frame_index=1
             BEGIN SELECT RAISE(IGNORE); END;",
            )
            .unwrap()
        });
        assert!(store.read_snapshot_from_file(&path).is_err());
        assert_eq!(rows(&store), 3);
        assert_eq!(store.store_bytes(), 900);
        assert_eq!(store.revision(), before);
        assert_eq!(store.get_summary("ws").unwrap().ws_retained_count, 3);
        drop(store);
        let store = CaptureStore::open(Context::new(dir.path().into()));
        assert_eq!(store.ws_page("ws", None, 0).unwrap().last_index, Some(2));
        assert_eq!(store.store_bytes(), 900);
    }

    #[test]
    fn delete_prune_and_clear_cascade_and_reject_late_batches() {
        let (_dir, store, seq) = fixture();
        store.append_ws_frame("ws", frame(0)).unwrap();
        assert!(store.delete("ws"));
        assert_eq!(rows(&store), 0);
        let new_seq = store.upsert(session("ws")).unwrap().seq;
        assert_ne!(seq, new_seq);
        assert!(
            store
                .append_ws_batch("ws", seq, vec![frame(1)], WsDropped::default())
                .unwrap()
                .is_none()
        );
        store.append_ws_frame("ws", frame(2)).unwrap();
        store.set_history_limit(1).unwrap();
        let other = store.upsert(session("other")).unwrap();
        assert_eq!(rows(&store), 0);
        assert!(
            store
                .append_ws_batch("ws", new_seq, vec![frame(3)], WsDropped::default())
                .unwrap()
                .is_none()
        );
        store.append_ws_frame("other", frame(4)).unwrap();
        store.clear().unwrap();
        assert!(
            store
                .append_ws_batch("other", other.seq, vec![frame(5)], WsDropped::default())
                .unwrap()
                .is_none()
        );
        assert_eq!(rows(&store), 0);
        assert_eq!(store.session_count(), 0);
        assert_eq!(store.store_bytes(), 0);
    }

    #[test]
    fn turning_persistence_off_purges_history_and_never_backfills_old_frames() {
        let (dir, store, _) = fixture();
        store.append_ws_frame("ws", frame(0)).unwrap();
        assert_eq!(rows(&store), 1);
        store.set_persist_bodies(false).unwrap();
        assert_eq!(rows(&store), 0);
        store.append_ws_frame("ws", frame(1)).unwrap();
        store.set_persist_bodies(true).unwrap();
        store.append_ws_frame("ws", frame(2)).unwrap();
        assert_eq!(rows(&store), 0);
        assert_eq!(store.ws_page("ws", None, 0).unwrap().frames.len(), 3);
        store.upsert(session("new")).unwrap();
        store.append_ws_frame("new", frame(3)).unwrap();
        assert_eq!(rows(&store), 1);
        drop(store);
        let store = CaptureStore::open(Context::new(dir.path().into()));
        let historical = store.ws_page("ws", None, 0).unwrap();
        assert_eq!(historical.summary.ws_message_count, 3);
        assert_eq!(historical.summary.ws_retained_count, 0);
        assert!(historical.frames.is_empty());
        assert_eq!(store.ws_page("new", None, 0).unwrap().frames.len(), 1);
        assert_eq!(store.store_bytes(), 256 + 300);
    }

    #[test]
    fn legacy_inline_database_migrates_once_with_sparse_indices_and_timestamps() {
        let (dir, store, _) = fixture();
        let mut old = legacy_snapshot()["sessions"][1].take();
        old["id"] = "ws".into();
        old["wsMessageCount"] = 2.into();
        let mut first = old["wsMessages"][0].clone();
        first["index"] = 0.into();
        first["timestamp"] = "2026-04-05T10:00:02.123456789Z".into();
        let mut last = first.clone();
        last["index"] = 7.into();
        last["truncated"] = true.into();
        old["wsMessages"] = serde_json::json!([first, last]);
        with_db(&store, |db| {
            db.execute(
                "UPDATE sessions SET detail_json=?1 WHERE id='ws'",
                [serde_json::to_vec(&old).unwrap()],
            )
            .unwrap();
            db.execute_batch(
                "CREATE TRIGGER fail_migration BEFORE INSERT ON ws_frames WHEN NEW.frame_index=7
                 BEGIN SELECT RAISE(ABORT,'migration interrupted'); END;",
            )
            .unwrap();
        });
        drop(store);
        let interrupted = CaptureStore::open(Context::new(dir.path().into()));
        assert!(
            interrupted
                .history_load_error()
                .contains("migration interrupted")
        );
        assert_eq!(rows(&interrupted), 0);
        assert_eq!(persisted(&interrupted, "ws").ws_messages.len(), 2);
        with_db(&interrupted, |db| {
            db.execute_batch("DROP TRIGGER fail_migration").unwrap()
        });
        drop(interrupted);
        for _ in 0..2 {
            let store = CaptureStore::open(Context::new(dir.path().into()));
            assert!(store.history_load_error().is_empty());
            assert_eq!(rows(&store), 2);
            assert!(persisted(&store, "ws").ws_messages.is_empty());
            let page = store.ws_page("ws", None, 0).unwrap();
            assert_eq!((page.first_index, page.last_index), (Some(0), Some(7)));
            assert_eq!(page.summary.ws_truncated_count, 1);
            assert_eq!(page.frames[0].content_hex, "616263");
            let detail = store.get_detail("ws").unwrap();
            assert_eq!(detail.ws_messages[0].content_hex, "616263");
            assert!(
                store.get_raw_session("ws").unwrap().ws_messages[0]
                    .content_hex
                    .is_empty()
            );
            assert_eq!(
                page.frames[0].timestamp.timestamp_subsec_nanos(),
                123_456_789
            );
        }
    }

    #[test]
    fn invalid_snapshot_frame_indices_or_window_leave_history_in_place() {
        let (_dir, store, _) = fixture();
        store.append_ws_frame("ws", frame(1)).unwrap();
        for count in [2, MAX_RETAINED + 1] {
            let mut snap = legacy_snapshot();
            let frames = &mut snap["sessions"][1]["wsMessages"];
            *frames = serde_json::Value::Array(vec![frames[0].clone(); count]);
            let snap = serde_json::from_value(snap).unwrap();
            let err = store
                .replace_snapshot(snap, MAX_CAPTURE_STORE_BYTES)
                .unwrap_err();
            assert!(err.contains(if count == 2 { "重复" } else { "超过" }));
            assert_eq!(rows(&store), 1);
            assert_eq!(store.get_summary("ws").unwrap().ws_retained_count, 1);
        }
    }
}
