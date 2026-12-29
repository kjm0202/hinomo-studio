use hinomo_runtime::installer::{InstallProgress, ProgressScope};
use serde::Serialize;
use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OperationKind {
    Install,
    Preview,
    Uninstall,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OperationState {
    Running,
    Cancelling,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct OperationSnapshot {
    pub operation_id: String,
    pub revision: u64,
    pub engine_id: String,
    pub phase: String,
    pub message: String,
    pub state: OperationState,
    pub percent: Option<f64>,
    pub progress_scope: ProgressScope,
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub speed_bytes_per_sec: Option<u64>,
    pub eta_seconds: Option<u64>,
    pub current_item: Option<String>,
    pub target_path: Option<String>,
    pub started_at_unix_ms: u64,
    pub last_activity_unix_ms: u64,
    pub cancellable: bool,
    pub kind: OperationKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_index: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_total: Option<u32>,
}

pub type EngineInstallProgressEvent = OperationSnapshot;

#[derive(Debug, Clone, Serialize)]
pub struct PreviewProgressEvent {
    pub operation_id: String,
    pub revision: u64,
    pub engine_id: String,
    pub phase: String,
    pub message: String,
    pub state: OperationState,
    pub percent: Option<f64>,
    pub progress_scope: ProgressScope,
    pub downloaded_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub speed_bytes_per_sec: Option<u64>,
    pub eta_seconds: Option<u64>,
    pub current_item: Option<String>,
    pub target_path: Option<String>,
    pub started_at_unix_ms: u64,
    pub last_activity_unix_ms: u64,
    pub cancellable: bool,
    pub stage: Option<String>,
}

impl From<OperationSnapshot> for PreviewProgressEvent {
    fn from(s: OperationSnapshot) -> Self {
        Self {
            operation_id: s.operation_id,
            revision: s.revision,
            engine_id: s.engine_id,
            phase: s.phase,
            message: s.message,
            state: s.state,
            percent: s.percent,
            progress_scope: s.progress_scope,
            downloaded_bytes: s.downloaded_bytes,
            total_bytes: s.total_bytes,
            speed_bytes_per_sec: s.speed_bytes_per_sec,
            eta_seconds: s.eta_seconds,
            current_item: s.current_item.clone(),
            target_path: s.target_path,
            started_at_unix_ms: s.started_at_unix_ms,
            last_activity_unix_ms: s.last_activity_unix_ms,
            cancellable: s.cancellable,
            stage: s.current_item,
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

impl OperationSnapshot {
    fn advance(&mut self) -> Self {
        self.revision += 1;
        self.last_activity_unix_ms = self.last_activity_unix_ms.max(now_ms());
        self.clone()
    }

    pub(crate) fn apply_install(&mut self, p: &InstallProgress) {
        self.phase = serde_json::json!(p.phase).as_str().unwrap().into();
        self.message.clone_from(&p.message);
        self.step_index = p.step_index;
        self.step_total = p.step_total;
        self.percent = p.percent;
        self.progress_scope = p.progress_scope.unwrap_or(ProgressScope::Indeterminate);
        self.downloaded_bytes = p.downloaded_bytes;
        self.total_bytes = p.total_bytes;
        self.speed_bytes_per_sec = p.speed_bytes_per_sec;
        self.eta_seconds = p.eta_seconds;
        self.current_item.clone_from(&p.current_item);
        self.target_path.clone_from(&p.target_path);
        self.cancellable = p.cancellable.unwrap_or(true);
    }
}

struct Active {
    snapshot: OperationSnapshot,
    engines: Vec<String>,
    cancel: CancellationToken,
}

#[derive(Default)]
pub(crate) struct OperationRegistry(Mutex<HashMap<String, Active>>);

pub(crate) struct OperationHandle<'a> {
    registry: &'a OperationRegistry,
    pub initial: OperationSnapshot,
}

impl Drop for OperationHandle<'_> {
    fn drop(&mut self) {
        if let Some(active) = self.registry.lock().remove(&self.initial.operation_id) {
            active.cancel.cancel();
        }
    }
}

impl OperationRegistry {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Active>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn start(
        &self,
        kind: OperationKind,
        engine_id: &str,
        phase: &str,
        message: &str,
        target_path: Option<String>,
        cancellable: bool,
    ) -> Result<(OperationHandle<'_>, CancellationToken), String> {
        self.start_many(
            kind,
            vec![engine_id.into()],
            phase,
            message,
            target_path,
            cancellable,
        )
    }

    pub fn start_many(
        &self,
        kind: OperationKind,
        engines: Vec<String>,
        phase: &str,
        message: &str,
        target_path: Option<String>,
        cancellable: bool,
    ) -> Result<(OperationHandle<'_>, CancellationToken), String> {
        let mut active = self.lock();
        for op in active.values() {
            if let Some(id) = engines.iter().find(|id| op.engines.contains(id)) {
                return Err(format!("Engine {id} already has an active operation"));
            }
            if kind == OperationKind::Preview && op.snapshot.kind == kind {
                return Err("A preview is already active".into());
            }
        }
        let now = now_ms();
        let initial = OperationSnapshot {
            operation_id: Uuid::new_v4().to_string(),
            revision: 1,
            kind,
            engine_id: engines.first().ok_or("Missing engine")?.clone(),
            phase: phase.into(),
            message: message.into(),
            state: OperationState::Running,
            started_at_unix_ms: now,
            last_activity_unix_ms: now,
            target_path,
            cancellable,
            step_index: None,
            step_total: None,
            percent: None,
            progress_scope: ProgressScope::Indeterminate,
            downloaded_bytes: None,
            total_bytes: None,
            speed_bytes_per_sec: None,
            eta_seconds: None,
            current_item: None,
        };
        let cancel = CancellationToken::new();
        active.insert(
            initial.operation_id.clone(),
            Active {
                snapshot: initial.clone(),
                engines,
                cancel: cancel.clone(),
            },
        );
        Ok((
            OperationHandle {
                registry: self,
                initial,
            },
            cancel,
        ))
    }

    pub fn uses_engine(&self, id: &str) -> bool {
        self.lock()
            .values()
            .any(|op| op.engines.iter().any(|e| e == id))
    }

    pub fn update(
        &self,
        id: &str,
        patch: impl FnOnce(&mut OperationSnapshot),
    ) -> Option<OperationSnapshot> {
        let mut active = self.lock();
        let snapshot = &mut active.get_mut(id)?.snapshot;
        if snapshot.state != OperationState::Running {
            return None;
        }
        patch(snapshot);
        Some(snapshot.advance())
    }

    pub fn request_cancel_install(&self, engine_id: &str) -> Result<OperationSnapshot, String> {
        self.request_cancel(|s| s.kind == OperationKind::Install && s.engine_id == engine_id)
    }

    pub fn request_cancel_preview(&self) -> Result<OperationSnapshot, String> {
        self.request_cancel(|s| s.kind == OperationKind::Preview)
    }

    fn request_cancel(
        &self,
        matches: impl Fn(&OperationSnapshot) -> bool,
    ) -> Result<OperationSnapshot, String> {
        let mut active = self.lock();
        let op = active
            .values_mut()
            .find(|op| matches(&op.snapshot))
            .ok_or("No matching active operation")?;
        let s = &mut op.snapshot;
        if s.state == OperationState::Cancelling {
            return Ok(s.clone());
        }
        if !s.cancellable {
            return Err("Operation cannot be cancelled".into());
        }
        s.state = OperationState::Cancelling;
        s.message = "Cancelling".into();
        s.cancellable = false;
        op.cancel.cancel();
        Ok(s.advance())
    }

    pub fn finish(
        &self,
        id: &str,
        state: OperationState,
        message: &str,
    ) -> Option<OperationSnapshot> {
        if matches!(state, OperationState::Running | OperationState::Cancelling) {
            return None;
        }
        let mut s = self.lock().remove(id)?.snapshot;
        s.state = state;
        s.cancellable = false;
        s.message = message.into();
        if state == OperationState::Completed {
            s.percent = Some(100.0);
            s.progress_scope = ProgressScope::Overall;
        }
        Some(s.advance())
    }

    pub fn list_active(&self) -> Vec<OperationSnapshot> {
        self.lock().values().map(|op| op.snapshot.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_and_cancellation_commit_once() {
        let ops = OperationRegistry::default();
        let (handle, _) = ops
            .start(OperationKind::Install, "a", "start", "", None, true)
            .unwrap();
        let id = &handle.initial.operation_id;
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let cancel = scope.spawn(|| {
                barrier.wait();
                ops.request_cancel_install("a").ok()?;
                ops.finish(id, OperationState::Cancelled, "cancelled")
            });
            barrier.wait();
            let done = ops.finish(id, OperationState::Completed, "done");
            assert_ne!(done.is_some(), cancel.join().unwrap().is_some());
        });
        assert!(ops.update(id, |_| panic!()).is_none());
        assert!(ops.request_cancel_install("a").is_err());
        assert!(ops.list_active().is_empty());
    }

    #[test]
    fn revisions_advance_and_cancellation_rejects_late_progress() {
        let ops = OperationRegistry::default();
        let (handle, token) = ops
            .start(OperationKind::Install, "a", "start", "", None, true)
            .unwrap();
        let id = &handle.initial.operation_id;
        let update = ops.update(id, |s| s.percent = Some(20.0)).unwrap();
        let cancel = ops.request_cancel_install("a").unwrap();
        assert!(token.is_cancelled());
        assert!(ops.update(id, |_| panic!()).is_none());
        let end = ops
            .finish(id, OperationState::Cancelled, "cancelled")
            .unwrap();
        for pair in [&handle.initial, &update, &cancel, &end].windows(2) {
            assert_eq!(pair[1].revision, pair[0].revision + 1);
            assert!(pair[1].last_activity_unix_ms >= pair[0].last_activity_unix_ms);
        }
    }

    #[test]
    fn preview_reserves_all_engines_and_gpu() {
        let ops = OperationRegistry::default();
        let (preview, _) = ops
            .start_many(
                OperationKind::Preview,
                vec!["a".into(), "b".into()],
                "start",
                "",
                None,
                true,
            )
            .unwrap();
        for (kind, engine) in [
            (OperationKind::Install, "a"),
            (OperationKind::Uninstall, "b"),
            (OperationKind::Preview, "c"),
        ] {
            assert!(ops.start(kind, engine, "", "", None, false).is_err());
        }
        drop(preview);
        assert!(ops
            .start(OperationKind::Uninstall, "b", "", "", None, false)
            .is_ok());
    }

    #[test]
    fn list_active_restores_running_and_cancelling_snapshots() {
        let ops = OperationRegistry::default();
        let (install, _) = ops
            .start(OperationKind::Install, "a", "start", "", None, true)
            .unwrap();
        let (_preview, _) = ops
            .start(OperationKind::Preview, "b", "start", "", None, true)
            .unwrap();
        ops.update(&install.initial.operation_id, |s| s.step_index = Some(2))
            .unwrap();
        let cancel = ops.request_cancel_preview().unwrap();
        let restored = ops.list_active();
        assert_eq!(restored.len(), 2);
        assert!(restored
            .iter()
            .any(|s| s.state == OperationState::Running && s.step_index == Some(2)));
        assert!(restored
            .iter()
            .any(|s| s.state == OperationState::Cancelling
                && s.operation_id == cancel.operation_id
                && s.revision == cancel.revision));
    }
}
