//! All work started for a listener shares a cancellation scope, including HTTP/2
//! stream tasks and upgraded connections. Stopping does not affect the next run.
use std::future::Future;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

tokio::task_local! { static CURRENT: Session; }

#[derive(Clone)]
pub(crate) struct Session {
    id: u64,
    cancel: CancellationToken,
    tasks: TaskTracker,
}

impl Default for Session {
    fn default() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            cancel: CancellationToken::new(),
            tasks: TaskTracker::new(),
        }
    }
}

pub(super) fn current_id() -> u64 {
    CURRENT.try_with(|s| s.id).unwrap_or_default()
}

impl Session {
    pub fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        let cancel = self.cancel.clone();
        self.tasks.spawn(CURRENT.scope(self.clone(), async move {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {},
                _ = task => {},
            }
        }));
    }

    pub fn stop(&self) {
        self.cancel.cancel();
        self.tasks.close();
    }

    pub fn draining(&self) -> bool {
        self.cancel.is_cancelled() && !self.tasks.is_empty()
    }

    pub(super) async fn finish_responses(&self) {
        self.tasks.close();
        self.tasks.wait().await;
    }

    pub async fn drain(&self) -> Result<(), String> {
        tokio::time::timeout(Duration::from_secs(5), self.tasks.wait())
            .await
            .map_err(|_| "等待代理连接退出超时".to_owned())
    }
}

pub(super) fn spawn(task: impl Future<Output = ()> + Send + 'static) {
    CURRENT
        .try_with(Clone::clone)
        .unwrap_or_default()
        .spawn(task);
}

/// Once submitted, blocking writes run to completion. Draining the session
/// must include them even when its connection task has been cancelled.
pub(super) fn blocking<T: Send + 'static>(
    job: impl FnOnce() -> T + Send + 'static,
) -> tokio::task::JoinHandle<T> {
    match CURRENT.try_with(Clone::clone) {
        Ok(session) => session.tasks.spawn_blocking(job),
        Err(_) => tokio::task::spawn_blocking(job),
    }
}

/// A streaming response must persist its final byte counters even if stopped.
/// Its I/O loop handles cancellation; drain still waits for the final write.
pub(super) fn spawn_finalizing<F: Future<Output = ()> + Send + 'static>(
    task: impl FnOnce(CancellationToken) -> F,
) {
    let run = CURRENT.try_with(Clone::clone).unwrap_or_default();
    run.tasks
        .spawn(CURRENT.scope(run.clone(), task(run.cancel.clone())));
}

#[derive(Clone, Copy)]
pub(super) struct SessionExecutor;

impl<F: Future<Output = ()> + Send + 'static> hyper::rt::Executor<F> for SessionExecutor {
    fn execute(&self, task: F) {
        spawn(task);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn drain_waits_for_an_already_running_store_write() {
        let run = Session::default();
        let (started, wait) = tokio::sync::oneshot::channel();
        let (release, writing) = std::sync::mpsc::channel();
        run.spawn(async move {
            let _ = blocking(move || {
                started.send(()).unwrap();
                writing.recv_timeout(Duration::from_secs(3)).unwrap();
            })
            .await;
        });
        wait.await.unwrap();
        assert!(!run.draining());
        run.stop();
        assert!(run.draining());
        assert!(
            tokio::time::timeout(Duration::from_millis(30), run.drain())
                .await
                .is_err()
        );
        release.send(()).unwrap();
        run.drain().await.unwrap();
        assert!(!run.draining());
    }

    #[tokio::test]
    async fn cancellation_drains_nested_tasks() {
        let run = Session::default();
        let (started, wait) = tokio::sync::oneshot::channel();
        let (held, mut closed) = tokio::sync::oneshot::channel::<()>();
        run.spawn(async move {
            spawn(async move {
                let _held = held;
                started.send(()).unwrap();
                std::future::pending::<()>().await;
            });
        });
        wait.await.unwrap();
        run.stop();
        run.drain().await.unwrap();
        assert_eq!(
            closed.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        );
    }
}
