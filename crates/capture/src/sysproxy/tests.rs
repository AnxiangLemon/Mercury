use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tempfile::tempdir;

struct Fake {
    settings: Mutex<Snapshot>,
    journal: PathBuf,
    fail_read: AtomicBool,
    fail_writes: AtomicUsize,
    writes: AtomicUsize,
}

impl Fake {
    fn new(dir: &Path, settings: Snapshot) -> Arc<Self> {
        Arc::new(Self {
            settings: Mutex::new(settings),
            journal: dir.join(JOURNAL),
            fail_read: AtomicBool::new(false),
            fail_writes: AtomicUsize::new(0),
            writes: AtomicUsize::new(0),
        })
    }

    fn manager(self: &Arc<Self>) -> SystemProxy {
        SystemProxy::with_backend(self.clone(), Some(self.journal.clone()))
    }
}

impl Backend for Fake {
    fn needs_journal(&self) -> bool {
        true
    }

    fn read(&self) -> Result<Snapshot, String> {
        if self.fail_read.load(Ordering::Relaxed) {
            return Err("read failed".into());
        }
        Ok(self.settings.lock().clone())
    }

    fn replace(&self, expected: &Snapshot, next: &Snapshot) -> Result<(), String> {
        // Every modification, including a partial rollback, must have a
        // complete, readable undo record before its first write.
        let _: Change = serde_json::from_slice(&fs::read(&self.journal).unwrap()).unwrap();
        self.writes.fetch_add(1, Ordering::Relaxed);
        let mut current = self.settings.lock();
        assert_eq!(&*current, expected);
        if self
            .fail_writes
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
            .is_ok()
        {
            current.server.clone_from(&next.server);
            return Err("partial write".into());
        }
        *current = next.clone();
        Ok(())
    }
}

#[test]
fn isolated_proxies_are_independent() {
    let first = SystemProxy::isolated();
    let second = SystemProxy::isolated();
    first.set_proxy("127.0.0.1", 8888).unwrap();
    assert!(first.read_current().unwrap().enabled);
    assert!(!second.read_current().unwrap().enabled);
    assert!(first.show_winhttp_proxy().unwrap().is_empty());
    assert!(first.journal.is_none());
    first.restore().unwrap();
    assert_eq!(first.backend.read().unwrap(), Snapshot::default());
}

#[test]
fn no_heuristics_even_for_exact_default_or_similar_ports() {
    let dir = tempdir().unwrap();
    let original = Snapshot::new(true, "127.0.0.1:8888", "my-bypass");
    let fake = Fake::new(dir.path(), original.clone());
    let manager = fake.manager();
    manager.force_restore_if_stale(8888);
    manager.force_restore_if_stale(888);
    assert_eq!(fake.writes.load(Ordering::Relaxed), 0);
    assert_eq!(fake.read().unwrap(), original);
    manager.set_proxy("127.0.0.1", 888).unwrap();
    manager.restore().unwrap();
    assert_eq!(fake.read().unwrap(), original);
}

#[test]
fn crash_recovery_respects_the_writer_lock_and_custom_port() {
    let dir = tempdir().unwrap();
    let original = Snapshot::new(true, "other:8080", "original-bypass");
    let fake = Fake::new(dir.path(), original.clone());
    let writer = fake.manager();
    let restarted = fake.manager();
    writer.set_proxy("127.0.0.1", 9999).unwrap();
    assert!(restarted.recover_stale().is_err());
    assert!(restarted.set_proxy("127.0.0.1", 8081).is_err());
    assert!(fake.read().unwrap().server.unwrap().contains(":9999"));
    // Lose the in-memory state and release the file lock without running
    // restoration, as would happen on an abrupt process exit.
    writer.pending.lock().take();
    drop(writer);
    restarted.force_restore_if_stale(8888);
    assert_eq!(fake.read().unwrap(), original);
    assert!(!fake.journal.exists());
}

#[test]
fn restore_preserves_modifications_by_other_programs() {
    let dir = tempdir().unwrap();
    let fake = Fake::new(dir.path(), Snapshot::default());
    let manager = fake.manager();
    manager.set_proxy("127.0.0.1", 8888).unwrap();
    let new_settings = Snapshot::new(true, "other:8080", "new-bypass");
    *fake.settings.lock() = new_settings.clone();
    manager.restore().unwrap();
    assert_eq!(fake.read().unwrap(), new_settings);
    assert_eq!(fake.writes.load(Ordering::Relaxed), 1);
    assert!(!fake.journal.exists());

    manager.set_proxy("127.0.0.1", 8888).unwrap();
    fake.settings.lock().bypass = Some("user-change".into());
    manager.restore().unwrap();
    assert_eq!(
        fake.read().unwrap(),
        Snapshot::new(true, "other:8080", "user-change")
    );
}

#[test]
fn selecting_a_previously_disabled_server_respects_user_choice() {
    let dir = tempdir().unwrap();
    let fake = Fake::new(dir.path(), Snapshot::new(false, "other:8080", "old-bypass"));
    let manager = fake.manager();
    manager.set_proxy("127.0.0.1", 8888).unwrap();
    let user_choice = Snapshot::new(true, "other:8080", "my-bypass");
    *fake.settings.lock() = user_choice.clone();
    manager.restore().unwrap();
    assert_eq!(fake.read().unwrap(), user_choice);
}

#[test]
fn read_or_journal_failure_prevents_any_write() {
    let dir = tempdir().unwrap();
    let fake = Fake::new(dir.path(), Snapshot::default());
    fake.fail_read.store(true, Ordering::Relaxed);
    let manager = fake.manager();
    assert!(manager.set_proxy("127.0.0.1", 8888).is_err());
    assert!(!fake.journal.exists());
    fake.fail_read.store(false, Ordering::Relaxed);
    let missing = SystemProxy::with_backend(fake.clone(), None);
    assert!(missing.set_proxy("127.0.0.1", 8888).is_err());
    fs::write(&fake.journal, b"truncated").unwrap();
    assert!(manager.recover_stale().is_err());
    assert!(manager.set_proxy("127.0.0.1", 8888).is_err());
    assert_eq!(fs::read(&fake.journal).unwrap(), b"truncated");
    assert_eq!(fake.writes.load(Ordering::Relaxed), 0);
}

#[test]
fn partial_apply_is_rolled_back_and_failed_rollback_can_retry() {
    let dir = tempdir().unwrap();
    let fake = Fake::new(dir.path(), Snapshot::default());
    let manager = fake.manager();
    fake.fail_writes.store(1, Ordering::Relaxed);
    assert!(manager.set_proxy("127.0.0.1", 8888).is_err());
    assert_eq!(fake.read().unwrap(), Snapshot::default());
    assert!(!manager.is_set());
    assert!(!fake.journal.exists());

    fake.fail_writes.store(2, Ordering::Relaxed);
    assert!(manager.set_proxy("127.0.0.1", 8888).is_err());
    assert!(manager.is_set());
    assert!(fake.journal.exists());
    manager.restore().unwrap();
    assert!(!manager.is_set());
    assert!(!fake.journal.exists());
    assert_eq!(fake.read().unwrap(), Snapshot::default());
}

#[test]
fn failed_stop_retains_recovery_state_until_confirmed() {
    let dir = tempdir().unwrap();
    let fake = Fake::new(dir.path(), Snapshot::new(true, "other:8080", "old-bypass"));
    let original = fake.read().unwrap();
    let manager = fake.manager();
    manager.set_proxy("127.0.0.1", 8888).unwrap();
    fake.fail_read.store(true, Ordering::Relaxed);
    assert!(manager.restore().is_err());
    assert!(manager.is_set());
    assert!(fake.journal.exists());
    fake.fail_read.store(false, Ordering::Relaxed);
    fake.fail_writes.store(1, Ordering::Relaxed);
    assert!(manager.restore().is_err());
    assert!(manager.is_set());
    assert!(fake.journal.exists());
    manager.restore().unwrap();
    assert!(!manager.is_set());
    assert_eq!(fake.read().unwrap(), original);
    assert!(!fake.journal.exists());
}
