use super::{ComputeBackend, SchedulerError};
use crate::supervisor::{AttemptReport, RecoveryError, Supervisor, SupervisorError};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub(super) struct GpuGate {
    state: Mutex<GateState>,
    pub(super) notify: Notify,
}
#[derive(Default)]
struct GateState {
    active: bool,
    paused: bool,
    blocked: GpuBlock,
    next: u64,
    waiting: Vec<Waiter>,
}
#[derive(Default)]
enum GpuBlock {
    #[default]
    Ready,
    LocalTimeout {
        resume_requested: bool,
    },
    TreeUnconfirmed(PathBuf),
}
struct Waiter {
    id: u64,
    local: bool,
    priority: i32,
    video_finished: Option<Arc<AtomicBool>>,
}
struct Registration {
    gate: Arc<GpuGate>,
    id: u64,
}
impl Drop for Registration {
    fn drop(&mut self) {
        self.gate
            .state
            .lock()
            .unwrap()
            .waiting
            .retain(|waiter| waiter.id != self.id);
        self.gate.notify.notify_waiters();
    }
}
pub(super) struct GpuLease {
    gate: Arc<GpuGate>,
    pub(super) recovering: bool,
}
impl GpuLease {
    pub(super) async fn wait_encoder(
        &self,
        child: &mut tokio::process::Child,
        workspace: &Path,
        cancel: &CancellationToken,
    ) -> Result<std::process::ExitStatus, SchedulerError> {
        let status = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                let _ = child.start_kill();
                crate::supervisor::wait_child(child.wait(), std::time::Duration::from_secs(5)).await
                    .map(|_| None)
            }
            result = child.wait() => result.map(Some).map_err(|_| crate::supervisor::SupervisorError::TreeTermination),
        };
        status
            .map_err(|_| {
                self.gate.block_tree(workspace);
                SchedulerError::GpuUnavailable
            })?
            .ok_or(SchedulerError::Cancelled)
    }

    pub(super) fn confirm_recovered(&mut self) {
        if self.recovering {
            let mut state = self.gate.state.lock().unwrap();
            if matches!(state.blocked, GpuBlock::LocalTimeout { .. }) {
                state.blocked = GpuBlock::Ready;
            }
            self.recovering = false;
        }
    }
}
impl Drop for GpuLease {
    fn drop(&mut self) {
        let mut state = self.gate.state.lock().unwrap();
        if self.recovering && matches!(state.blocked, GpuBlock::LocalTimeout { .. }) {
            state.blocked = GpuBlock::LocalTimeout {
                resume_requested: false,
            };
        }
        state.active = false;
        drop(state);
        self.gate.notify.notify_waiters();
    }
}

impl GpuGate {
    pub(super) fn accept_attempt(
        &self,
        workspace: &Path,
        report: Result<AttemptReport, SupervisorError>,
        backend: ComputeBackend,
    ) -> Result<AttemptReport, SchedulerError> {
        match report {
            Ok(report) if report.tree_terminated => Ok(report),
            Ok(_) | Err(SupervisorError::TreeTermination) => {
                self.block_tree(workspace);
                Err(SchedulerError::GpuUnavailable)
            }
            Err(SupervisorError::Gpu(RecoveryError::Timeout))
                if backend == ComputeBackend::AppleMps =>
            {
                Err(SchedulerError::AppleMemoryPressure)
            }
            Err(_) => Err(SchedulerError::StageFailed),
        }
    }

    pub(super) fn check_tree(&self) -> Result<(), SchedulerError> {
        if matches!(
            self.state.lock().unwrap().blocked,
            GpuBlock::TreeUnconfirmed(_)
        ) {
            return Err(SchedulerError::GpuUnavailable);
        }
        Ok(())
    }

    pub(super) fn must_preserve(&self, workspace: &Path) -> bool {
        matches!(&self.state.lock().unwrap().blocked, GpuBlock::TreeUnconfirmed(path) if path == workspace)
    }

    pub(super) fn block_tree(&self, workspace: &Path) {
        eprintln!(
            "engine termination unconfirmed, GPU blocked, preserving workspace {:?}",
            workspace.file_name()
        );
        self.state.lock().unwrap().blocked = GpuBlock::TreeUnconfirmed(workspace.to_owned());
        self.notify.notify_waiters();
    }
    pub(super) fn block_local_timeout(&self) {
        let mut state = self.state.lock().unwrap();
        if !matches!(state.blocked, GpuBlock::TreeUnconfirmed(_)) {
            state.blocked = GpuBlock::LocalTimeout {
                resume_requested: false,
            };
        }
        drop(state);
        self.notify.notify_waiters();
    }
    pub(super) fn resume(&self) {
        let mut state = self.state.lock().unwrap();
        state.paused = false;
        if matches!(state.blocked, GpuBlock::LocalTimeout { .. }) {
            state.blocked = GpuBlock::LocalTimeout {
                resume_requested: true,
            };
        }
        drop(state);
        self.notify.notify_waiters();
    }
    pub(super) fn set_paused(&self, paused: bool) {
        self.state.lock().unwrap().paused = paused;
        self.notify.notify_waiters();
    }
    pub(super) async fn wait_unpaused(
        &self,
        cancel: &CancellationToken,
    ) -> Result<(), SchedulerError> {
        loop {
            let notification = self.notify.notified();
            tokio::pin!(notification);
            notification.as_mut().enable();
            if cancel.is_cancelled() {
                return Err(SchedulerError::Cancelled);
            }
            if !self.state.lock().unwrap().paused {
                return Ok(());
            }
            tokio::select! { _ = cancel.cancelled() => return Err(SchedulerError::Cancelled), _ = &mut notification => {} }
        }
    }
    pub(super) async fn acquire(
        self: &Arc<Self>,
        local: bool,
        priority: i32,
        cancel: &CancellationToken,
    ) -> Result<GpuLease, SchedulerError> {
        self.acquire_when(local, priority, cancel, None).await
    }

    pub(super) async fn acquire_encoder(
        self: &Arc<Self>,
        supervisor: &Supervisor,
        priority: i32,
        cancel: &CancellationToken,
    ) -> Result<GpuLease, SchedulerError> {
        let mut lease = self.acquire(false, priority, cancel).await?;
        if lease.recovering {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(SchedulerError::Cancelled),
                result = supervisor.check_available(1) => {
                    // A healthy unified-memory device has no discrete VRAM reading.
                    if supervisor.backend() == ComputeBackend::AppleMps && result == Err(RecoveryError::Timeout) {
                        return Err(SchedulerError::AppleMemoryPressure);
                    }
                    if result.is_err() {
                        return Err(SchedulerError::GpuUnavailable);
                    }
                }
            }
            lease.confirm_recovered();
        }
        Ok(lease)
    }

    pub(super) async fn acquire_after_video(
        self: &Arc<Self>,
        priority: i32,
        cancel: &CancellationToken,
        video_finished: Arc<AtomicBool>,
    ) -> Result<GpuLease, SchedulerError> {
        self.acquire_when(true, priority, cancel, Some(video_finished))
            .await
    }

    async fn acquire_when(
        self: &Arc<Self>,
        local: bool,
        priority: i32,
        cancel: &CancellationToken,
        video_finished: Option<Arc<AtomicBool>>,
    ) -> Result<GpuLease, SchedulerError> {
        let id = {
            let mut state = self.state.lock().unwrap();
            let id = state.next;
            state.next += 1;
            state.waiting.push(Waiter {
                id,
                local,
                priority,
                video_finished,
            });
            id
        };
        let registration = Registration {
            gate: self.clone(),
            id,
        };
        self.notify.notify_waiters();
        loop {
            let notification = self.notify.notified();
            tokio::pin!(notification);
            notification.as_mut().enable();
            if cancel.is_cancelled() {
                return Err(SchedulerError::Cancelled);
            }
            let granted = {
                let mut state = self.state.lock().unwrap();
                if matches!(
                    state.blocked,
                    GpuBlock::TreeUnconfirmed(_)
                        | GpuBlock::LocalTimeout {
                            resume_requested: false
                        }
                ) {
                    return Err(SchedulerError::GpuUnavailable);
                }
                let next = state
                    .waiting
                    .iter()
                    .filter(|waiter| {
                        waiter
                            .video_finished
                            .as_ref()
                            .is_none_or(|finished| finished.load(Ordering::Acquire))
                    })
                    .max_by_key(|waiter| {
                        (
                            waiter.local,
                            if waiter.local { 0 } else { waiter.priority },
                            std::cmp::Reverse(waiter.id),
                        )
                    })
                    .map(|waiter| waiter.id);
                if !state.active && !state.paused && next == Some(id) {
                    state.active = true;
                    Some(matches!(
                        state.blocked,
                        GpuBlock::LocalTimeout {
                            resume_requested: true
                        }
                    ))
                } else {
                    None
                }
            };
            if let Some(recovering) = granted {
                drop(registration);
                return Ok(GpuLease {
                    gate: self.clone(),
                    recovering,
                });
            }
            tokio::select! { _ = cancel.cancelled() => return Err(SchedulerError::Cancelled), _ = &mut notification => {} }
        }
    }
}
