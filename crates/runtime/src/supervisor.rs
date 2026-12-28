use crate::catalog::EngineCatalog;
use async_trait::async_trait;
use hinomo_core::domain::{HardwareTier, OomBackoffDelta};
use hinomo_core::ipc::{
    stage_completion_gate, AttemptEventFilter, CommandBody, EngineErrorCode, EventBody, IpcCommand,
    IpcEvent, IpcHeader, ProtocolVersion, RunSpec,
};
use hinomo_media::{ArtifactExpectation, MediaTools};
use std::{
    collections::{BTreeMap, VecDeque},
    ffi::OsString,
    io,
    num::NonZeroU64,
    path::{Component, Path, PathBuf},
    process::Stdio,
    sync::{Arc, RwLock},
    time::Duration,
};
use thiserror::Error;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::ChildStdin,
    sync::{broadcast, watch},
    time::{self, Instant},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RecoveryError {
    #[error("GPU memory query failed")]
    QueryFailed,
    #[error("GPU memory recovery timed out")]
    Timeout,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuVendor {
    Nvidia,
    Amd,
    #[default]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GpuDeviceInfo {
    pub vendor: GpuVendor,
    pub name: String,
    pub arch: Option<String>,
    pub hip_device_index: Option<u32>,
    pub total_vram_mb: u64,
    pub available_vram_mb: u64,
}

#[async_trait]
pub trait GpuMonitor: Send + Sync {
    async fn available_vram_mb(&self) -> Result<u64, RecoveryError>;
    async fn total_vram_mb(&self) -> Result<u64, RecoveryError> {
        self.available_vram_mb().await
    }
    async fn device_info(&self) -> Option<GpuDeviceInfo> {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct DetectedHardwareTier {
    pub tier: HardwareTier,
    pub total_vram_mb: u64,
    pub available_vram_mb: u64,
}

pub async fn detect_hardware_tier(
    monitor: &dyn GpuMonitor,
) -> Result<DetectedHardwareTier, RecoveryError> {
    let total_vram_mb = monitor.total_vram_mb().await?;
    let available_vram_mb = monitor.available_vram_mb().await.unwrap_or(total_vram_mb);
    Ok(DetectedHardwareTier {
        tier: HardwareTier::from_vram_mb(total_vram_mb),
        total_vram_mb,
        available_vram_mb,
    })
}

pub async fn detect_hardware_tier_or_default(monitor: &dyn GpuMonitor) -> HardwareTier {
    detect_hardware_tier(monitor)
        .await
        .map_or(HardwareTier::Below8Gb, |detected| detected.tier)
}

pub struct NvidiaSmi {
    pub executable: PathBuf,
    pub gpu_index: u32,
}

impl Default for NvidiaSmi {
    fn default() -> Self {
        Self {
            executable: "nvidia-smi".into(),
            gpu_index: 0,
        }
    }
}

impl NvidiaSmi {
    async fn query_metric_mb(&self, field: &str) -> Result<u64, RecoveryError> {
        let output = crate::background_command(&self.executable)
            .arg(format!("--id={}", self.gpu_index))
            .args([
                format!("--query-gpu={field}"),
                "--format=csv,noheader,nounits".to_string(),
            ])
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|_| RecoveryError::QueryFailed)?;
        if !output.status.success() {
            return Err(RecoveryError::QueryFailed);
        }
        String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse()
            .map_err(|_| RecoveryError::QueryFailed)
    }
}

#[async_trait]
impl GpuMonitor for NvidiaSmi {
    async fn available_vram_mb(&self) -> Result<u64, RecoveryError> {
        self.query_metric_mb("memory.free").await
    }

    async fn total_vram_mb(&self) -> Result<u64, RecoveryError> {
        self.query_metric_mb("memory.total").await
    }

    async fn device_info(&self) -> Option<GpuDeviceInfo> {
        let output = crate::background_command(&self.executable)
            .arg(format!("--id={}", self.gpu_index))
            .args([
                "--query-gpu=name,memory.total,memory.free",
                "--format=csv,noheader,nounits",
            ])
            .kill_on_drop(true)
            .output()
            .await
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let line = String::from_utf8_lossy(&output.stdout);
        let parts: Vec<&str> = line.trim().split(',').map(str::trim).collect();
        if parts.len() < 3 || parts[0].is_empty() {
            return None;
        }
        let total_vram_mb = parts[1].parse().ok()?;
        let available_vram_mb = parts[2].parse().ok()?;
        Some(GpuDeviceInfo {
            vendor: GpuVendor::Nvidia,
            name: parts[0].to_owned(),
            arch: None,
            hip_device_index: None,
            total_vram_mb,
            available_vram_mb,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HipDevice {
    pub index: u32,
    pub name: String,
    pub arch: Option<String>,
    pub is_integrated: bool,
    pub total_vram_mb: u64,
    pub free_vram_mb: u64,
}

fn parse_mem_to_mb(value: &str) -> Option<u64> {
    let mut parts = value.split_whitespace();
    let number: f64 = parts.next()?.parse().ok()?;
    if !number.is_finite() || number < 0.0 {
        return None;
    }
    let unit = parts.next().unwrap_or("MB").to_ascii_uppercase();
    let mb = match unit.as_str() {
        "TB" | "TIB" => number * 1024.0 * 1024.0,
        "GB" | "GIB" => number * 1024.0,
        "MB" | "MIB" => number,
        "KB" | "KIB" => number / 1024.0,
        "B" | "BYTES" => number / (1024.0 * 1024.0),
        _ => return None,
    };
    Some(mb.round() as u64)
}

pub(crate) fn parse_hip_info_devices(text: &str) -> Vec<HipDevice> {
    let mut devices = Vec::new();
    let mut current: Option<HipDevice> = None;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if let Some((key, val)) = line.split_once(':') {
            let key = key.trim();
            let val = val.trim();
            if let Some(dev) = current.as_mut() {
                match key {
                    "Name" if !val.is_empty() => dev.name = val.to_owned(),
                    "gcnArchName" if !val.is_empty() => {
                        dev.arch = val.split(':').next().map(str::to_owned);
                    }
                    "isIntegrated" => dev.is_integrated = val == "1",
                    "totalGlobalMem" => {
                        if let Some(mb) = parse_mem_to_mb(val) {
                            if dev.total_vram_mb == 0 {
                                dev.total_vram_mb = mb;
                            }
                        }
                    }
                    "memInfo.total" => {
                        if let Some(mb) = parse_mem_to_mb(val) {
                            dev.total_vram_mb = mb;
                        }
                    }
                    "memInfo.free" => {
                        if let Some(mb) = parse_mem_to_mb(val) {
                            dev.free_vram_mb = mb;
                        }
                    }
                    _ => {}
                }
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("device#") {
            if let Ok(index) = rest.trim().parse::<u32>() {
                if let Some(prev) = current.take() {
                    devices.push(prev);
                }
                current = Some(HipDevice {
                    index,
                    name: String::new(),
                    arch: None,
                    is_integrated: false,
                    total_vram_mb: 0,
                    free_vram_mb: 0,
                });
            }
        }
    }
    if let Some(last) = current {
        devices.push(last);
    }
    devices
}

pub(crate) fn select_preferred_hip_device(devices: &[HipDevice]) -> Option<&HipDevice> {
    devices
        .iter()
        .filter(|d| !d.is_integrated && d.total_vram_mb > 0)
        .max_by_key(|d| d.total_vram_mb)
        .or_else(|| {
            devices
                .iter()
                .filter(|d| d.total_vram_mb > 0)
                .max_by_key(|d| d.total_vram_mb)
        })
}

pub fn discover_hip_info() -> Option<PathBuf> {
    let exe_name = if cfg!(windows) {
        "hipInfo.exe"
    } else {
        "hipInfo"
    };
    let mut candidates = Vec::new();
    if let Some(hip_path) = std::env::var_os("HIP_PATH") {
        candidates.push(PathBuf::from(hip_path).join("bin").join(exe_name));
    }
    #[cfg(windows)]
    {
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            candidates.push(
                PathBuf::from(profile)
                    .join(".rocm-nightly")
                    .join("Scripts")
                    .join(exe_name),
            );
        }
        let rocm_root = Path::new(r"C:\Program Files\AMD\ROCm");
        if let Ok(entries) = std::fs::read_dir(rocm_root) {
            let mut versions: Vec<(String, PathBuf)> = entries
                .filter_map(Result::ok)
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let bin = e.path().join("bin").join(exe_name);
                    bin.is_file().then_some((name, bin))
                })
                .collect();
            versions.sort_by(|a, b| b.0.cmp(&a.0));
            candidates.extend(versions.into_iter().map(|(_, path)| path));
        }
    }
    #[cfg(not(windows))]
    {
        candidates.push(PathBuf::from("/opt/rocm/bin").join(exe_name));
    }
    if let Some(path) = std::env::var_os("PATH") {
        candidates.extend(std::env::split_paths(&path).map(|d| d.join(exe_name)));
    }
    candidates.into_iter().find(|p| p.is_file())
}

pub struct RocmGpuMonitor {
    hip_info: Option<PathBuf>,
}

impl Default for RocmGpuMonitor {
    fn default() -> Self {
        Self {
            hip_info: discover_hip_info(),
        }
    }
}

impl RocmGpuMonitor {
    pub fn new(hip_info: Option<PathBuf>) -> Self {
        Self { hip_info }
    }

    async fn query_hip_device(&self) -> Option<HipDevice> {
        let exe = self.hip_info.as_deref()?;
        let output = crate::background_command(exe)
            .kill_on_drop(true)
            .output()
            .await
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let devices = parse_hip_info_devices(&text);
        select_preferred_hip_device(&devices).cloned()
    }

    async fn query_amd_smi_vram(&self) -> Option<(u64, u64)> {
        let output = crate::background_command("amd-smi")
            .args(["static", "--vram", "--json"])
            .kill_on_drop(true)
            .output()
            .await
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
        let total = value
            .pointer("/gpu_data/0/vram/size/value")
            .and_then(serde_json::Value::as_u64)?;
        let free = total;
        (total > 0).then_some((total, free))
    }

    pub async fn probe_device_info(&self) -> Option<GpuDeviceInfo> {
        if let Some(dev) = self.query_hip_device().await {
            let available = if dev.free_vram_mb > 0 {
                dev.free_vram_mb
            } else {
                dev.total_vram_mb
            };
            return Some(GpuDeviceInfo {
                vendor: GpuVendor::Amd,
                name: if dev.name.is_empty() {
                    "AMD Radeon GPU".into()
                } else {
                    dev.name
                },
                arch: dev.arch,
                hip_device_index: Some(dev.index),
                total_vram_mb: dev.total_vram_mb,
                available_vram_mb: available,
            });
        }
        let (total, free) = self.query_amd_smi_vram().await?;
        Some(GpuDeviceInfo {
            vendor: GpuVendor::Amd,
            name: "AMD Radeon GPU".into(),
            arch: None,
            hip_device_index: None,
            total_vram_mb: total,
            available_vram_mb: free,
        })
    }
}

#[async_trait]
impl GpuMonitor for RocmGpuMonitor {
    async fn available_vram_mb(&self) -> Result<u64, RecoveryError> {
        self.probe_device_info()
            .await
            .map(|d| d.available_vram_mb)
            .ok_or(RecoveryError::QueryFailed)
    }

    async fn total_vram_mb(&self) -> Result<u64, RecoveryError> {
        self.probe_device_info()
            .await
            .map(|d| d.total_vram_mb)
            .ok_or(RecoveryError::QueryFailed)
    }

    async fn device_info(&self) -> Option<GpuDeviceInfo> {
        self.probe_device_info().await
    }
}

pub struct AutoGpuMonitor {
    nvidia: NvidiaSmi,
    rocm: RocmGpuMonitor,
    selected: RwLock<Option<GpuVendor>>,
}

impl Default for AutoGpuMonitor {
    fn default() -> Self {
        let initial = std::env::var_os("HINOMO_GPU_VENDOR").and_then(|v| {
            match v.to_string_lossy().to_ascii_lowercase().as_str() {
                "amd" | "rocm" => Some(GpuVendor::Amd),
                "nvidia" | "cuda" => Some(GpuVendor::Nvidia),
                _ => None,
            }
        });
        Self {
            nvidia: NvidiaSmi::default(),
            rocm: RocmGpuMonitor::default(),
            selected: RwLock::new(initial),
        }
    }
}

impl AutoGpuMonitor {
    fn cached_vendor(&self) -> Option<GpuVendor> {
        *self.selected.read().unwrap_or_else(|e| e.into_inner())
    }

    fn set_vendor(&self, vendor: GpuVendor) {
        *self.selected.write().unwrap_or_else(|e| e.into_inner()) = Some(vendor);
    }

    async fn resolve_info(&self) -> Option<GpuDeviceInfo> {
        match self.cached_vendor() {
            Some(GpuVendor::Nvidia) => self.nvidia.device_info().await,
            Some(GpuVendor::Amd) => self.rocm.device_info().await,
            _ => {
                if let Some(info) = self.nvidia.device_info().await {
                    self.set_vendor(GpuVendor::Nvidia);
                    Some(info)
                } else if let Some(info) = self.rocm.device_info().await {
                    self.set_vendor(GpuVendor::Amd);
                    Some(info)
                } else {
                    None
                }
            }
        }
    }
}

#[async_trait]
impl GpuMonitor for AutoGpuMonitor {
    async fn available_vram_mb(&self) -> Result<u64, RecoveryError> {
        match self.cached_vendor() {
            Some(GpuVendor::Nvidia) => self.nvidia.available_vram_mb().await,
            Some(GpuVendor::Amd) => self.rocm.available_vram_mb().await,
            _ => {
                if let Ok(mb) = self.nvidia.available_vram_mb().await {
                    self.set_vendor(GpuVendor::Nvidia);
                    Ok(mb)
                } else if let Ok(mb) = self.rocm.available_vram_mb().await {
                    self.set_vendor(GpuVendor::Amd);
                    Ok(mb)
                } else {
                    Err(RecoveryError::QueryFailed)
                }
            }
        }
    }

    async fn total_vram_mb(&self) -> Result<u64, RecoveryError> {
        match self.cached_vendor() {
            Some(GpuVendor::Nvidia) => self.nvidia.total_vram_mb().await,
            Some(GpuVendor::Amd) => self.rocm.total_vram_mb().await,
            _ => {
                if let Ok(mb) = self.nvidia.total_vram_mb().await {
                    self.set_vendor(GpuVendor::Nvidia);
                    Ok(mb)
                } else if let Ok(mb) = self.rocm.total_vram_mb().await {
                    self.set_vendor(GpuVendor::Amd);
                    Ok(mb)
                } else {
                    Err(RecoveryError::QueryFailed)
                }
            }
        }
    }

    async fn device_info(&self) -> Option<GpuDeviceInfo> {
        self.resolve_info().await
    }
}

pub async fn wait_for_vram(
    monitor: &dyn GpuMonitor,
    required_mb: u64,
    limit: Duration,
    interval: Duration,
) -> Result<u64, RecoveryError> {
    let deadline = Instant::now() + limit;
    loop {
        let available = time::timeout_at(deadline, monitor.available_vram_mb())
            .await
            .map_err(|_| RecoveryError::Timeout)??;
        if available >= required_mb {
            return Ok(available);
        }
        if Instant::now() >= deadline {
            return Err(RecoveryError::Timeout);
        }
        time::sleep_until((Instant::now() + interval).min(deadline)).await;
    }
}

#[derive(Debug, Clone)]
pub struct EngineCommand {
    pub env: BTreeMap<OsString, OsString>,
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

impl EngineCommand {
    pub fn to_process(&self) -> tokio::process::Command {
        let mut command = crate::background_command(&self.program);
        command.args(&self.args).envs(&self.env);
        command
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ArtifactValidation {
    #[default]
    NonEmptyFile,
    Media(ArtifactExpectation),
}

#[derive(Debug, Clone)]
pub struct AttemptRequest {
    pub command: EngineCommand,
    pub job_id: String,
    pub stage_id: String,
    pub spec: RunSpec,
    pub work_root: PathBuf,
    pub required_vram_mb: u64,
    pub validation: ArtifactValidation,
}

#[derive(Debug, Clone)]
pub struct SupervisorConfig {
    pub cancel_grace: Duration,
    pub io_timeout: Duration,
    pub recovery_timeout: Duration,
    pub recovery_interval: Duration,
    pub attempt_timeout: Option<Duration>,
    pub stderr_capacity: usize,
}

impl Default for SupervisorConfig {
    fn default() -> Self {
        Self {
            cancel_grace: Duration::from_secs(2),
            io_timeout: Duration::from_secs(5),
            recovery_timeout: Duration::from_secs(10),
            recovery_interval: Duration::from_millis(100),
            attempt_timeout: None,
            stderr_capacity: 64 * 1024,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedArtifact {
    path: PathBuf,
}

impl ValidatedArtifact {
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub(crate) fn from_existing(root: &Path, path: &Path) -> io::Result<Self> {
        let root = root.canonicalize()?;
        let metadata = std::fs::symlink_metadata(path)?;
        let path = path.canonicalize()?;
        if is_link(&metadata)
            || !path.starts_with(&root)
            || !metadata.is_file()
            || metadata.len() == 0
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid artifact",
            ));
        }
        Ok(Self { path })
    }

    pub(crate) async fn verify_media(
        &self,
        tools: &MediaTools,
        validation: &ArtifactValidation,
        timeout: Duration,
    ) -> io::Result<()> {
        if let ArtifactValidation::Media(expectation) = validation {
            let probe = tools.probe_command(&self.path);
            let output = time::timeout(
                timeout,
                crate::background_command(probe.program)
                    .args(probe.args)
                    .kill_on_drop(true)
                    .output(),
            )
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "artifact probe timed out"))??;
            if !output.status.success() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "artifact probe failed",
                ));
            }
            let info = hinomo_media::parse_ffprobe(&output.stdout).map_err(io::Error::other)?;
            expectation.validate(&info).map_err(io::Error::other)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttemptDisposition {
    Completed(ValidatedArtifact),
    Failed {
        code: EngineErrorCode,
        message: String,
    },
    Cancelled,
}

#[derive(Debug)]
pub struct AttemptReport {
    pub attempt_id: String,
    pub disposition: AttemptDisposition,
    pub events: Vec<IpcEvent>,
    pub stale_events: usize,
    pub stderr_tail: Vec<u8>,
    pub stderr_bytes: u64,
    pub tree_terminated: bool,
    pub available_before_mb: Option<u64>,
    pub oom_backoff: Option<OomBackoffDelta>,
    pub started_at: std::time::Instant,
    pub finished_at: std::time::Instant,
}

#[derive(Debug, Error)]
pub enum SupervisorError {
    #[error("invalid attempt configuration")]
    InvalidRequest,
    #[error("Engine process I/O failed")]
    Io(#[from] io::Error),
    #[error("GPU unavailable before Stage: {0}")]
    Gpu(#[from] RecoveryError),
    #[error("Engine process tree could not be confirmed terminated")]
    TreeTermination,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SharedMediaTools(Arc<RwLock<MediaTools>>);

impl SharedMediaTools {
    pub fn get(&self) -> MediaTools {
        self.0.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set(&self, tools: MediaTools) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = tools;
    }
}

#[derive(Clone)]
pub struct Supervisor {
    pub(crate) media_tools: SharedMediaTools,
    monitor: Arc<dyn GpuMonitor>,
    config: SupervisorConfig,
}

impl Supervisor {
    pub fn new(monitor: Arc<dyn GpuMonitor>, config: SupervisorConfig) -> Self {
        Self {
            monitor,
            config,
            media_tools: SharedMediaTools::default(),
        }
    }

    pub fn with_media_tools(self, tools: MediaTools) -> Self {
        self.media_tools.set(tools);
        self
    }

    pub async fn check_available(&self, required_mb: u64) -> Result<Option<u64>, RecoveryError> {
        wait_for_vram(
            self.monitor.as_ref(),
            required_mb.max(1),
            self.config.recovery_timeout,
            self.config.recovery_interval,
        )
        .await
        .map(Some)
    }

    pub async fn execute(
        &self,
        request: AttemptRequest,
        cancel: CancellationToken,
    ) -> Result<AttemptReport, SupervisorError> {
        self.execute_with_events(request, cancel, None).await
    }

    pub async fn execute_with_events(
        &self,
        mut request: AttemptRequest,
        cancel: CancellationToken,
        observer: Option<broadcast::Sender<IpcEvent>>,
    ) -> Result<AttemptReport, SupervisorError> {
        if request.job_id.is_empty()
            || request.stage_id.is_empty()
            || !matches!(
                request
                    .spec
                    .output_path
                    .components()
                    .collect::<Vec<_>>()
                    .as_slice(),
                [Component::Normal(_)]
            )
        {
            return Err(SupervisorError::InvalidRequest);
        }
        request.required_vram_mb = EngineCatalog::builtin()
            .and_then(|catalog| {
                catalog.gpu_requirement(&request.spec.engine_id, None, request.required_vram_mb)
            })
            .map_err(|_| SupervisorError::InvalidRequest)?;
        let attempt_id = Uuid::new_v4().to_string();
        let available_before_mb = tokio::select! {
            result = self.check_available(request.required_vram_mb) => result?,
            _ = cancel.cancelled() => return Ok(cancelled_before_spawn(attempt_id)),
        };
        if cancel.is_cancelled() {
            return Ok(cancelled_before_spawn(attempt_id));
        }
        let root = request.work_root.canonicalize()?;
        let work = root.join(&attempt_id);
        std::fs::create_dir(&work)?;
        request.spec.source_media =
            hinomo_core::domain::SourceMedia::new(request.spec.source_media.path().canonicalize()?)
                .map_err(|_| SupervisorError::InvalidRequest)?;
        request.spec.output_path = work.join(&request.spec.output_path);
        let private = request.spec.private_mode.0;
        let expected_path = request.spec.output_path.clone();
        let header = IpcHeader {
            protocol_version: ProtocolVersion::V1,
            job_id: request.job_id,
            stage_id: request.stage_id,
            attempt_id: attempt_id.clone(),
            sequence: NonZeroU64::MIN,
        };
        crate::installer::sources::verify_launch(&request.command).map_err(io::Error::other)?;
        let mut command = request.command.to_process();
        command
            .current_dir(&work)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        let started_at = std::time::Instant::now();
        let mut child = command.spawn()?;
        let pid = child.id().ok_or(SupervisorError::TreeTermination)?;
        let tree = match ProcessTree::new(pid) {
            Ok(tree) => tree,
            Err(_) => {
                let _ = child.kill().await;
                return Err(SupervisorError::TreeTermination);
            }
        };
        let (invalid_tx, mut invalid_rx) = watch::channel(false);
        let stdout = child.stdout.take().ok_or(SupervisorError::InvalidRequest)?;
        let stderr = child.stderr.take().ok_or(SupervisorError::InvalidRequest)?;
        let mut stdin = child.stdin.take().ok_or(SupervisorError::InvalidRequest)?;
        let event_header = header.clone();
        let mut event_task = tokio::spawn(read_events(
            stdout,
            event_header,
            private,
            invalid_tx,
            observer,
        ));
        let mut stderr_task = tokio::spawn(drain_stderr(
            stderr,
            if private {
                0
            } else {
                self.config.stderr_capacity
            },
        ));
        let run = IpcCommand {
            header: header.clone(),
            body: CommandBody::Run { spec: request.spec },
        };
        let sent = time::timeout(self.config.io_timeout, send_command(&mut stdin, &run))
            .await
            .is_ok_and(|result| result.is_ok());
        let mut cancelled = false;
        let mut forced = !sent;
        let deadline = async {
            if let Some(duration) = self.config.attempt_timeout {
                time::sleep(duration).await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        let invalid = async {
            if invalid_rx.wait_for(|invalid| *invalid).await.is_err() {
                std::future::pending::<()>().await;
            }
        };
        let status = if sent {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    cancelled = true;
                    let mut cancel_header = header;
                    cancel_header.sequence = NonZeroU64::new(2).unwrap();
                    let message = IpcCommand { header: cancel_header, body: CommandBody::Cancel };
                    let _ = time::timeout(self.config.io_timeout, send_command(&mut stdin, &message)).await;
                    time::timeout(self.config.cancel_grace, child.wait()).await.ok().and_then(Result::ok)
                }
                result = child.wait() => result.ok(),
                _ = invalid => { forced = true; None },
                _ = deadline => { forced = true; None },
            }
        } else {
            None
        };
        drop(stdin);
        let status = match status {
            Some(status) => status,
            None => {
                tree.force(pid, self.config.io_timeout).await;
                wait_child(child.wait(), self.config.io_timeout).await?
            }
        };
        if tree
            .active()
            .map_err(|_| SupervisorError::TreeTermination)?
        {
            tree.terminate_remaining();
        }
        let tree_deadline = Instant::now() + self.config.io_timeout;
        while tree
            .active()
            .map_err(|_| SupervisorError::TreeTermination)?
        {
            if Instant::now() >= tree_deadline {
                return Err(SupervisorError::TreeTermination);
            }
            time::sleep(Duration::from_millis(20)).await;
        }
        tree.disarm();
        let finished_at = std::time::Instant::now();
        let events = match time::timeout(self.config.io_timeout, &mut event_task).await {
            Ok(Ok(summary)) => summary,
            _ => {
                event_task.abort();
                EventSummary {
                    malformed: true,
                    ..Default::default()
                }
            }
        };
        let (stderr_tail, stderr_bytes) =
            match time::timeout(self.config.io_timeout, &mut stderr_task).await {
                Ok(Ok(summary)) => summary,
                _ => {
                    stderr_task.abort();
                    (Vec::new(), 0)
                }
            };
        let candidate = events
            .result
            .as_deref()
            .and_then(|path| validate_result(&work, &expected_path, path).ok());
        let result = match candidate {
            Some(artifact)
                if artifact
                    .verify_media(
                        &self.media_tools.get(),
                        &request.validation,
                        self.config.io_timeout,
                    )
                    .await
                    .is_ok() =>
            {
                Some(artifact)
            }
            _ => None,
        };
        let disposition = if cancelled || cancel.is_cancelled() {
            AttemptDisposition::Cancelled
        } else if forced || events.malformed {
            failed("invalid or interrupted IPC stream")
        } else if let Some((code, message)) = events.error {
            AttemptDisposition::Failed { code, message }
        } else if stage_completion_gate(events.result.is_some(), status.success(), result.is_some())
        {
            AttemptDisposition::Completed(result.unwrap())
        } else {
            failed("Stage completion gate rejected the attempt")
        };
        Ok(AttemptReport {
            attempt_id,
            disposition,
            events: events.recent.into(),
            stale_events: events.stale,
            stderr_tail,
            stderr_bytes,
            tree_terminated: true,
            available_before_mb,
            oom_backoff: None,
            started_at,
            finished_at,
        })
    }
}

fn cancelled_before_spawn(attempt_id: String) -> AttemptReport {
    let now = std::time::Instant::now();
    AttemptReport {
        attempt_id,
        disposition: AttemptDisposition::Cancelled,
        events: Vec::new(),
        stale_events: 0,
        stderr_tail: Vec::new(),
        stderr_bytes: 0,
        tree_terminated: true,
        available_before_mb: None,
        oom_backoff: None,
        started_at: now,
        finished_at: now,
    }
}
fn failed(message: &str) -> AttemptDisposition {
    AttemptDisposition::Failed {
        code: EngineErrorCode::EngineCrash,
        message: message.into(),
    }
}

async fn send_command(stdin: &mut ChildStdin, command: &IpcCommand) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(command).map_err(io::Error::other)?;
    bytes.push(b'\n');
    stdin.write_all(&bytes).await?;
    stdin.flush().await
}

pub(crate) async fn wait_child(
    wait: impl std::future::Future<Output = io::Result<std::process::ExitStatus>>,
    timeout: Duration,
) -> Result<std::process::ExitStatus, SupervisorError> {
    time::timeout(timeout, wait)
        .await
        .map_err(|_| SupervisorError::TreeTermination)?
        .map_err(|_| SupervisorError::TreeTermination)
}

fn validate_result(
    work: &Path,
    expected: &Path,
    announced: &Path,
) -> io::Result<ValidatedArtifact> {
    let announced = if announced.is_absolute() {
        announced.to_path_buf()
    } else {
        work.join(announced)
    };
    if is_link(&std::fs::symlink_metadata(work)?)
        || work.canonicalize()? != work
        || is_link(&std::fs::symlink_metadata(expected)?)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "linked artifact path",
        ));
    }
    if announced.canonicalize()? != expected.canonicalize()? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "artifact path mismatch",
        ));
    }
    ValidatedArtifact::from_existing(work, &announced)
}

pub(crate) fn is_link(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

#[derive(Default)]
struct EventSummary {
    result: Option<PathBuf>,
    error: Option<(EngineErrorCode, String)>,
    cancelled: bool,
    malformed: bool,
    stale: usize,
    recent: VecDeque<IpcEvent>,
}

async fn read_events(
    mut stdout: impl AsyncRead + Unpin,
    header: IpcHeader,
    private: bool,
    invalid: watch::Sender<bool>,
    observer: Option<broadcast::Sender<IpcEvent>>,
) -> EventSummary {
    let mut summary = EventSummary::default();
    let mut filter = AttemptEventFilter::new(header);
    let mut line = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let count = match stdout.read(&mut buffer).await {
            Ok(0) => break,
            Ok(count) => count,
            Err(_) => {
                summary.malformed = true;
                break;
            }
        };
        for &byte in &buffer[..count] {
            if summary.malformed {
                continue;
            }
            if byte == b'\n' {
                match serde_json::from_slice::<IpcEvent>(&line) {
                    Ok(mut event) if filter.accept(&event) => {
                        if summary.result.is_some() || summary.error.is_some() || summary.cancelled
                        {
                            summary.malformed = true;
                        } else {
                            match &mut event.body {
                                EventBody::Result { artifact_path } => {
                                    summary.result = Some(artifact_path.clone());
                                    if private {
                                        *artifact_path = "[private]".into();
                                    }
                                }
                                EventBody::Error { code, message } => {
                                    if private {
                                        *message = "[private]".into();
                                    }
                                    summary.error = Some((*code, message.clone()));
                                }
                                EventBody::Cancelled => summary.cancelled = true,
                                EventBody::Warning { message } if private => {
                                    *message = "[private]".into()
                                }
                                EventBody::Progress { report } if private => {
                                    *report = hinomo_core::ipc::ProgressReport::new(
                                        report.completed(),
                                        report.total(),
                                        None,
                                    )
                                    .unwrap();
                                }
                                _ => {}
                            }
                            if summary.recent.len() == 256 {
                                summary.recent.pop_front();
                            }
                            if let Some(observer) = &observer {
                                let _ = observer.send(event.clone());
                            }
                            summary.recent.push_back(event);
                        }
                    }
                    Ok(_) => summary.stale += 1,
                    Err(_) => summary.malformed = true,
                }
                line.clear();
            } else if line.len() >= 1024 * 1024 {
                summary.malformed = true;
            } else {
                line.push(byte);
            }
            if summary.malformed {
                let _ = invalid.send(true);
            }
        }
    }
    summary.malformed |= !line.is_empty();
    if summary.malformed {
        let _ = invalid.send(true);
    }
    summary
}

async fn drain_stderr(mut stderr: impl AsyncRead + Unpin, capacity: usize) -> (Vec<u8>, u64) {
    let mut tail = VecDeque::with_capacity(capacity);
    let mut total = 0u64;
    let mut buffer = [0u8; 8192];
    while let Ok(count) = stderr.read(&mut buffer).await {
        if count == 0 {
            break;
        }
        total = total.saturating_add(count as u64);
        if capacity == 0 {
            continue;
        }
        let chunk = &buffer[count.saturating_sub(capacity)..count];
        let remove = (tail.len() + chunk.len()).saturating_sub(capacity);
        tail.drain(..remove);
        tail.extend(chunk);
    }
    (tail.into(), total)
}

#[cfg(windows)]
struct ProcessTree(usize);

#[cfg(windows)]
impl ProcessTree {
    fn new(pid: u32) -> io::Result<Self> {
        use windows_sys::Win32::{
            Foundation::CloseHandle,
            System::{
                JobObjects::*,
                Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE},
            },
        };
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Err(io::Error::last_os_error());
            }
            let tree = Self(job as usize);
            let mut settings: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            settings.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &settings as *const _ as _,
                std::mem::size_of_val(&settings) as u32,
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let process = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
            if process.is_null() {
                return Err(io::Error::last_os_error());
            }
            let assigned = AssignProcessToJobObject(job, process);
            let error = io::Error::last_os_error();
            CloseHandle(process);
            if assigned == 0 {
                return Err(error);
            }
            Ok(tree)
        }
    }

    fn active(&self) -> io::Result<bool> {
        use windows_sys::Win32::System::JobObjects::*;
        unsafe {
            let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
            if QueryInformationJobObject(
                self.0 as _,
                JobObjectBasicAccountingInformation,
                &mut info as *mut _ as _,
                std::mem::size_of_val(&info) as u32,
                std::ptr::null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(info.ActiveProcesses > 0)
        }
    }

    async fn force(&self, pid: u32, timeout: Duration) {
        let _ = time::timeout(
            timeout,
            crate::background_command("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .kill_on_drop(true)
                .output(),
        )
        .await;
        self.terminate_remaining();
    }

    fn terminate_remaining(&self) {
        unsafe {
            windows_sys::Win32::System::JobObjects::TerminateJobObject(self.0 as _, 1);
        }
    }
    fn disarm(&self) {}
}

#[cfg(windows)]
impl Drop for ProcessTree {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.0 as _);
        }
    }
}

#[cfg(unix)]
struct ProcessTree {
    pid: u32,
    armed: std::sync::atomic::AtomicBool,
}

#[cfg(unix)]
impl ProcessTree {
    fn new(pid: u32) -> io::Result<Self> {
        Ok(Self {
            pid,
            armed: std::sync::atomic::AtomicBool::new(true),
        })
    }
    fn active(&self) -> io::Result<bool> {
        if unsafe { libc::kill(-(self.pid as i32), 0) } == 0 {
            #[cfg(target_os = "linux")]
            {
                // A terminated orphan may remain a zombie until its new parent reaps it.
                for entry in std::fs::read_dir("/proc")? {
                    let entry = entry?;
                    if entry.file_name().to_string_lossy().parse::<u32>().is_err() {
                        continue;
                    }
                    let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
                        continue;
                    };
                    let Some((_, fields)) = stat.rsplit_once(") ") else {
                        continue;
                    };
                    let fields: Vec<_> = fields.split_whitespace().take(3).collect();
                    if fields.len() == 3
                        && !matches!(fields[0], "Z" | "X")
                        && fields[2].parse::<u32>().ok() == Some(self.pid)
                    {
                        return Ok(true);
                    }
                }
                return Ok(false);
            }
            #[cfg(not(target_os = "linux"))]
            return Ok(true);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) {
            Ok(false)
        } else {
            Err(error)
        }
    }
    async fn force(&self, _pid: u32, _timeout: Duration) {
        self.terminate_remaining();
    }
    fn terminate_remaining(&self) {
        unsafe {
            libc::kill(-(self.pid as i32), libc::SIGKILL);
        }
    }
    fn disarm(&self) {
        self.armed
            .store(false, std::sync::atomic::Ordering::Relaxed);
    }
}

#[cfg(unix)]
impl Drop for ProcessTree {
    fn drop(&mut self) {
        if self.armed.load(std::sync::atomic::Ordering::Relaxed) && self.active().unwrap_or(true) {
            unsafe {
                libc::kill(-(self.pid as i32), libc::SIGKILL);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_HIP_INFO: &str = r#"
--------------------------------------------------------------------------------
device#                           0
Name:                             AMD Radeon(TM) Graphics
isIntegrated:                     1
gcnArchName:                      gfx1036:sramecc+:xnack-
totalGlobalMem:                   35.84 GB
memInfo.total:                    35.84 GB
memInfo.free:                     35.69 GB (100%)
--------------------------------------------------------------------------------
device#                           1
Name:                             AMD Radeon RX 6800 XT
isIntegrated:                     0
gcnArchName:                      gfx1030
totalGlobalMem:                   15.98 GB
memInfo.total:                    15.98 GB
memInfo.free:                     15.85 GB (99%)
"#;

    #[test]
    fn parse_hip_info_prefers_discrete_gpu_over_igpu() {
        let devices = parse_hip_info_devices(SAMPLE_HIP_INFO);
        assert_eq!(devices.len(), 2);
        assert!(devices[0].is_integrated);
        assert_eq!(devices[0].arch.as_deref(), Some("gfx1036"));
        assert!(!devices[1].is_integrated);
        assert_eq!(devices[1].arch.as_deref(), Some("gfx1030"));
        assert_eq!(devices[1].total_vram_mb, 16364);
        assert_eq!(devices[1].free_vram_mb, 16230);

        let preferred = select_preferred_hip_device(&devices).unwrap();
        assert_eq!(preferred.index, 1);
        assert_eq!(preferred.name, "AMD Radeon RX 6800 XT");
    }

    #[test]
    fn parse_hip_info_falls_back_to_igpu_when_only_igpu_exists() {
        let only_igpu = r#"
device#                           0
Name:                             AMD Radeon(TM) Graphics
isIntegrated:                     1
gcnArchName:                      gfx1036
totalGlobalMem:                   8192 MB
memInfo.free:                     6144 MB
"#;
        let devices = parse_hip_info_devices(only_igpu);
        let preferred = select_preferred_hip_device(&devices).unwrap();
        assert_eq!(preferred.index, 0);
        assert_eq!(preferred.total_vram_mb, 8192);
        assert_eq!(preferred.free_vram_mb, 6144);
    }
}
