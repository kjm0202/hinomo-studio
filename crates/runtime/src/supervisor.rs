use crate::catalog::EngineCatalog;
use async_trait::async_trait;
use hinomo_core::domain::{HardwareTier, OomBackoffDelta};
use hinomo_core::ipc::{
    stage_completion_gate, AttemptEventFilter, CommandBody, EngineErrorCode, EventBody, IpcCommand,
    IpcEvent, IpcHeader, ProtocolVersion, RunSpec,
};
use hinomo_media::{ArtifactExpectation, MediaTools};
#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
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

#[cfg(windows)]
mod radeon_windows;
mod seedvr2;
pub use seedvr2::{seedvr2_offload_limits, SeedVr2Offload, SeedVr2OffloadLimits};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RecoveryError {
    #[error("GPU memory query failed")]
    QueryFailed,
    #[error("GPU memory recovery timed out")]
    Timeout,
    #[error("SeedVR2 7B requires {required_mb} MiB free VRAM, last reading {available_mb} MiB. Close GPU applications or select SeedVR2 3B.")]
    InsufficientVram { required_mb: u64, available_mb: u64 },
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

/// A whole-GiB catalog minimum describes the card class. On Radeon the
/// firmware and display can reserve part of that capacity even when idle.
/// Keep the advertised minimum for larger GPUs and genuinely smaller cards.
pub fn catalog_vram_floor(minimum_mb: u64, device: Option<&GpuDeviceInfo>) -> u64 {
    let Some(gpu) = device else {
        return minimum_mb;
    };
    if gpu.vendor == GpuVendor::Amd
        && minimum_mb >= 4096
        && minimum_mb.is_multiple_of(1024)
        && (minimum_mb - 256..=minimum_mb).contains(&gpu.total_vram_mb)
    {
        // At most 1/16 of the nominal capacity, capped at 1 GiB.
        minimum_mb - (minimum_mb / 16).min(1024)
    } else {
        minimum_mb
    }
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

const GPU_TOOL_TIMEOUT: Duration = Duration::from_secs(3);

async fn gpu_tool_output(command: &mut tokio::process::Command) -> Option<Vec<u8>> {
    let output = time::timeout(GPU_TOOL_TIMEOUT, command.kill_on_drop(true).output())
        .await
        .ok()?
        .ok()?;
    output.status.success().then_some(output.stdout)
}

impl NvidiaSmi {
    async fn query_metric_mb(&self, field: &str) -> Result<u64, RecoveryError> {
        let output = gpu_tool_output(
            crate::background_command(&self.executable)
                .arg(format!("--id={}", self.gpu_index))
                .args([
                    format!("--query-gpu={field}"),
                    "--format=csv,noheader,nounits".to_string(),
                ]),
        )
        .await
        .ok_or(RecoveryError::QueryFailed)?;
        String::from_utf8_lossy(&output)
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
        let output = gpu_tool_output(
            crate::background_command(&self.executable)
                .arg(format!("--id={}", self.gpu_index))
                .args([
                    "--query-gpu=name,memory.total,memory.free",
                    "--format=csv,noheader,nounits",
                ]),
        )
        .await?;
        let line = String::from_utf8_lossy(&output);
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
    pub free_vram_mb: Option<u64>,
}

impl HipDevice {
    fn available_mb(&self, native: Option<&GpuDeviceInfo>) -> u64 {
        // A HIP process on Windows can see nearly all VRAM as free while
        // another application holds it. Only combine comparable dGPU samples.
        let windows_free = native
            .filter(|card| {
                !self.is_integrated
                    && card.vendor == GpuVendor::Amd
                    && card.name.eq_ignore_ascii_case(&self.name)
                    && card.total_vram_mb.abs_diff(self.total_vram_mb) <= 256
            })
            .map(|card| card.available_vram_mb);
        self.free_vram_mb
            .into_iter()
            .chain(windows_free)
            .min()
            .unwrap_or(0)
            .min(self.total_vram_mb)
    }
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
                            dev.free_vram_mb = Some(mb);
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
                    free_vram_mb: None,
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
                    .join(".rocm-stable")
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
        let output = gpu_tool_output(&mut crate::background_command(exe)).await?;
        let text = String::from_utf8_lossy(&output);
        let devices = parse_hip_info_devices(&text);
        select_preferred_hip_device(&devices).cloned()
    }

    async fn query_amd_smi_total_vram(&self) -> Option<u64> {
        let output = gpu_tool_output(
            crate::background_command("amd-smi").args(["static", "--vram", "--json"]),
        )
        .await?;
        let value: serde_json::Value = serde_json::from_slice(&output).ok()?;
        let total = value
            .pointer("/gpu_data/0/vram/size/value")
            .and_then(serde_json::Value::as_u64)?;
        (total > 0).then_some(total)
    }

    pub async fn probe_device_info(&self) -> Option<GpuDeviceInfo> {
        #[cfg(windows)]
        let (hip, native) = tokio::join!(self.query_hip_device(), async {
            time::timeout(
                GPU_TOOL_TIMEOUT,
                tokio::task::spawn_blocking(radeon_windows::probe),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .flatten()
        });
        #[cfg(not(windows))]
        let (hip, native) = (self.query_hip_device().await, None);
        if let Some(dev) = hip {
            let available_vram_mb = dev.available_mb(native.as_ref());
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
                available_vram_mb,
            });
        }
        if native.is_some() {
            return native;
        }
        // Static adapter data reports capacity only. Never admit a job on that basis.
        let total = self.query_amd_smi_total_vram().await?;
        Some(GpuDeviceInfo {
            vendor: GpuVendor::Amd,
            name: "AMD Radeon GPU".into(),
            arch: None,
            hip_device_index: None,
            total_vram_mb: total,
            available_vram_mb: 0,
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
    wait_for_memory(monitor, required_mb, MemoryPolicy::Strict, limit, interval)
        .await
        .map(|(free, _, _)| free)
}

#[derive(Clone, Copy)]
enum MemoryPolicy {
    Strict,
    Catalog,
    Seed7b { output_pixels: Option<u64> },
}

impl MemoryPolicy {
    fn budget(
        self,
        required_mb: u64,
        gpu: Option<&GpuDeviceInfo>,
    ) -> (u64, Option<SeedVr2Offload>) {
        if matches!(self, Self::Strict) {
            return (required_mb, None);
        }
        let normal = catalog_vram_floor(required_mb, gpu);
        let Self::Seed7b {
            output_pixels: Some(pixels),
        } = self
        else {
            return (normal, None);
        };
        let Some(gpu) = gpu.filter(|gpu| gpu.available_vram_mb < normal) else {
            return (normal, None);
        };
        let limits =
            seedvr2_offload_limits(crate::pipeline::UPSCALE_SEEDVR2_7B_ENGINE_ID, Some(gpu));
        match limits {
            Some(limits) if (1..=limits.max_output_pixels).contains(&pixels) => (
                limits.min_free_mb,
                Some(SeedVr2Offload::for_free_mb(gpu.available_vram_mb)),
            ),
            _ => (normal, None),
        }
    }
}

async fn wait_for_memory(
    monitor: &dyn GpuMonitor,
    required_mb: u64,
    policy: MemoryPolicy,
    limit: Duration,
    interval: Duration,
) -> Result<(u64, Option<u32>, Option<SeedVr2Offload>), RecoveryError> {
    let deadline = Instant::now() + limit;
    let mut timeout = RecoveryError::Timeout;
    loop {
        let sample = async {
            // Use one sample for admission, block swap and the HIP launch index.
            let gpu = monitor.device_info().await;
            let available = match &gpu {
                Some(gpu) => gpu.available_vram_mb,
                None => monitor.available_vram_mb().await?,
            };
            Ok::<_, RecoveryError>((available, gpu))
        };
        let (available, gpu) = time::timeout_at(deadline, sample)
            .await
            .map_err(|_| timeout.clone())??;
        let (floor, offload) = policy.budget(required_mb, gpu.as_ref());
        if available >= floor {
            let hip_index = gpu.and_then(|gpu| gpu.hip_device_index);
            return Ok((available, hip_index, offload));
        }
        if matches!(policy, MemoryPolicy::Seed7b { .. }) {
            timeout = RecoveryError::InsufficientVram {
                required_mb: floor,
                available_mb: available,
            };
        }
        if Instant::now() >= deadline {
            return Err(timeout);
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
            let info = probe_media(tools, &self.path, timeout).await?;
            expectation.validate(&info).map_err(io::Error::other)?;
        }
        Ok(())
    }
}

async fn probe_media(
    tools: &MediaTools,
    path: &Path,
    timeout: Duration,
) -> io::Result<hinomo_media::MediaInfo> {
    let probe = tools.probe_command(path);
    let output = time::timeout(
        timeout,
        crate::background_command(probe.program)
            .args(probe.args)
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "media probe timed out"))??;
    if !output.status.success() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "media probe failed",
        ));
    }
    hinomo_media::parse_ffprobe(&output.stdout).map_err(io::Error::other)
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
    pub seedvr2_offload: Option<SeedVr2Offload>,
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
    cleanup_failed_attempts: bool,
}

impl Supervisor {
    async fn seed_output_pixels(&self, spec: &RunSpec) -> Option<u64> {
        let scale = seedvr2::candidate_scale(&spec.params)?;
        let path = spec.source_media.path().canonicalize().ok()?;
        let info = probe_media(&self.media_tools.get(), &path, self.config.io_timeout)
            .await
            .ok()?;
        let (width, height) = (u64::from(info.width), u64::from(info.height));
        // An exact target overrides the preset scale. Match resolve_target in upscale_output.py.
        let scale = if let Some(size) = spec.params.get("output_size") {
            let target: crate::pipeline::UpscaleSize = serde_json::from_value(size.clone()).ok()?;
            if [target.width, target.height]
                .iter()
                .any(|n| *n == 0 || n % 2 != 0)
            {
                return None;
            }
            [2, 4].into_iter().find(|&factor| {
                u64::from(target.width) <= width * factor
                    && u64::from(target.height) <= height * factor
            })?
        } else {
            scale
        };
        (width * height).checked_mul(scale * scale)
    }

    pub fn new(monitor: Arc<dyn GpuMonitor>, config: SupervisorConfig) -> Self {
        Self {
            monitor,
            config,
            cleanup_failed_attempts: false,
            media_tools: SharedMediaTools::default(),
        }
    }

    pub(crate) fn for_scheduler(mut self) -> Self {
        self.cleanup_failed_attempts = true;
        self
    }

    pub(crate) fn for_interactive_preview(&self) -> Self {
        let mut supervisor = self.clone();
        supervisor.config.cancel_grace = Duration::ZERO;
        supervisor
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
        request: AttemptRequest,
        cancel: CancellationToken,
        observer: Option<broadcast::Sender<IpcEvent>>,
    ) -> Result<AttemptReport, SupervisorError> {
        let seedvr2 = matches!(
            request.spec.engine_id.as_str(),
            "upscale-seedvr2-3b" | "upscale-seedvr2-7b"
        );
        let retry = seedvr2.then(|| request.clone());
        let (first, native_failed) = self
            .execute_once(request, cancel.clone(), observer.clone(), seedvr2)
            .await?;
        let Some(mut retry) = retry.filter(|_| native_failed && !cancel.is_cancelled()) else {
            return Ok(first);
        };
        retry
            .command
            .env
            .insert("HINOMO_SEEDVR2_RETRY_2D".into(), "1".into());
        // execute_once has joined the old process tree. Use a new attempt
        // directory and the original stage input, never the partial video.
        let (second, _) = self.execute_once(retry, cancel, observer, false).await?;
        Ok(second)
    }

    async fn execute_once(
        &self,
        mut request: AttemptRequest,
        cancel: CancellationToken,
        observer: Option<broadcast::Sender<IpcEvent>>,
        check_native_failure: bool,
    ) -> Result<(AttemptReport, bool), SupervisorError> {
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
        let catalog = EngineCatalog::builtin().map_err(|_| SupervisorError::InvalidRequest)?;
        let engine_id = &request.spec.engine_id;
        request.required_vram_mb = catalog
            .gpu_requirement(engine_id, None, request.required_vram_mb)
            .map_err(|_| SupervisorError::InvalidRequest)?;
        // Custom engines and requests exceeding a catalog minimum stay strict.
        let catalog_minimum = catalog
            .get(engine_id)
            .is_some_and(|entry| entry.min_vram_mb == request.required_vram_mb);
        let attempt_id = Uuid::new_v4().to_string();
        // DXGI ordinals and HIP ordinals can differ on iGPU + dGPU systems.
        // If the OS probe lacked a HIP ordinal, use the installed wheel's
        // helper to check and launch on the very same adapter.
        #[cfg(windows)]
        let bundled = crate::installer::engine_hip_info(&request.command)
            .map(|exe| RocmGpuMonitor::new(Some(exe)));
        #[cfg(not(windows))]
        let bundled: Option<RocmGpuMonitor> = None;
        let monitor: &dyn GpuMonitor = match &bundled {
            Some(probe) => probe,
            None => self.monitor.as_ref(),
        };
        let admission = async {
            let policy = if !catalog_minimum {
                MemoryPolicy::Strict
            } else if engine_id == crate::pipeline::UPSCALE_SEEDVR2_7B_ENGINE_ID {
                // Probe the actual stage input, including a resumed checkpoint.
                // Missing metadata never lowers the normal admission threshold.
                MemoryPolicy::Seed7b {
                    output_pixels: self.seed_output_pixels(&request.spec).await,
                }
            } else {
                MemoryPolicy::Catalog
            };
            wait_for_memory(
                monitor,
                request.required_vram_mb,
                policy,
                self.config.recovery_timeout,
                self.config.recovery_interval,
            )
            .await
        };
        let (available, hip_index, seedvr2_offload) = tokio::select! {
            result = admission => result?,
            _ = cancel.cancelled() => return Ok((cancelled_before_spawn(attempt_id), false)),
        };
        let seedvr2_offload =
            seedvr2_offload.map(|profile| profile.apply(&mut request.spec.params));
        if let (Some(_), Some(index)) = (bundled, hip_index) {
            request
                .command
                .env
                .insert("HIP_VISIBLE_DEVICES".into(), index.to_string().into());
        }
        let available_before_mb = Some(available);
        if cancel.is_cancelled() {
            return Ok((cancelled_before_spawn(attempt_id), false));
        }
        let root = request.work_root.canonicalize()?;
        let mut work = tempfile::Builder::new()
            .prefix(&attempt_id)
            .rand_bytes(0)
            .tempdir_in(&root)?;
        request.spec.source_media =
            hinomo_core::domain::SourceMedia::new(request.spec.source_media.path().canonicalize()?)
                .map_err(|_| SupervisorError::InvalidRequest)?;
        request.spec.output_path = work.path().join(&request.spec.output_path);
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
        // A live engine may still write here even if its supervising future is dropped.
        work.disable_cleanup(true);
        let mut tree = ProcessTree::attach(&mut child).await?;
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
            Some(status) => {
                tree.finish(self.config.io_timeout).await?;
                status
            }
            None => tree.force(child.wait(), self.config.io_timeout).await?,
        };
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
            .and_then(|path| validate_result(work.path(), &expected_path, path).ok());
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
        // The scheduler removes failed workspaces below. Consume the ROCm marker
        // after the process tree has stopped, while the attempt still exists.
        let marker = work.path().join(".seedvr2-native-active");
        let native_failed = check_native_failure
            && matches!(
                disposition,
                AttemptDisposition::Failed {
                    code: EngineErrorCode::EngineCrash | EngineErrorCode::Oom,
                    ..
                }
            )
            && marker
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && !is_link(&m))
            && work.path().canonicalize()? == root.join(&attempt_id);
        if native_failed {
            let _ = std::fs::remove_file(marker);
            let _ = std::fs::remove_file(&expected_path);
        }
        if self.cleanup_failed_attempts
            && !private
            && !matches!(disposition, AttemptDisposition::Completed(_))
        {
            work.disable_cleanup(false);
            if let Err(error) = work.close() {
                eprintln!("attempt cleanup failed id={attempt_id}: {error}");
            }
        }
        Ok((
            AttemptReport {
                attempt_id,
                disposition,
                events: events.recent.into(),
                stale_events: events.stale,
                stderr_tail,
                stderr_bytes,
                tree_terminated: true,
                available_before_mb,
                seedvr2_offload,
                oom_backoff: None,
                started_at,
                finished_at,
            },
            native_failed,
        ))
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
        seedvr2_offload: None,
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
                                        private_progress_label(report.message()),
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

impl ProcessTree {
    async fn attach(child: &mut tokio::process::Child) -> Result<Self, SupervisorError> {
        let pid = child.id().ok_or(SupervisorError::TreeTermination)?;
        match Self::new(pid) {
            Ok(tree) => Ok(tree),
            Err(error) => {
                let killed = child.kill().await;
                let waited = child.wait().await;
                eprintln!(
                    "tree attach failed pid={pid}: {error}, kill={killed:?}, wait={waited:?}"
                );
                Err(SupervisorError::TreeTermination)
            }
        }
    }

    async fn force(
        &mut self,
        wait: impl std::future::Future<Output = io::Result<std::process::ExitStatus>>,
        timeout: Duration,
    ) -> Result<std::process::ExitStatus, SupervisorError> {
        #[cfg(windows)]
        let snapshot = self.track_members();
        self.signal_tree(timeout).await;
        let status = wait_child(wait, timeout).await.inspect_err(|_| {
            eprintln!(
                "forced wait failed pid={} active={:?}",
                self.pid,
                self.active()
            );
        })?;
        #[cfg(windows)]
        snapshot?;
        self.finish(timeout).await?;
        Ok(status)
    }

    async fn finish(&mut self, timeout: Duration) -> Result<(), SupervisorError> {
        let deadline = Instant::now() + timeout;
        let mut signalled = false;
        loop {
            let active = self.active().map_err(|error| {
                eprintln!("tree query failed pid={}: {error}", self.pid);
                SupervisorError::TreeTermination
            })?;
            #[cfg(windows)]
            let pending = self.pending_pid().map_err(|error| {
                eprintln!("child query failed pid={}: {error}", self.pid);
                SupervisorError::TreeTermination
            })?;
            #[cfg(unix)]
            let pending: Option<u32> = None;
            if !active && pending.is_none() {
                self.disarm();
                return Ok(());
            }
            if !signalled && active {
                #[cfg(windows)]
                self.track_members()?;
                self.terminate_remaining();
                signalled = true;
            }
            if Instant::now() >= deadline {
                eprintln!(
                    "tree timeout pid={} active={active} pending_pid={pending:?}",
                    self.pid
                );
                return Err(SupervisorError::TreeTermination);
            }
            time::sleep_until(deadline.min(Instant::now() + Duration::from_millis(20))).await;
        }
    }
}

pub(crate) async fn preview_output(
    command: hinomo_media::MediaCommand,
    cancel: &CancellationToken,
) -> Result<Option<std::process::Output>, SupervisorError> {
    let mut cmd = crate::background_command(command.program);
    cmd.args(command.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    if cancel.is_cancelled() {
        return Ok(None);
    }
    let mut child = cmd.spawn()?;
    let mut tree = ProcessTree::attach(&mut child).await?;
    let timeout = Duration::from_secs(5);
    let output = child.wait_with_output();
    tokio::pin!(output);
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            tree.force(async { output.await.map(|out| out.status) }, timeout).await?;
            None
        }
        result = &mut output => {
            tree.finish(timeout).await?;
            Some(result?)
        },
    };
    Ok(result.filter(|_| !cancel.is_cancelled()))
}

fn private_progress_label(message: Option<&str>) -> Option<String> {
    let message = message?;
    let label = message
        .strip_prefix("kukkiri ")
        .unwrap_or(message)
        .split_ascii_whitespace()
        .next()?;
    match label {
        "downloading" | "checking" | "loading" | "preparing" | "detect" | "detecting" | "ltx"
        | "remaster" | "restoring" | "processing" | "remux" | "encoding" => Some(label.into()),
        _ => None,
    }
}

#[cfg(windows)]
struct ProcessTree {
    pid: u32,
    job: OwnedHandle,
    members: BTreeMap<u32, OwnedHandle>,
}

#[cfg(windows)]
impl ProcessTree {
    fn new(pid: u32) -> io::Result<Self> {
        use windows_sys::Win32::System::{
            JobObjects::*,
            Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE},
        };
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Err(io::Error::last_os_error());
            }
            let owned_job = OwnedHandle::from_raw_handle(job);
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
            let process = OpenProcess(
                PROCESS_SET_QUOTA | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
                0,
                pid,
            );
            if process.is_null() {
                return Err(io::Error::last_os_error());
            }
            let child = OwnedHandle::from_raw_handle(process);
            if AssignProcessToJobObject(job, process) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self {
                pid,
                job: owned_job,
                members: BTreeMap::from([(pid, child)]),
            })
        }
    }

    fn active(&self) -> io::Result<bool> {
        use windows_sys::Win32::System::JobObjects::*;
        unsafe {
            let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
            if QueryInformationJobObject(
                self.job.as_raw_handle(),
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

    // Job accounting can reach zero before the last descendant handle is signalled.
    fn track_members(&mut self) -> Result<(), SupervisorError> {
        self.snapshot_members().map_err(|error| {
            eprintln!("tree snapshot failed pid={}: {error}", self.pid);
            SupervisorError::TreeTermination
        })
    }

    fn snapshot_members(&mut self) -> io::Result<()> {
        use windows_sys::Win32::{
            Foundation::{ERROR_INVALID_PARAMETER, ERROR_MORE_DATA},
            System::{
                JobObjects::*,
                Threading::{OpenProcess, PROCESS_SYNCHRONIZE},
            },
        };
        let mut buffer = vec![0usize; 32];
        loop {
            let list = buffer
                .as_mut_ptr()
                .cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
            unsafe {
                if QueryInformationJobObject(
                    self.job.as_raw_handle(),
                    JobObjectBasicProcessIdList,
                    list.cast(),
                    std::mem::size_of_val(buffer.as_slice()) as u32,
                    std::ptr::null_mut(),
                ) == 0
                {
                    let error = io::Error::last_os_error();
                    if error.raw_os_error() == Some(ERROR_MORE_DATA as i32) && buffer.len() < 65536
                    {
                        buffer.resize(buffer.len() * 2, 0);
                        continue;
                    }
                    return Err(error);
                }
                let ids = std::slice::from_raw_parts(
                    std::ptr::addr_of!((*list).ProcessIdList).cast::<usize>(),
                    (*list).NumberOfProcessIdsInList as usize,
                );
                for &id in ids {
                    let pid = id as u32;
                    if self.members.contains_key(&pid) {
                        continue;
                    }
                    let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
                    if handle.is_null() {
                        let error = io::Error::last_os_error();
                        if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
                            continue;
                        }
                        return Err(error);
                    }
                    self.members
                        .insert(pid, OwnedHandle::from_raw_handle(handle));
                }
            }
            return Ok(());
        }
    }

    fn pending_pid(&self) -> io::Result<Option<u32>> {
        use windows_sys::Win32::{
            Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
            System::Threading::WaitForSingleObject,
        };
        for (&pid, handle) in &self.members {
            match unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) } {
                WAIT_OBJECT_0 => (),
                WAIT_TIMEOUT => return Ok(Some(pid)),
                _ => return Err(io::Error::last_os_error()),
            }
        }
        Ok(None)
    }

    async fn signal_tree(&self, timeout: Duration) {
        let pid = self.pid;
        let result = time::timeout(
            timeout,
            crate::background_command("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .kill_on_drop(true)
                .output(),
        )
        .await;
        if !matches!(result, Ok(Ok(out)) if out.status.success()) {
            eprintln!("taskkill failed or timed out pid={pid}");
        }
        self.terminate_remaining();
    }

    fn terminate_remaining(&self) {
        unsafe {
            if windows_sys::Win32::System::JobObjects::TerminateJobObject(
                self.job.as_raw_handle(),
                1,
            ) == 0
            {
                eprintln!(
                    "job termination failed pid={}: {}",
                    self.pid,
                    io::Error::last_os_error()
                );
            }
        }
    }
    fn disarm(&self) {}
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
    async fn signal_tree(&self, _timeout: Duration) {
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

    fn radeon(total: u64, available: u64) -> GpuDeviceInfo {
        GpuDeviceInfo {
            vendor: GpuVendor::Amd,
            name: "Radeon".into(),
            arch: Some("gfx1201".into()),
            hip_device_index: Some(1),
            total_vram_mb: total,
            available_vram_mb: available,
        }
    }

    #[test]
    fn catalog_margin_only_applies_to_matching_radeon_capacity() {
        for (nominal, total, floor) in [
            (4096, 4076, 3840),
            (8192, 8172, 7680),
            (12288, 12268, 11520),
            (16384, 16364, 15360),
            (16384, 16384, 15360),
            (16384, 12288, 16384),
            (16384, 15360, 16384),
            (16384, 24576, 16384),
            (7680, 7680, 7680),
            (6000, 5990, 6000),
        ] {
            assert_eq!(catalog_vram_floor(nominal, Some(&radeon(total, 0))), floor);
        }
        assert_eq!(catalog_vram_floor(16384, None), 16384);
        for vendor in [GpuVendor::Nvidia, GpuVendor::Unknown] {
            let gpu = GpuDeviceInfo {
                vendor,
                ..radeon(16364, 16230)
            };
            assert_eq!(catalog_vram_floor(16384, Some(&gpu)), 16384);
        }
    }

    struct Card(GpuDeviceInfo);
    #[async_trait]
    impl GpuMonitor for Card {
        async fn available_vram_mb(&self) -> Result<u64, RecoveryError> {
            Ok(self.0.available_vram_mb)
        }
        async fn device_info(&self) -> Option<GpuDeviceInfo> {
            Some(self.0.clone())
        }
    }

    #[tokio::test]
    async fn radeon_catalog_preflight_checks_free_memory_and_preserves_strict_requests() {
        let short = Duration::from_millis(8);
        let interval = Duration::from_millis(1);
        for free in [16230, 15360, 15359, 0] {
            let gpu = Card(radeon(16364, free));
            let result = wait_for_memory(&gpu, 16384, MemoryPolicy::Catalog, short, interval).await;
            if free >= 15360 {
                assert_eq!(result, Ok((free, Some(1), None)));
            } else {
                assert_eq!(result, Err(RecoveryError::Timeout));
            }
        }
        let gpu = Card(radeon(16364, 16230));
        assert_eq!(
            wait_for_vram(&gpu, 16384, short, interval).await,
            Err(RecoveryError::Timeout)
        );
    }

    #[tokio::test]
    async fn seed7b_uses_the_same_adapter_for_admission_and_block_swap() {
        let policy = MemoryPolicy::Seed7b {
            output_pixels: Some(1440 * 2560),
        };
        let short = Duration::from_millis(20);
        for (free, swap, tile) in [
            (15360, 0, 0),
            (14908, 24, 512),
            (13824, 24, 512),
            (13823, 32, 512),
            (12288, 32, 512),
            (12287, 32, 256),
            (11264, 32, 256),
        ] {
            let gpu = Card(radeon(16364, free));
            let result = wait_for_memory(&gpu, 16384, policy, short, short).await;
            let offload = (swap != 0).then_some(SeedVr2Offload {
                blocks_to_swap: swap,
                tile_limit: tile,
            });
            assert_eq!(result, Ok((free, Some(1), offload)));
        }
        let gpu = Card(GpuDeviceInfo {
            vendor: GpuVendor::Nvidia,
            hip_device_index: None,
            ..radeon(12288, 11400)
        });
        assert_eq!(
            wait_for_memory(&gpu, 16384, policy, short, short).await,
            Ok((
                11400,
                None,
                Some(SeedVr2Offload {
                    blocks_to_swap: 32,
                    tile_limit: 256
                })
            ))
        );
    }

    #[tokio::test]
    async fn seed7b_keeps_safe_floors_for_unknown_media_and_reports_the_last_reading() {
        let short = Duration::from_millis(5);
        for (gpu, pixels, required_mb) in [
            (radeon(16364, 11263), Some(1440 * 2560), 11264),
            (radeon(16364, 14908), None, 15360),
            (radeon(16364, 14908), Some(0), 15360),
            (radeon(16364, 14908), Some(3840 * 2160), 15360),
            (radeon(11264, 11264), Some(720 * 1280), 16384),
            (
                GpuDeviceInfo {
                    vendor: GpuVendor::Unknown,
                    ..radeon(16364, 14908)
                },
                Some(1440 * 2560),
                16384,
            ),
        ] {
            let available_mb = gpu.available_vram_mb;
            let policy = MemoryPolicy::Seed7b {
                output_pixels: pixels,
            };
            assert_eq!(
                wait_for_memory(&Card(gpu), 16384, policy, short, short).await,
                Err(RecoveryError::InsufficientVram {
                    required_mb,
                    available_mb
                })
            );
        }
    }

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
        assert_eq!(devices[1].free_vram_mb, Some(16230));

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
        assert_eq!(preferred.free_vram_mb, Some(6144));
    }

    #[test]
    fn memory_samples_match_the_hip_card_and_preserve_zero_free() {
        let mut hip = parse_hip_info_devices(SAMPLE_HIP_INFO).pop().unwrap();
        let mut native = radeon(16337, 5100);
        assert_eq!(hip.available_mb(Some(&native)), 16230);
        native.name.clone_from(&hip.name);
        assert_eq!(hip.available_mb(Some(&native)), 5100);
        native.total_vram_mb = 8192;
        assert_eq!(hip.available_mb(Some(&native)), 16230);
        native.total_vram_mb = 16337;
        hip.free_vram_mb = None;
        assert_eq!(hip.available_mb(None), 0);
        assert_eq!(hip.available_mb(Some(&native)), 5100);
        hip.free_vram_mb = Some(0);
        assert_eq!(hip.available_mb(Some(&native)), 0);
        assert_eq!(hip.available_mb(None), 0);
    }

    #[test]
    fn private_progress_only_exposes_known_stage_labels() {
        for (input, label) in [
            ("downloading secret.safetensors (file 33%)", "downloading"),
            ("kukkiri restoring private.mp4", "restoring"),
            ("encoding /home/private", "encoding"),
        ] {
            assert_eq!(private_progress_label(Some(input)).as_deref(), Some(label));
        }
        assert!(private_progress_label(Some("secret.mov")).is_none());
        assert!(private_progress_label(Some("encoding.mp4")).is_none());
    }
}
