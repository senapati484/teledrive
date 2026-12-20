//! Local Device Backup is explicit and independent of Telegram catalog/transfer jobs.
use crate::backup_engine::{BackupEngine, BackupView, Schedule, now_unix_ms};
use std::{
    io,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::task::JoinHandle;

#[derive(Clone, Debug)]
pub enum BackupRequest {
    /// Replace all relative exclude rules after validation.
    Exclusions(Vec<String>),
    /// Verify objects against the manifest and re-copy damaged entries.
    Repair,
    Add(PathBuf),
    Remove(u64),
    SetSchedule(Schedule),
    Run,
    Cancel,
}

#[derive(Clone, Debug, Default)]
pub struct BackupSnapshot {
    pub view: Option<Arc<BackupView>>,
    pub running: bool,
    pub cancelling: bool,
    pub error: Option<&'static str>,
}

type RunResult = Result<io::Result<BackupView>, tokio::task::JoinError>;

#[derive(Default)]
pub(crate) struct BackupRuntime {
    engine: Option<BackupEngine>,
    pub snapshot: BackupSnapshot,
    pending: Option<JoinHandle<io::Result<BackupView>>>,
    cancel: Option<Arc<AtomicBool>>,
    retry_after: u64,
}
impl BackupRuntime {
    pub async fn open(profile: PathBuf) -> Self {
        let mut rt = Self::default();
        {
            match tokio::task::spawn_blocking(move || {
                let engine = BackupEngine::open(&profile)?;
                let view = engine.view()?;
                Ok::<_, io::Error>((engine, view))
            })
            .await
            {
                Ok(Ok((engine, view))) => {
                    rt.engine = Some(engine);
                    rt.snapshot.view = Some(Arc::new(view));
                }
                _ => rt.snapshot.error = Some("Could not open the protected local backup store"),
            }
        }
        rt
    }

    pub async fn request(&mut self, request: BackupRequest) {
        if matches!(request, BackupRequest::Cancel) {
            if let Some(flag) = &self.cancel {
                flag.store(true, Ordering::Release);
                self.snapshot.cancelling = true;
            }
            return;
        }
        if self.pending.is_some() {
            return;
        }
        self.snapshot.error = None;
        let Some(engine) = self.engine.clone() else {
            self.snapshot.error = Some("Local Device Backup is not available for this profile");
            return;
        };
        if matches!(request, BackupRequest::Run | BackupRequest::Repair) {
            self.start(engine, matches!(request, BackupRequest::Repair), false);
            return;
        }

        let outcome = tokio::task::spawn_blocking(move || match request {
            BackupRequest::Add(path) => engine.add_source(&path),
            BackupRequest::Remove(id) => engine.remove_source(id),
            BackupRequest::SetSchedule(schedule) => engine.set_schedule(schedule),
            BackupRequest::Exclusions(patterns) => engine.set_exclusions(patterns),
            BackupRequest::Run | BackupRequest::Cancel | BackupRequest::Repair => unreachable!(),
        })
        .await;
        match outcome {
            Ok(Ok(view)) => {
                self.snapshot.view = Some(Arc::new(view));
                self.retry_after = 0;
            }
            _ => self.snapshot.error = Some("Could not apply the local backup setting"),
        }
    }

    fn start(&mut self, engine: BackupEngine, verify: bool, on_change: bool) {
        if self
            .snapshot
            .view
            .as_ref()
            .is_none_or(|v| v.sources.is_empty())
        {
            self.snapshot.error = Some("Add at least one local source folder first");
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(Arc::clone(&cancel));
        self.snapshot.running = true;
        self.snapshot.cancelling = false;
        self.pending = Some(tokio::task::spawn_blocking(move || {
            engine.copy_sources(cancel.as_ref(), verify, on_change)
        }));
    }

    pub fn delay(&self) -> Option<Duration> {
        if self.pending.is_some() {
            return None;
        }
        let view = self.snapshot.view.as_ref()?;
        if view.sources.is_empty() {
            return None;
        }
        let due = view.next_due_unix_ms?.max(self.retry_after);
        // Wall-clock corrections do not leave a many-hour stale timer.
        Some(Duration::from_millis(
            due.saturating_sub(now_unix_ms()).min(60_000),
        ))
    }

    pub fn tick(&mut self) -> bool {
        let now = now_unix_ms();
        if self.pending.is_some()
            || self.retry_after > now
            || self.snapshot.view.as_ref().is_none_or(|v| !v.is_due(now))
        {
            return false;
        }
        let Some(engine) = self.engine.clone() else {
            return false;
        };
        let watch = self
            .snapshot
            .view
            .as_ref()
            .is_some_and(|v| v.schedule == Schedule::OnChange);
        self.start(engine, false, watch);
        self.snapshot.running
    }

    pub async fn completed(&mut self) -> RunResult {
        if let Some(task) = self.pending.as_mut() {
            task.await
        } else {
            std::future::pending().await
        }
    }

    pub fn finished(&mut self, result: RunResult) {
        self.pending.take();
        self.cancel = None;
        self.snapshot.running = false;
        self.snapshot.cancelling = false;
        match result {
            Ok(Ok(view)) => {
                self.snapshot.view = Some(Arc::new(view));
                self.retry_after = now_unix_ms().saturating_add(30_000);
            }
            _ => {
                // A broken disk or cancelled/failed initialize cannot busy-spin.
                self.snapshot.error =
                    Some("The local backup did not complete; source files were not changed");
                self.retry_after = now_unix_ms().saturating_add(15 * 60_000);
            }
        }
    }

    pub async fn shutdown(&mut self) {
        if let Some(flag) = &self.cancel {
            flag.store(true, Ordering::Release);
        }
        if let Some(task) = self.pending.take() {
            let _ = task.await;
        }
    }
}

pub(crate) async fn wait_tick(delay: Option<Duration>) {
    match delay {
        Some(delay) => tokio::time::sleep(delay).await,
        None => std::future::pending().await,
    }
}
