use super::dto::default_true;
use super::{AppRuntime, JobSummary};
use hinomo_core::domain::HardwareTier;
use hinomo_runtime::power::{
    OsPowerExecutor, PowerAction, PowerExecutionPlan, PowerExecutor, PowerOutcome,
};
#[cfg(target_os = "macos")]
use hinomo_runtime::supervisor::apple::MacHardware;
use serde::{Deserialize, Serialize};
#[cfg(target_os = "linux")]
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Serialize)]
pub struct SystemResourcesResponse {
    pub compute_backend: hinomo_runtime::catalog::ComputeBackend,
    #[cfg(target_os = "macos")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mac_hardware: Option<&'static MacHardware>,
    pub unified_memory_ready: Option<bool>,
    pub detected: bool,
    pub tier: HardwareTier,
    pub total_vram_mb: u64,
    pub available_vram_mb: u64,
    pub total_ram_gb: u64,
}

fn ram_bytes() -> Option<u64> {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetPhysicallyInstalledSystemMemory(total_kib: *mut u64) -> i32;
        }
        let mut kib = 0u64;
        // SAFETY: Windows writes one u64 to the caller-owned output buffer.
        if unsafe { GetPhysicallyInstalledSystemMemory(&mut kib) } == 0 {
            return None;
        }
        kib.checked_mul(1024)
    }
    #[cfg(target_os = "linux")]
    {
        fs::read_to_string("/proc/meminfo")
            .ok()?
            .lines()
            .find_map(|line| line.strip_prefix("MemTotal:"))?
            .split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()?
            .checked_mul(1024)
    }
    #[cfg(target_os = "macos")]
    {
        hinomo_runtime::supervisor::apple::unified_memory_bytes()
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

fn default_power_grace_seconds() -> u64 {
    60
}

#[derive(Debug, Deserialize)]
pub struct SchedulePowerActionInput {
    pub action: PowerAction,
    #[serde(default = "default_power_grace_seconds")]
    pub grace_seconds: u64,
    #[serde(default = "default_true")]
    pub only_if_all_succeeded: bool,
    #[serde(default)]
    pub tracked_job_ids: Vec<String>,
}
#[derive(Debug, Serialize)]
pub struct PowerActionStatusResponse {
    pub scheduled: bool,
    pub action: PowerAction,
    pub status: String,
}
#[derive(Debug, Clone, Serialize)]
pub struct PowerCountdownEvent {
    pub action: PowerAction,
    pub remaining_seconds: u64,
    pub status: String,
    pub message: Option<String>,
}

pub(super) struct ProtectedWork(Arc<AtomicU64>);

impl Drop for ProtectedWork {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

pub(super) fn queue_blocks_power(
    jobs: &[JobSummary],
    ids: &[String],
    require_success: bool,
) -> bool {
    jobs.iter()
        .any(|j| matches!(j.state.as_str(), "running" | "queued"))
        || (require_success && ids.is_empty())
        || ids.iter().any(|id| {
            !jobs
                .iter()
                .any(|j| j.id == *id && (!require_success || j.state == "completed"))
        })
}

pub(super) enum PowerState {
    Idle,
    Countdown(CancellationToken),
    Executing,
    Updating,
}

impl AppRuntime {
    pub async fn get_system_resources(&self) -> SystemResourcesResponse {
        let (gpu, ram) = tokio::join!(
            self.detect_hardware_tier(),
            tokio::task::spawn_blocking(ram_bytes)
        );
        SystemResourcesResponse {
            compute_backend: self.catalog.backend(),
            #[cfg(target_os = "macos")]
            mac_hardware: if self.apple_mps() {
                Some(MacHardware::detect().await)
            } else {
                None
            },
            unified_memory_ready: self.gpu_monitor.unified_memory_ready().ok(),
            detected: gpu.detected,
            tier: gpu.tier,
            total_vram_mb: gpu.total_vram_mb,
            available_vram_mb: gpu.available_vram_mb,
            total_ram_gb: ram.ok().flatten().unwrap_or_default().div_ceil(1 << 30),
        }
    }

    pub(super) fn lock_power(&self) -> Result<std::sync::MutexGuard<'_, PowerState>, String> {
        self.power
            .lock()
            .map_err(|_| "power state unavailable".to_string())
    }

    pub(super) fn reserve_job_start(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, PowerState>, String> {
        let guard = self.lock_power()?;
        match &*guard {
            PowerState::Updating => return Err("update in progress".into()),
            PowerState::Executing => return Err("power action in progress".into()),
            PowerState::Countdown(token) => token.cancel(),
            PowerState::Idle => {}
        }
        Ok(guard)
    }

    pub(crate) fn reserve_update(
        &self,
    ) -> Result<UpdateReservation<'_>, hinomo_runtime::portable::Error> {
        use hinomo_runtime::portable::Error::Busy;
        let mut guard = self.lock_power().map_err(|_| Busy)?;
        if !matches!(*guard, PowerState::Idle)
            || self.power_blocked(false, &[]).map_err(|_| Busy)?
            || !self.list_active_operations().is_empty()
        {
            return Err(Busy);
        }
        *guard = PowerState::Updating;
        Ok(UpdateReservation(self))
    }

    pub fn cancel_power_action(&self) -> Result<bool, String> {
        if let PowerState::Countdown(token) = &*self.lock_power()? {
            if !token.is_cancelled() {
                token.cancel();
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn begin_protected_work(&self) -> Result<ProtectedWork, String> {
        let _guard = self.reserve_job_start()?;
        self.protected_work.fetch_add(1, Ordering::Release);
        Ok(ProtectedWork(self.protected_work.clone()))
    }

    pub(super) fn power_blocked(
        &self,
        require_success: bool,
        ids: &[String],
    ) -> Result<bool, String> {
        Ok(self.protected_work.load(Ordering::Acquire) != 0
            || queue_blocks_power(&self.list_jobs()?, ids, require_success))
    }

    pub fn schedule_power_action(
        self: &Arc<Self>,
        input: SchedulePowerActionInput,
        emit: impl Fn(PowerCountdownEvent) -> Result<(), String> + Send + Sync + 'static,
    ) -> Result<PowerActionStatusResponse, String> {
        if self.apple_mps() {
            return Err("Power scheduling is unavailable on macOS".into());
        }
        self.schedule_with_executor(input, emit, Arc::new(OsPowerExecutor))
    }

    pub(super) fn schedule_with_executor(
        self: &Arc<Self>,
        input: SchedulePowerActionInput,
        emit: impl Fn(PowerCountdownEvent) -> Result<(), String> + Send + Sync + 'static,
        executor: Arc<dyn PowerExecutor>,
    ) -> Result<PowerActionStatusResponse, String> {
        let SchedulePowerActionInput {
            action,
            grace_seconds,
            only_if_all_succeeded,
            tracked_job_ids,
        } = input;
        let mut guard = self.lock_power()?;
        if action == PowerAction::None
            || !matches!(*guard, PowerState::Idle)
            || self.power_blocked(only_if_all_succeeded, &tracked_job_ids)?
        {
            drop(guard);
            emit(PowerCountdownEvent {
                action,
                remaining_seconds: 0,
                status: "skipped".into(),
                message: None,
            })?;
            return Ok(PowerActionStatusResponse {
                scheduled: false,
                action,
                status: "skipped".into(),
            });
        }
        let token = CancellationToken::new();
        *guard = PowerState::Countdown(token.clone());
        drop(guard);
        let countdown = move |remaining_seconds| PowerCountdownEvent {
            action,
            remaining_seconds,
            status: "countdown".into(),
            message: None,
        };
        if let Err(error) = emit(countdown(grace_seconds)) {
            token.cancel();
            *self.lock_power()? = PowerState::Idle;
            return Err(error);
        }
        let runtime = self.clone();
        tokio::spawn(async move {
            let plan = PowerExecutionPlan {
                action,
                grace_seconds,
            };
            let mut blocked = None;
            let outcome = plan
                .run(executor.as_ref(), &token, |remaining_seconds| {
                    if remaining_seconds != grace_seconds {
                        if let Err(error) = emit(countdown(remaining_seconds)) {
                            blocked = Some(error);
                            token.cancel();
                            return;
                        }
                    }
                    if remaining_seconds == 0 {
                        let check = runtime.lock_power().and_then(|mut state| {
                            if token.is_cancelled() {
                                return Ok(());
                            }
                            if runtime.power_blocked(only_if_all_succeeded, &tracked_job_ids)? {
                                return Err("job state prevents power action".into());
                            }
                            *state = PowerState::Executing;
                            Ok(())
                        });
                        if let Err(reason) = check {
                            blocked = Some(reason);
                            token.cancel();
                        }
                    }
                })
                .await;
            let (status, message) = match outcome {
                Ok(PowerOutcome::Executed(_)) => ("executed", None),
                Ok(PowerOutcome::Cancelled) if blocked.is_none() => ("cancelled", None),
                Ok(_) => ("skipped", blocked),
                Err(e) => ("failed", Some(e.to_string())),
            };
            if let Ok(mut guard) = runtime.lock_power() {
                *guard = PowerState::Idle;
            }
            if emit(PowerCountdownEvent {
                action,
                remaining_seconds: 0,
                status: status.into(),
                message,
            })
            .is_err()
            {
                eprintln!("Failed to deliver terminal power event: {status}");
            }
        });
        Ok(PowerActionStatusResponse {
            scheduled: true,
            action,
            status: "countdown".into(),
        })
    }
}

pub(crate) struct UpdateReservation<'a>(&'a AppRuntime);
impl Drop for UpdateReservation<'_> {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.0.lock_power() {
            *guard = PowerState::Idle;
        }
    }
}
