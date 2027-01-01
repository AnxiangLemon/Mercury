//! The row sequence orders history. The revision orders *committed changes*,
//! including a second update of the same row and deletion of an older one.
use super::CaptureStore;
use crate::types::CaptureSummary;
use serde::Serialize;
use std::{
    collections::{HashSet, VecDeque},
    ops::RangeInclusive,
    time::Duration,
};
use tokio::sync::watch;

// The ordinary notification queue coalesces rows and holds at most 1,024.
// Retain IDs only. A longer gap is repaired from the paged source of truth.
const WINDOW: usize = 8192;
const PAGE_SIZE: usize = 512;

#[derive(Default)]
pub(super) struct ChangeLog {
    latest: u64,
    reset: u64,
    ids: VecDeque<String>,
    changed: watch::Sender<()>,
}

impl ChangeLog {
    fn window(&self) -> RangeInclusive<u64> {
        self.latest - self.ids.len() as u64..=self.latest
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChangePage {
    pub revision: u64,
    pub reset: bool,
    pub has_more: bool,
    pub items: Vec<CaptureSummary>,
    pub removed_ids: Vec<String>,
}

impl CaptureStore {
    // Mutations hold sessions.write() until both the data and log are visible.
    // Readers that need both locks always acquire sessions first as well.
    pub(super) fn note_change(&self, id: &str) -> u64 {
        let mut log = self.changes.lock();
        log.latest += 1;
        if self.is_temporary() {
            // Private pages use only a revision, never the shared delta API.
            return log.latest;
        }
        if log.ids.len() == WINDOW {
            log.ids.pop_front();
        }
        log.ids.push_back(id.to_owned());
        let _ = log.changed.send(());
        log.latest
    }

    pub(super) fn note_reset(&self) {
        let mut log = self.changes.lock();
        log.latest += 1;
        log.reset = log.latest;
        log.ids.clear();
        let _ = log.changed.send(());
    }

    pub(crate) fn revision(&self) -> u64 {
        self.changes.lock().latest
    }

    pub(super) fn reset_revision(&self) -> u64 {
        self.changes.lock().reset
    }

    /// Wait until the revision differs from `since` or the timeout elapses.
    /// Return the replayable cursor range through the current revision.
    /// No session data or IDs are copied into the notification.
    pub async fn wait_for_revision(&self, since: u64, timeout: Duration) -> RangeInclusive<u64> {
        let mut revisions = {
            let log = self.changes.lock();
            if since != log.latest || timeout.is_zero() {
                return log.window();
            }
            // Subscribe under the same lock as the check, before any writer
            // can advance the log. A burst needs only one wake-up.
            log.changed.subscribe()
        };
        let _ = tokio::time::timeout(timeout, revisions.changed()).await;
        self.changes.lock().window()
    }

    pub(crate) fn changes_after(&self, since: u64, limit: usize) -> ChangePage {
        let state = self.sessions.read();
        let log = self.changes.lock();
        let window = log.window();
        let reset = !window.contains(&since);
        let mut page = ChangePage {
            revision: log.latest,
            reset,
            has_more: false,
            items: Vec::new(),
            removed_ids: Vec::new(),
        };
        if reset || since == log.latest {
            return page;
        }
        let limit = if limit == 0 {
            PAGE_SIZE
        } else {
            limit.min(PAGE_SIZE)
        };
        let mut seen = HashSet::new();
        page.revision = since;
        for id in log.ids.range((since - window.start()) as usize..) {
            page.revision += 1;
            if !seen.insert(id) {
                continue;
            }
            match state.by_id.get(id) {
                Some(row) => page.items.push(row.to_summary()),
                None => page.removed_ids.push(id.clone()),
            }
            if seen.len() == limit {
                break;
            }
        }
        page.has_more = page.revision < log.latest;
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{CaptureRequest, DissectPatch};
    use mercury_core::Context;

    fn request(id: &str) -> CaptureRequest {
        CaptureRequest {
            id: id.into(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn revision_wait_matches_the_replay_window_even_after_rollover_and_reset() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        let check = |since| store.wait_for_revision(since, Duration::ZERO);
        assert_eq!(check(0).await, 0..=0);
        for _ in 0..WINDOW {
            store.note_change("row");
        }
        let end = WINDOW as u64;
        assert_eq!(check(0).await, 0..=end);
        store.note_change("row");
        assert_eq!(check(0).await, 1..=end + 1);
        store.note_reset();
        assert_eq!(check(end + 1).await, end + 2..=end + 2);
        store.note_change("row");
        assert_eq!(check(end + 2).await, end + 2..=end + 3);
    }

    #[test]
    fn changed_rows_are_coalesced_by_identity_and_deletions_are_replayed() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        let first = store.upsert(request("a")).unwrap();
        let cursor = store.get_page(0, 1, "").revision;
        assert!(cursor > 0 && first.revision == cursor);
        store.upsert(request("b")).unwrap();
        let changed = store
            .patch_dissect(
                "a",
                DissectPatch {
                    status: "parsed".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(changed.seq, first.seq);
        assert!(changed.revision > cursor);
        assert!(store.delete("b"));
        let page = store.changes_after(cursor, 0);
        assert!(!page.reset && !page.has_more);
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].dissect_status, "parsed");
        assert_eq!(page.removed_ids, ["b"]);
        assert_eq!(page.revision, store.revision());
        assert!(store.changes_after(page.revision, 0).items.is_empty());
    }

    #[test]
    fn pagination_cannot_skip_over_a_gap_and_clear_invalidates_older_cursors() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        for id in ["a", "b", "c"] {
            store.upsert(request(id)).unwrap();
        }
        let first = store.changes_after(0, 2);
        assert!(first.has_more && first.items.len() == 2);
        let next = store.changes_after(first.revision, 2);
        assert!(!next.has_more && next.items[0].id == "c");
        assert!(store.changes_after(next.revision + 1, 0).reset);
        store.clear().unwrap();
        assert!(store.changes_after(next.revision, 0).reset);
        let empty = store.get_page(0, 500, "").revision;
        assert!(!store.changes_after(empty, 0).reset);
        for _ in 0..WINDOW {
            store.note_change("old");
        }
        assert!(!store.changes_after(empty, 0).reset);
        store.note_change("new");
        assert!(store.changes_after(empty, 0).reset);
    }

    #[test]
    fn pruning_and_snapshot_replacement_reach_disconnected_consumers() {
        let dir = tempfile::tempdir().unwrap();
        let store = CaptureStore::open(Context::new(dir.path().into()));
        let path = dir.path().join("before.json");
        store.upsert(request("first")).unwrap();
        store.write_snapshot_to_file(&path, None).unwrap();
        store.set_history_limit(1).unwrap();
        let from = store.revision();
        store.upsert(request("second")).unwrap();
        let delta = store.changes_after(from, 0);
        assert_eq!(delta.items[0].id, "second");
        assert_eq!(delta.removed_ids, ["first"]);
        store.read_snapshot_from_file(&path).unwrap();
        assert!(store.changes_after(delta.revision, 0).reset);
        let cursor = store.revision();
        std::fs::write(&path, b"{").unwrap();
        assert!(store.read_snapshot_from_file(&path).is_err());
        assert_eq!(cursor, store.revision());
    }
}
