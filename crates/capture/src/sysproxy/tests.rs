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
fn status_checks_the_applied_proxy_not_just_a_pending_journal() {
    let dir = tempdir().unwrap();
    let fake = Fake::new(dir.path(), Snapshot::default());
    let manager = fake.manager();
    assert_eq!(manager.status().state, "inactive");
    manager.set_proxy("127.0.0.1", 8888).unwrap();
    let applied = fake.read().unwrap();
    assert_eq!(manager.status().state, "active");
    // Matching values without our own lease do not constitute ownership.
    assert_eq!(fake.manager().status().state, "inactive");
    assert!(manager.retry_restore().is_err());
    assert_eq!(fake.read().unwrap(), applied);
    assert!(fake.journal.exists());

    fake.fail_read.store(true, Ordering::Relaxed);
    let status = manager.status();
    assert_eq!(status.state, "unknown");
    assert!(status.server.is_empty());
    assert!(status.message.contains("read failed"));
    fake.fail_read.store(false, Ordering::Relaxed);
    assert_eq!(manager.status().state, "active");

    fake.settings.lock().enabled = Some(0);
    assert_eq!(manager.status().state, "changed");
    *fake.settings.lock() = applied;
    fake.settings.lock().bypass = Some("changed".into());
    assert_eq!(manager.status().state, "changed");
    let other = Snapshot::new(true, "127.0.0.1:7890", CAPTURE_BYPASS);
    *fake.settings.lock() = other.clone();
    let status = manager.status();
    assert_eq!(status.state, "changed");
    assert_eq!(status.server, "127.0.0.1:7890");
    assert!(status.message.contains("8888"));
    manager.restore().unwrap();
    assert_eq!(manager.status().state, "inactive");
    assert_eq!(fake.read().unwrap(), other);
    assert_eq!(fake.writes.load(Ordering::Relaxed), 1);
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
    assert_eq!(restarted.status().state, "recoveryPending");
    assert!(restarted.retry_restore().is_err());
    assert!(restarted.set_proxy("127.0.0.1", 8081).is_err());
    assert!(fake.read().unwrap().server.unwrap().contains(":9999"));
    // Lose the in-memory state and release the file lock without running
    // restoration, as would happen on an abrupt process exit.
    writer.state.lock().pending.take();
    drop(writer);
    restarted.force_restore_if_stale(8888);
    assert_eq!(restarted.status().state, "inactive");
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
    assert_eq!(manager.status().state, "recoveryPending");
    assert!(!manager.status().message.is_empty());
    assert!(manager.retry_restore().is_err());
    assert!(manager.set_proxy("127.0.0.1", 8888).is_err());
    assert_eq!(fs::read(&fake.journal).unwrap(), b"truncated");
    assert_eq!(fake.writes.load(Ordering::Relaxed), 0);
    fs::remove_file(&fake.journal).unwrap();
    manager.retry_restore().unwrap();
    assert_eq!(manager.status().state, "inactive");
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
    assert_eq!(manager.status().state, "recoveryPending");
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
    assert_eq!(manager.status().state, "recoveryPending");
    assert!(manager.status().message.contains("read failed"));
    assert!(manager.is_set());
    assert!(fake.journal.exists());
    fake.fail_read.store(false, Ordering::Relaxed);
    fake.fail_writes.store(1, Ordering::Relaxed);
    assert!(manager.restore().is_err());
    assert!(manager.status().message.contains("partial write"));
    assert!(manager.is_set());
    assert!(fake.journal.exists());
    manager.restore().unwrap();
    assert!(!manager.is_set());
    assert_eq!(manager.status().state, "inactive");
    assert_eq!(fake.read().unwrap(), original);
    assert!(!fake.journal.exists());
}

#[test]
fn failed_startup_recovery_can_retry_without_overwriting_a_new_proxy() {
    let dir = tempdir().unwrap();
    let fake = Fake::new(dir.path(), Snapshot::default());
    let writer = fake.manager();
    writer.set_proxy("127.0.0.1", 8888).unwrap();
    writer.state.lock().pending.take();
    drop(writer);
    fake.fail_read.store(true, Ordering::Relaxed);
    let manager = fake.manager();
    assert!(manager.recover_stale().is_err());
    fake.fail_read.store(false, Ordering::Relaxed);
    let other = Snapshot::new(true, "127.0.0.1:7890", "my-bypass");
    *fake.settings.lock() = other.clone();
    assert_eq!(manager.status().state, "recoveryPending");
    manager.retry_restore().unwrap();
    assert_eq!(manager.status().state, "inactive");
    assert_eq!(fake.read().unwrap(), other);
    assert_eq!(fake.writes.load(Ordering::Relaxed), 1);
    assert!(!fake.journal.exists());
}

#[test]
fn manual_retry_clears_the_error_and_restores_the_original_snapshot() {
    let dir = tempdir().unwrap();
    let original = Snapshot::new(false, "other:8080", "old-bypass");
    let fake = Fake::new(dir.path(), original.clone());
    let manager = fake.manager();
    manager.set_proxy("127.0.0.1", 8888).unwrap();
    fake.fail_read.store(true, Ordering::Relaxed);
    assert!(manager.restore().is_err());
    assert!(manager.retry_restore().is_err());
    fake.fail_read.store(false, Ordering::Relaxed);
    assert_eq!(manager.status().state, "recoveryPending");
    manager.retry_restore().unwrap();
    let status = manager.status();
    assert_eq!(status.state, "inactive");
    assert!(status.message.is_empty());
    assert_eq!(fake.read().unwrap(), original);
    assert!(!fake.journal.exists());
}

#[test]
fn windows_normalized_bare_endpoint_stays_active_and_rolls_back_cleanly() {
    let dir = tempdir().unwrap();
    let original = Snapshot::default();
    let fake = Fake::new(dir.path(), original.clone());
    let manager = fake.manager();
    manager.set_proxy("127.0.0.1", 8888).unwrap();
    // Simulate Windows Settings UI rewriting "http=127.0.0.1:8888;https=127.0.0.1:8888" to "127.0.0.1:8888".
    fake.settings.lock().server = Some("127.0.0.1:8888".into());
    assert_eq!(manager.status().state, "active");
    fake.settings.lock().bypass = Some("<local>".into());
    let changed = manager.status();
    assert_eq!(changed.state, "changed");
    assert!(changed.message.contains("绕过列表"));
    manager.restore().unwrap();
    assert_eq!(manager.status().state, "inactive");
    assert_eq!(
        fake.read().unwrap(),
        Snapshot {
            enabled: None,
            server: None,
            bypass: Some("<local>".into()),
        }
    );
}
