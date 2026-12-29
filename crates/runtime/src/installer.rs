pub mod weights;
#[cfg(test)]
use weights::{check_weight_set, propainter_weights, upscale_status};
pub use weights::{
    engine_weights_status, local_weights_status, EngineFolderKind, WeightsState, WeightsStatus,
};
pub mod progress;
use progress::Reporter;
pub use progress::{InstallPhase, InstallProgress, ProgressScope};
use tokio_util::sync::CancellationToken;
pub(crate) mod sources;
use crate::{
    catalog::{CatalogEntry, EngineCatalog},
    supervisor::{is_link, EngineCommand},
};
use async_trait::async_trait;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
pub use sources::{EnginePaths, PathView};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use thiserror::Error;
use uuid::Uuid;

const ENGINE_PYTHON: &str = "3.12";
const VENV_DIR: &str = ".venv";
const MARKER_FILE: &str = ".hinomo-installed.json";
const STDERR_TAIL_BYTES: usize = 2048;
const MAX_UV_ARCHIVE_BYTES: usize = 256 * 1024 * 1024;
const UV_RELEASE_BASE: &str = "https://github.com/astral-sh/uv/releases/latest/download";
pub const DEFAULT_ROCM_STABLE_INDEX: &str = "https://stable.repo.amd.com/rocm/whl-next/";
const ROCM_TORCH_VERSION: &str = "2.14.0";
const ROCM_TORCHVISION_VERSION: &str = "0.29.0";
const ROCM_TORCHAUDIO_VERSION: &str = "2.11.0.3";

/// The AMD wheels include hipInfo even on a PC without a system HIP SDK.
/// Only use the helper belonging to an installed ROCm engine, never an
/// executable next to an arbitrary user-supplied command.
#[cfg(windows)]
pub(crate) fn engine_hip_info(cmd: &EngineCommand) -> Option<PathBuf> {
    if cmd.env.get(OsStr::new("HINOMO_COMPUTE_BACKEND"))? != "rocm"
        || [
            "HIP_VISIBLE_DEVICES",
            "ROCR_VISIBLE_DEVICES",
            "CUDA_VISIBLE_DEVICES",
        ]
        .iter()
        .any(|key| cmd.env.contains_key(OsStr::new(key)) || std::env::var_os(key).is_some())
        || !cmd.program.ends_with(r".venv\Scripts\python.exe")
    {
        return None;
    }
    let engine = cmd.program.ancestors().nth(3)?;
    let data = Path::new(cmd.env.get(OsStr::new("HINOMO_DATA_DIR"))?);
    if engine.parent()? != data.join("engines-env").join("envs") {
        return None;
    }
    let helper = cmd.program.with_file_name("hipInfo.exe");
    sources::no_links(&helper).ok()?;
    (engine.join(MARKER_FILE).is_file() && helper.is_file()).then_some(helper)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ComputeBackend {
    #[default]
    Cuda,
    Rocm {
        gfx_arch: String,
        index_url: String,
    },
}

fn sanitize_gfx_arch(raw: Option<&str>) -> String {
    let cleaned = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.split(':')
                .next()
                .unwrap_or(s)
                .to_ascii_lowercase()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect::<String>()
        })
        .filter(|s| s.starts_with("gfx") && s.len() > 3);
    cleaned.unwrap_or_else(|| "all".to_owned())
}

impl ComputeBackend {
    pub fn rocm(gfx_arch: Option<&str>) -> Self {
        let env_arch = std::env::var("HINOMO_ROCM_ARCH").ok();
        let arch = sanitize_gfx_arch(env_arch.as_deref().or(gfx_arch));
        let index_url = std::env::var("HINOMO_ROCM_INDEX")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| {
                s.starts_with("https://nightly.repo.amd.com/rocm/")
                    || s.starts_with("https://stable.repo.amd.com/rocm/")
            })
            .unwrap_or_else(|| DEFAULT_ROCM_STABLE_INDEX.to_owned());
        Self::Rocm {
            gfx_arch: arch,
            index_url,
        }
    }

    pub fn from_device_info(info: Option<&crate::supervisor::GpuDeviceInfo>) -> Self {
        if let Ok(override_backend) = std::env::var("HINOMO_COMPUTE_BACKEND") {
            match override_backend.trim().to_ascii_lowercase().as_str() {
                "rocm" | "amd" | "hip" => {
                    return Self::rocm(info.and_then(|d| d.arch.as_deref()));
                }
                "cuda" | "nvidia" => return Self::Cuda,
                _ => {}
            }
        }
        if let Some(dev) = info {
            if dev.vendor == crate::supervisor::GpuVendor::Amd {
                return Self::rocm(dev.arch.as_deref());
            }
        }
        Self::Cuda
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Cuda => "cuda",
            Self::Rocm { .. } => "rocm",
        }
    }
}

fn dependency_package_name(spec: &str) -> String {
    let trimmed = spec.trim();
    let without_marker = trimmed.split(';').next().unwrap_or(trimmed).trim();
    let name: String = without_marker
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    name.to_ascii_lowercase().replace(['_', '.'], "-")
}

fn is_nvidia_only_package(spec: &str) -> bool {
    let name = dependency_package_name(spec);
    matches!(
        name.as_str(),
        "nvidia-cuda-runtime-cu12"
            | "pynvvideocodec"
            | "tensorrt-cu13"
            | "tensorrt"
            | "torch-tensorrt"
            | "triton-windows"
    ) || name.starts_with("nvidia-")
        || name.starts_with("tensorrt-")
}

fn parse_rocm_dependencies(pyproject: &Path) -> Result<(Vec<String>, Vec<String>), InstallerError> {
    let document: toml::Value = fs::read_to_string(pyproject)?
        .parse()
        .map_err(|_| InstallerError::EngineSourceMissing("pyproject.toml is not valid TOML"))?;
    let dependencies = match document.get("project").and_then(toml::Value::as_table) {
        Some(project) => parse_string_array(
            project,
            "dependencies",
            "project.dependencies must be an array of non-empty strings",
        )?,
        None => Vec::new(),
    };
    let excluded = match document
        .get("tool")
        .and_then(|tool| tool.get("uv"))
        .and_then(toml::Value::as_table)
    {
        Some(uv) => parse_string_array(
            uv,
            "exclude-dependencies",
            "tool.uv.exclude-dependencies must be an array of non-empty strings",
        )?,
        None => Vec::new(),
    };
    Ok((dependencies, excluded))
}

fn split_rocm_dependencies(deps: &[String], gfx_arch: &str) -> (Vec<String>, Vec<String>) {
    let extra = sanitize_gfx_arch(Some(gfx_arch));
    let mut torch_specs = Vec::new();
    let mut other_specs = Vec::new();
    let mut saw_torch = false;
    let mut saw_torchvision = false;
    let mut saw_torchaudio = false;

    for dep in deps {
        if is_nvidia_only_package(dep) {
            continue;
        }
        let name = dependency_package_name(dep);
        match name.as_str() {
            "torch" => {
                if !saw_torch {
                    torch_specs.push(format!("torch[device-{extra}]=={ROCM_TORCH_VERSION}"));
                    saw_torch = true;
                }
            }
            "torchvision" => {
                if !saw_torchvision {
                    torch_specs.push(format!(
                        "torchvision[device-{extra}]=={ROCM_TORCHVISION_VERSION}"
                    ));
                    saw_torchvision = true;
                }
            }
            "torchaudio" => {
                if !saw_torchaudio {
                    torch_specs.push(format!("torchaudio=={ROCM_TORCHAUDIO_VERSION}"));
                    saw_torchaudio = true;
                }
            }
            _ => other_specs.push(dep.clone()),
        }
    }
    (torch_specs, other_specs)
}

fn is_rocm_torch_constraint_line(line: &str) -> bool {
    let name = dependency_package_name(line);
    matches!(
        name.as_str(),
        "torch" | "torchvision" | "torchaudio" | "rocm"
    ) || name.starts_with("rocm-sdk-")
        || name.starts_with("amd-torch")
}

#[derive(Debug, Error)]
pub enum InstallerError {
    #[error("Engine ID is required")]
    EmptyEngineId,
    #[error("Engine is not registered in the catalog: {0}")]
    UnknownEngine(String),
    #[error("the Engine license must be accepted before installation")]
    LicenseNotAccepted,
    #[error("BYOB Engines are registered from a local SDK folder instead of being installed")]
    ByobRequiresRegistration,
    #[error("BYOB Engines have no Python environment")]
    ByobNotPython,
    #[error("Engine does not use a user-supplied SDK")]
    NotByob,
    #[error("invalid BYOB SDK folder: {0}")]
    InvalidByobPath(&'static str),
    #[error("Engine is already installed")]
    AlreadyInstalled,
    #[error("Engine is not installed")]
    NotInstalled,
    #[error("installation cancelled")]
    Cancelled,
    #[error("another install or uninstall of this Engine is in progress")]
    Busy,
    #[error("weights are not managed by this application")]
    UnmanagedWeights,
    #[error("path is not an installer-owned directory")]
    PathEscape,
    #[error("Source and model folders overlap: {0} and {1}")]
    PathOverlap(PathBuf, PathBuf),
    #[error("Engine source is unusable: {0}")]
    EngineSourceMissing(&'static str),
    #[error("Engine has no entrypoint")]
    EntrypointMissing,
    #[error("no uv release is published for this platform")]
    UnsupportedPlatform,
    #[error("Invalid {0} source folder: {1}")]
    InvalidOverride(&'static str, PathBuf),
    #[error("Pinned source is not installed")]
    SourceMissing,
    #[error("download failed: {0}")]
    Download(String),
    #[error("uv {step} failed (exit {code:?}): {stderr_tail}")]
    UvFailed {
        step: &'static str,
        code: Option<i32>,
        stderr_tail: String,
    },
    #[error("Engine post-install hook failed: {0}")]
    PostInstallFailed(&'static str),
    #[error("installation failed ({cause}) and rollback was incomplete")]
    RollbackFailed { cause: String },
    #[error("installer I/O failed: {0}")]
    Io(#[from] io::Error),
    #[error("installer metadata is invalid: {0}")]
    Metadata(#[from] serde_json::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EngineInstallStatus {
    pub engine_id: String,
    pub installed: bool,
    pub venv_path: Option<PathBuf>,
    pub disk_bytes: u64,
    pub license: String,
    pub non_commercial: bool,
    pub byob: bool,
    pub byob_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct InstallMarker {
    #[serde(default = "schema_version")]
    schema_version: u32,
    #[serde(default)]
    pinned_rev: Option<String>,
    #[serde(default)]
    active_source_rev: Option<String>,
    #[serde(default)]
    previous_source_rev: Option<String>,
    #[serde(default = "managed_origin")]
    source_origin: String,
    #[serde(default = "unknown")]
    verification_status: String,
    #[serde(default)]
    environment_fingerprint: Option<String>,
    engine_id: String,
    version: String,
    installed_at_unix_secs: u64,
    python_relative: String,
    python_absolute: PathBuf,
    accepted_license: bool,
}

fn schema_version() -> u32 {
    2
}
fn managed_origin() -> String {
    "managed".into()
}
fn unknown() -> String {
    "unknown".into()
}

impl InstallMarker {
    fn set_source(&mut self, view: Option<&PathView>) {
        self.schema_version = schema_version();
        self.pinned_rev = crate::updates::pinned(&self.engine_id).map(str::to_owned);
        self.source_origin = view.map_or("managed", |v| v.source_origin).into();
        let verified = view.is_some_and(PathView::managed);
        let active = if verified || view.is_none() {
            self.pinned_rev.clone()
        } else {
            None
        };
        if self.active_source_rev != active && self.active_source_rev.is_some() {
            self.previous_source_rev = self.active_source_rev.take();
        }
        self.active_source_rev = active;
        self.verification_status = if verified {
            "verified"
        } else if view.is_some() {
            "unverified"
        } else {
            "unknown"
        }
        .into();
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct ByobRegistration {
    engine_id: String,
    sdk_path: PathBuf,
    registered_at_unix_secs: u64,
    accepted_license: bool,
}

#[async_trait]
pub trait UvProvider: Send + Sync {
    fn find_on_path(&self) -> Option<PathBuf>;
    async fn download(&self, destination: &Path) -> Result<(), InstallerError>;
}

pub struct GithubUvProvider {
    client: reqwest::Client,
}

impl GithubUvProvider {
    pub fn new() -> Result<Self, InstallerError> {
        let client = reqwest::Client::builder()
            .user_agent("hinomo-studio-installer")
            .timeout(Duration::from_secs(300))
            .build()
            .map_err(|error| InstallerError::Download(error.to_string()))?;
        Ok(Self { client })
    }

    async fn fetch(&self, url: &str) -> Result<Vec<u8>, InstallerError> {
        let fail = |error: reqwest::Error| InstallerError::Download(error.to_string());
        let response = self
            .client
            .get(url)
            .send()
            .await
            .map_err(fail)?
            .error_for_status()
            .map_err(fail)?;
        if response
            .content_length()
            .is_some_and(|length| length > MAX_UV_ARCHIVE_BYTES as u64)
        {
            return Err(InstallerError::Download("uv archive is too large".into()));
        }
        let body = response.bytes().await.map_err(fail)?;
        if body.len() > MAX_UV_ARCHIVE_BYTES {
            return Err(InstallerError::Download("uv archive is too large".into()));
        }
        Ok(body.to_vec())
    }
}

#[async_trait]
impl UvProvider for GithubUvProvider {
    fn find_on_path(&self) -> Option<PathBuf> {
        find_uv_on_path()
    }

    async fn download(&self, destination: &Path) -> Result<(), InstallerError> {
        let asset = uv_asset_name(std::env::consts::OS, std::env::consts::ARCH)?;
        let url = format!("{UV_RELEASE_BASE}/{asset}");
        let archive = self.fetch(&url).await?;
        let checksum = self.fetch(&format!("{url}.sha256")).await?;
        let expected = parse_sha256(&String::from_utf8_lossy(&checksum))
            .ok_or_else(|| InstallerError::Download("malformed uv checksum".into()))?;
        if sha256_hex(&archive) != expected {
            return Err(InstallerError::Download("uv checksum mismatch".into()));
        }
        let staging = tempfile::Builder::new()
            .prefix(".uv-extract-")
            .tempdir_in(destination.parent().ok_or(InstallerError::PathEscape)?)?;
        extract_uv(staging.path(), &asset, &archive, destination).await
    }
}

async fn extract_uv(
    staging: &Path,
    asset: &str,
    archive: &[u8],
    destination: &Path,
) -> Result<(), InstallerError> {
    let output_dir = staging.join("out");
    fs::create_dir_all(&output_dir)?;
    let archive_path = staging.join(asset);
    fs::write(&archive_path, archive)?;
    let tar = if cfg!(windows) {
        // Windows ships bsdtar, the only stock extractor for .zip without PowerShell.
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
            .join("System32")
            .join("tar.exe")
    } else {
        PathBuf::from("tar")
    };
    let output = crate::background_command(tar)
        .arg("-xf")
        .arg(&archive_path)
        .arg("-C")
        .arg(&output_dir)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await?;
    if !output.status.success() {
        return Err(InstallerError::Download(format!(
            "archive extraction failed: {}",
            tail_text(&output.stderr)
        )));
    }
    let binary = find_file(&output_dir, uv_binary_name())?
        .ok_or_else(|| InstallerError::Download("uv binary missing from archive".into()))?;
    fs::copy(binary, destination)?;
    Ok(())
}

fn find_file(root: &Path, name: &str) -> io::Result<Option<PathBuf>> {
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let metadata = fs::symlink_metadata(entry.path())?;
            if is_link(&metadata) {
                continue;
            }
            if metadata.is_dir() {
                pending.push(entry.path());
            } else if entry.file_name() == name {
                return Ok(Some(entry.path()));
            }
        }
    }
    Ok(None)
}

fn uv_binary_name() -> &'static str {
    if cfg!(windows) {
        "uv.exe"
    } else {
        "uv"
    }
}

fn find_uv_on_path() -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|directory| directory.join(uv_binary_name()))
        .find(|candidate| candidate.is_file())
}

pub(crate) fn uv_asset_name(os: &str, arch: &str) -> Result<String, InstallerError> {
    let triple = match (os, arch) {
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        ("windows", "aarch64") => "aarch64-pc-windows-msvc",
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        _ => return Err(InstallerError::UnsupportedPlatform),
    };
    let extension = if os == "windows" { "zip" } else { "tar.gz" };
    Ok(format!("uv-{triple}.{extension}"))
}

fn parse_sha256(text: &str) -> Option<String> {
    let token = text.split_whitespace().next()?.to_ascii_lowercase();
    (token.len() == 64 && token.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(token)
}

fn sha256_hex(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn tail_text(bytes: &[u8]) -> String {
    let start = bytes.len().saturating_sub(STDERR_TAIL_BYTES);
    String::from_utf8_lossy(&bytes[start..]).trim().to_owned()
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

fn venv_python(venv: &Path) -> PathBuf {
    if cfg!(windows) {
        venv.join("Scripts").join("python.exe")
    } else {
        venv.join("bin").join("python")
    }
}

fn relative_python() -> &'static str {
    if cfg!(windows) {
        ".venv/Scripts/python.exe"
    } else {
        ".venv/bin/python"
    }
}

fn simplified(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            if !rest.starts_with("UNC\\") {
                return PathBuf::from(rest);
            }
        }
    }
    path
}

fn directory_bytes(root: &Path) -> io::Result<u64> {
    let mut total = 0;
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let metadata = fs::symlink_metadata(entry.path())?;
            if is_link(&metadata) {
                continue;
            }
            if metadata.is_dir() {
                pending.push(entry.path());
            } else {
                total += metadata.len();
            }
        }
    }
    Ok(total)
}

#[derive(Debug, Default)]
struct HinomoInstallOptions {
    extra_index_urls: Vec<String>,
    no_deps_packages: Vec<String>,
}

fn parse_string_array(
    table: &toml::value::Table,
    key: &str,
    error_message: &'static str,
) -> Result<Vec<String>, InstallerError> {
    let Some(value) = table.get(key) else {
        return Ok(Vec::new());
    };
    let array = value
        .as_array()
        .ok_or(InstallerError::EngineSourceMissing(error_message))?;
    let mut items = Vec::with_capacity(array.len());
    for entry in array {
        let text = entry
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or(InstallerError::EngineSourceMissing(error_message))?;
        items.push(text.to_owned());
    }
    Ok(items)
}

fn parse_hinomo_install_options(pyproject: &Path) -> Result<HinomoInstallOptions, InstallerError> {
    let document: toml::Value = fs::read_to_string(pyproject)?
        .parse()
        .map_err(|_| InstallerError::EngineSourceMissing("pyproject.toml is not valid TOML"))?;
    let Some(hinomo) = document
        .get("tool")
        .and_then(|tool| tool.get("hinomo"))
        .and_then(toml::Value::as_table)
    else {
        return Ok(HinomoInstallOptions::default());
    };
    Ok(HinomoInstallOptions {
        extra_index_urls: parse_string_array(
            hinomo,
            "extra_index_urls",
            "tool.hinomo.extra_index_urls must be an array of non-empty strings",
        )?,
        no_deps_packages: parse_string_array(
            hinomo,
            "no_deps_packages",
            "tool.hinomo.no_deps_packages must be an array of non-empty strings",
        )?,
    })
}

fn project_version(pyproject: &Path) -> Result<String, InstallerError> {
    let document: toml::Value = fs::read_to_string(pyproject)?
        .parse()
        .map_err(|_| InstallerError::EngineSourceMissing("pyproject.toml is not valid TOML"))?;
    document
        .get("project")
        .and_then(|project| project.get("version"))
        .and_then(toml::Value::as_str)
        .map(str::to_owned)
        .ok_or(InstallerError::EngineSourceMissing(
            "pyproject.toml has no project.version",
        ))
}

pub(crate) fn write_json_atomically<T: Serialize>(
    path: &Path,
    value: &T,
) -> Result<(), InstallerError> {
    stage_json(path, value)?
        .persist(path)
        .map_err(|e| e.error)?;
    Ok(())
}

pub(crate) fn stage_json<T: Serialize>(
    path: &Path,
    value: &T,
) -> Result<tempfile::NamedTempFile, InstallerError> {
    let mut staging =
        tempfile::NamedTempFile::new_in(path.parent().ok_or(InstallerError::PathEscape)?)?;
    serde_json::to_writer_pretty(&mut staging, value)?;
    staging.as_file().sync_all()?;
    Ok(staging)
}

fn read_regular_file(path: &Path) -> Option<Vec<u8>> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if is_link(&metadata) || !metadata.is_file() {
        return None;
    }
    fs::read(path).ok()
}

fn is_kukkiri_engine(engine_id: &str) -> bool {
    engine_id.starts_with("mosaic-kukkiri-")
}

fn verify_real_subdir(
    root_canon: &Path,
    base: &Path,
    segments: &[&str],
) -> Result<Option<PathBuf>, InstallerError> {
    let mut current = base.to_path_buf();
    for segment in segments {
        current.push(segment);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if is_link(&metadata) || !metadata.is_dir() {
                    return Err(InstallerError::PathEscape);
                }
                let canonical = current.canonicalize()?;
                if !canonical.starts_with(root_canon) {
                    return Err(InstallerError::PathEscape);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(Some(current))
}

/// M0 §3.2 Windows post-install hook for kukkiri engines:
/// Copies `nvidia/cuda_runtime/bin/cudart64_12.dll` into `PyNvVideoCodec/` inside the
/// isolated `.venv` and verifies the copied DLL's SHA-256 digest while refusing links/escapes.
pub(crate) fn apply_kukkiri_windows_cuda_runtime_dll(venv: &Path) -> Result<bool, InstallerError> {
    let venv_meta = fs::symlink_metadata(venv)?;
    if is_link(&venv_meta) || !venv_meta.is_dir() {
        return Err(InstallerError::PathEscape);
    }
    let venv_canon = venv.canonicalize()?;
    let Some(target_dir) = verify_real_subdir(
        &venv_canon,
        venv,
        &["Lib", "site-packages", "PyNvVideoCodec"],
    )?
    else {
        return Ok(false);
    };
    let Some(source_dir) = verify_real_subdir(
        &venv_canon,
        venv,
        &["Lib", "site-packages", "nvidia", "cuda_runtime", "bin"],
    )?
    else {
        return Err(InstallerError::PostInstallFailed(
            "PyNvVideoCodec requires cudart64_12.dll from nvidia-cuda-runtime-cu12, but source directory was not found",
        ));
    };
    let source_dll = source_dir.join("cudart64_12.dll");
    match fs::symlink_metadata(&source_dll) {
        Ok(metadata) => {
            if is_link(&metadata) || !metadata.is_file() {
                return Err(InstallerError::PathEscape);
            }
            if !source_dll.canonicalize()?.starts_with(&venv_canon) {
                return Err(InstallerError::PathEscape);
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(InstallerError::PostInstallFailed(
                "PyNvVideoCodec requires cudart64_12.dll from nvidia-cuda-runtime-cu12, but source file was not found",
            ));
        }
        Err(error) => return Err(error.into()),
    }
    let destination_dll = target_dir.join("cudart64_12.dll");
    match fs::symlink_metadata(&destination_dll) {
        Ok(metadata) => {
            if is_link(&metadata) || !metadata.is_file() {
                return Err(InstallerError::PathEscape);
            }
            if !destination_dll.canonicalize()?.starts_with(&venv_canon) {
                return Err(InstallerError::PathEscape);
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }

    let source_bytes = fs::read(&source_dll)?;
    let expected_sha256 = sha256_hex(&source_bytes);
    let staging = target_dir.join(format!(".cudart64_12.dll.{}.tmp", Uuid::new_v4()));
    fs::write(&staging, &source_bytes)?;
    fs::rename(&staging, &destination_dll).inspect_err(|_| {
        let _ = fs::remove_file(&staging);
    })?;

    let copied_meta = fs::symlink_metadata(&destination_dll)?;
    if is_link(&copied_meta) || !copied_meta.is_file() {
        let _ = fs::remove_file(&destination_dll);
        return Err(InstallerError::PathEscape);
    }
    let copied_bytes = fs::read(&destination_dll)?;
    if sha256_hex(&copied_bytes) != expected_sha256 {
        let _ = fs::remove_file(&destination_dll);
        return Err(InstallerError::PostInstallFailed(
            "copied cudart64_12.dll failed SHA-256 verification",
        ));
    }
    Ok(true)
}

#[derive(Clone)]
pub struct EngineInstaller {
    data_root: PathBuf,
    engines_root: PathBuf,
    catalog: EngineCatalog,
    source_provider: Arc<dyn sources::SourceProvider>,
    uv_provider: Arc<dyn UvProvider>,
    compute_backend: ComputeBackend,
}

impl EngineInstaller {
    pub fn new(
        data_root: impl Into<PathBuf>,
        engines_root: impl Into<PathBuf>,
        catalog: EngineCatalog,
        uv_provider: Arc<dyn UvProvider>,
    ) -> Self {
        Self {
            data_root: data_root.into(),
            engines_root: engines_root.into(),
            catalog,
            source_provider: Arc::new(sources::GithubSource),
            uv_provider,
            compute_backend: ComputeBackend::Cuda,
        }
    }

    pub fn with_compute_backend(mut self, backend: ComputeBackend) -> Self {
        self.compute_backend = backend;
        self
    }

    pub fn compute_backend(&self) -> &ComputeBackend {
        &self.compute_backend
    }

    fn envs_root(&self) -> PathBuf {
        self.data_root.join("envs")
    }

    // A CUDA environment can still import torch on AMD and silently run on CPU.
    // Keep the original path for CUDA and engines without backend-specific wheels.
    fn engine_dir(&self, entry: &CatalogEntry) -> PathBuf {
        if let ComputeBackend::Rocm { gfx_arch, .. } = &self.compute_backend {
            if !entry.pytorch_index.is_empty() {
                let arch = sanitize_gfx_arch(Some(gfx_arch));
                return self.envs_root().join(format!("{}.rocm-{arch}", entry.id));
            }
        }
        self.envs_root().join(&entry.id)
    }

    fn byob_config(&self, engine_id: &str) -> PathBuf {
        self.data_root
            .join("byob")
            .join(format!("{engine_id}.json"))
    }

    fn entry(&self, engine_id: &str) -> Result<&CatalogEntry, InstallerError> {
        if engine_id.trim().is_empty() {
            return Err(InstallerError::EmptyEngineId);
        }
        self.catalog
            .get(engine_id)
            .ok_or_else(|| InstallerError::UnknownEngine(engine_id.to_owned()))
    }

    fn verify_owned(&self, directory: &Path) -> Result<(), InstallerError> {
        sources::no_links(directory)?;
        let envs = self.envs_root();
        let envs_metadata = fs::symlink_metadata(&envs)?;
        if is_link(&envs_metadata) || !envs_metadata.is_dir() {
            return Err(InstallerError::PathEscape);
        }
        let metadata = fs::symlink_metadata(directory)?;
        if is_link(&metadata) || !metadata.is_dir() {
            return Err(InstallerError::PathEscape);
        }
        let canonical = directory.canonicalize()?;
        if canonical.parent() != Some(envs.canonicalize()?.as_path())
            || canonical.file_name() != directory.file_name()
        {
            return Err(InstallerError::PathEscape);
        }
        Ok(())
    }

    fn remove_owned_directory(&self, directory: &Path) -> Result<(), InstallerError> {
        match fs::symlink_metadata(directory) {
            Ok(_) => {
                self.verify_owned(directory)?;
                self.protect_external(directory)?;
                fs::remove_dir_all(directory)?;
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    fn lock_engine(&self, engine_id: &str) -> Result<File, InstallerError> {
        sources::no_links(&self.data_root)?;
        if let Ok(metadata) = fs::symlink_metadata(&self.data_root) {
            if is_link(&metadata) || !metadata.is_dir() {
                return Err(InstallerError::PathEscape);
            }
        }
        let envs = self.envs_root();
        match fs::symlink_metadata(&envs) {
            Ok(metadata) => {
                if is_link(&metadata) || !metadata.is_dir() {
                    return Err(InstallerError::PathEscape);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::create_dir_all(&envs)?;
                let metadata = fs::symlink_metadata(&envs)?;
                if is_link(&metadata) || !metadata.is_dir() {
                    return Err(InstallerError::PathEscape);
                }
            }
            Err(error) => return Err(error.into()),
        }
        let lock_path = envs.join(format!(".{engine_id}.lock"));
        if let Ok(metadata) = fs::symlink_metadata(&lock_path) {
            if is_link(&metadata) || !metadata.is_file() {
                return Err(InstallerError::PathEscape);
            }
        }
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)?;
        lock.try_lock_exclusive()
            .map_err(|_| InstallerError::Busy)?;
        Ok(lock)
    }

    fn lock_installation(&self, engine_id: &str) -> Result<(File, Option<File>), InstallerError> {
        let lock = self.lock_engine(engine_id)?;
        let shared = if engine_id.starts_with("upscale-seedvr2-") {
            Some(self.lock_engine("seedvr2")?)
        } else {
            None
        };
        Ok((lock, shared))
    }

    fn load_marker(&self, directory: &Path, engine_id: &str) -> Option<InstallMarker> {
        let marker: InstallMarker =
            serde_json::from_slice(&read_regular_file(&directory.join(MARKER_FILE))?).ok()?;
        (marker.engine_id == engine_id && marker.accepted_license).then_some(marker)
    }

    fn environment_fingerprint(&self, entry: &CatalogEntry) -> Result<String, InstallerError> {
        let source = self.engines_root.join(&entry.id);
        Ok(sha256_hex(&serde_json::to_vec(&(
            ENGINE_PYTHON,
            std::env::consts::OS,
            std::env::consts::ARCH,
            &self.compute_backend,
            &entry.pytorch_index,
            fs::read(source.join("pyproject.toml"))?,
            read_regular_file(&source.join("uv.lock")),
        ))?))
    }

    fn is_installed(&self, directory: &Path, entry: &CatalogEntry) -> bool {
        let engine_id = entry.id.as_str();
        let Some(marker) = self.load_marker(directory, engine_id) else {
            return false;
        };
        // Kukkiri archives share the same Python package version. An older
        // environment must not be reported as running the newly pinned fork.
        if is_kukkiri_engine(engine_id)
            && marker.active_source_rev.as_deref() != crate::updates::pinned(engine_id)
        {
            return false;
        }
        // Diffusers 0.29 environments can have the same adapter version but
        // cannot load the Transformers 5 pipeline used by this release.
        if engine_id == "watermark-diffueraser" {
            let Ok(expected) = self.environment_fingerprint(entry) else {
                return false;
            };
            if marker.environment_fingerprint.as_ref() != Some(&expected) {
                return false;
            }
        }
        venv_python(&directory.join(VENV_DIR)).is_file()
    }

    pub async fn ensure_uv(&self) -> Result<PathBuf, InstallerError> {
        if let Some(path) = self.uv_provider.find_on_path() {
            return Ok(path);
        }
        let bin = self.data_root.join("bin");
        let target = bin.join(uv_binary_name());
        if target.is_file() {
            return Ok(target);
        }
        fs::create_dir_all(&bin)?;
        let staging = tempfile::TempPath::try_from_path(
            bin.join(format!(".uv-download-{}", Uuid::new_v4())),
        )?;
        self.uv_provider.download(&staging).await?;
        if !staging.is_file() {
            return Err(InstallerError::Download(
                "provider produced no uv binary".into(),
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&staging, fs::Permissions::from_mode(0o755))?;
        }
        fs::rename(&staging, &target)?;
        Ok(target)
    }

    pub fn status(&self, engine_id: &str) -> Result<EngineInstallStatus, InstallerError> {
        let entry = self.entry(engine_id)?;
        let mut status = EngineInstallStatus {
            engine_id: entry.id.clone(),
            installed: false,
            venv_path: None,
            disk_bytes: 0,
            license: entry.license.clone(),
            non_commercial: entry.non_commercial,
            byob: entry.byob,
            byob_path: None,
        };
        if entry.byob {
            let registration = read_regular_file(&self.byob_config(&entry.id))
                .and_then(|bytes| serde_json::from_slice::<ByobRegistration>(&bytes).ok())
                .filter(|registration| {
                    registration.engine_id == entry.id && registration.accepted_license
                });
            if let Some(registration) = registration {
                status.installed = registration.sdk_path.is_dir();
                status.byob_path = Some(registration.sdk_path);
            }
            return Ok(status);
        }
        let directory = self.engine_dir(entry);
        match fs::symlink_metadata(&directory) {
            Ok(_) => {
                self.verify_owned(&directory)?;
                status.disk_bytes = directory_bytes(&directory)?;
                if self.is_installed(&directory, entry) {
                    status.installed = true;
                    status.venv_path = Some(directory.join(VENV_DIR));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        Ok(status)
    }

    pub fn register_byob_path(
        &self,
        engine_id: &str,
        sdk_dir: &Path,
        accepted_license: bool,
    ) -> Result<EngineInstallStatus, InstallerError> {
        let entry = self.entry(engine_id)?;
        if !accepted_license {
            return Err(InstallerError::LicenseNotAccepted);
        }
        if !entry.byob {
            return Err(InstallerError::NotByob);
        }
        let sdk = sdk_dir
            .canonicalize()
            .map_err(|_| InstallerError::InvalidByobPath("folder does not exist"))?;
        if !sdk.is_dir() {
            return Err(InstallerError::InvalidByobPath("path is not a folder"));
        }
        let mut contents = fs::read_dir(&sdk)
            .map_err(|_| InstallerError::InvalidByobPath("folder is not readable"))?;
        if contents.next().is_none() {
            return Err(InstallerError::InvalidByobPath("folder is empty"));
        }
        let config = self.byob_config(&entry.id);
        let directory = config.parent().ok_or(InstallerError::PathEscape)?;
        fs::create_dir_all(directory)?;
        if is_link(&fs::symlink_metadata(directory)?) {
            return Err(InstallerError::PathEscape);
        }
        write_json_atomically(
            &config,
            &ByobRegistration {
                engine_id: entry.id.clone(),
                sdk_path: simplified(sdk),
                registered_at_unix_secs: unix_seconds(),
                accepted_license: true,
            },
        )?;
        self.status(engine_id)
    }

    pub async fn install(
        &self,
        engine_id: &str,
        accepted_license: bool,
        on_progress: impl FnMut(InstallProgress) + Send,
    ) -> Result<EngineInstallStatus, InstallerError> {
        self.install_cancellable(
            engine_id,
            accepted_license,
            CancellationToken::new(),
            on_progress,
        )
        .await
    }

    pub async fn install_cancellable(
        &self,
        engine_id: &str,
        accepted_license: bool,
        cancel: CancellationToken,
        on_progress: impl FnMut(InstallProgress) + Send,
    ) -> Result<EngineInstallStatus, InstallerError> {
        let entry = self.entry(engine_id)?;
        if !accepted_license {
            return Err(InstallerError::LicenseNotAccepted);
        }
        if entry.byob {
            return Err(InstallerError::ByobRequiresRegistration);
        }
        let source = self.engines_root.join(&entry.id);
        let pyproject = source.join("pyproject.toml");
        if !pyproject.is_file() {
            return Err(InstallerError::EngineSourceMissing(
                "pyproject.toml not found",
            ));
        }
        if cancel.is_cancelled() {
            return Err(InstallerError::Cancelled);
        }
        let version = project_version(&pyproject)?;
        let _locks = self.lock_installation(engine_id)?;
        let envs = self.envs_root();
        if is_link(&fs::symlink_metadata(&envs)?) {
            return Err(InstallerError::PathEscape);
        }
        let directory = self.engine_dir(entry);
        let mut progress = Reporter::new(cancel, &directory, on_progress);
        progress.phase(InstallPhase::PreparingUv, "preparing Engine source and uv")?;
        let view = self.prepare_source(engine_id, &mut progress).await?;
        progress.check()?;
        if fs::symlink_metadata(&directory).is_ok() {
            self.verify_owned(&directory)?;
            if self.is_installed(&directory, entry) {
                if let Some(view) = view {
                    let mut marker = self
                        .load_marker(&directory, engine_id)
                        .ok_or(InstallerError::NotInstalled)?;
                    marker.set_source(Some(&view));
                    write_json_atomically(&directory.join(MARKER_FILE), &marker)?;
                    return self.status(engine_id);
                }
                return Err(InstallerError::AlreadyInstalled);
            }
            self.remove_owned_directory(&directory)?;
        }

        let uv = progress.wait(self.ensure_uv()).await?;
        progress.check()?;
        fs::create_dir(&directory)?;
        let provisioned = self
            .provision(
                entry,
                &uv,
                &source,
                &directory,
                (&version, view.as_ref()),
                &mut progress,
            )
            .await;
        match provisioned {
            Ok(()) => self.status(&entry.id),
            Err(cause) => Err(match self.remove_owned_directory(&directory) {
                Ok(()) => cause,
                Err(_) => InstallerError::RollbackFailed {
                    cause: cause.to_string(),
                },
            }),
        }
    }

    async fn provision(
        &self,
        entry: &CatalogEntry,
        uv: &Path,
        source: &Path,
        directory: &Path,
        (version, view): (&str, Option<&PathView>),
        progress: &mut Reporter<impl FnMut(InstallProgress) + Send>,
    ) -> Result<(), InstallerError> {
        let venv = directory.join(VENV_DIR);
        let python = venv_python(&venv);
        let cache = self.data_root.join("uv-cache");
        let environment = [
            ("UV_CACHE_DIR", cache.as_os_str()),
            ("UV_PROJECT_ENVIRONMENT", venv.as_os_str()),
        ];

        progress.phase(
            InstallPhase::CreatingEnvironment,
            format!("creating isolated Python {ENGINE_PYTHON} environment"),
        )?;
        let args: Vec<OsString> = vec![
            "venv".into(),
            "--python".into(),
            ENGINE_PYTHON.into(),
            venv.clone().into_os_string(),
        ];
        progress
            .run_uv_streaming(uv, "venv", &args, &environment)
            .await?;

        progress.phase(
            InstallPhase::InstallingPackages,
            "installing Engine dependencies",
        )?;
        let index = (!entry.pytorch_index.is_empty()).then_some(entry.pytorch_index.as_str());
        let pyproject = source.join("pyproject.toml");
        if let ComputeBackend::Rocm {
            gfx_arch,
            index_url,
        } = &self.compute_backend
        {
            if index.is_some() {
                let nightly = index_url.starts_with("https://nightly.repo.amd.com/rocm/");
                let channel = if nightly { "nightly" } else { "stable" };
                let prerelease = if nightly {
                    "--prerelease=allow"
                } else {
                    "--prerelease=disallow"
                };
                let options = parse_hinomo_install_options(&pyproject)?;
                let (deps, excluded) = parse_rocm_dependencies(&pyproject)?;
                let (torch_specs, other_specs) = split_rocm_dependencies(&deps, gfx_arch);
                // Both pip passes resolve transitive dependencies outside the uv project.
                // Keep the exclusion file alive for both, including on Windows.
                let excludes = if excluded.is_empty() {
                    None
                } else {
                    let path = tempfile::Builder::new()
                        .suffix(".txt")
                        .tempfile_in(directory)?
                        .into_temp_path();
                    fs::write(&path, excluded.join("\n") + "\n")?;
                    Some(path)
                };
                let apply_excludes = |args: &mut Vec<OsString>| {
                    if let Some(path) = &excludes {
                        args.extend(["--excludes".into(), path.as_os_str().into()]);
                    }
                };
                if !torch_specs.is_empty() {
                    progress.phase(
                        InstallPhase::InstallingPackages,
                        format!("installing ROCm PyTorch ({gfx_arch}) from {channel} index"),
                    )?;
                    let mut torch_args: Vec<OsString> = vec![
                        "pip".into(),
                        "install".into(),
                        "--python".into(),
                        python.as_os_str().into(),
                        prerelease.into(),
                        "--index".into(),
                        index_url.into(),
                        "--default-index".into(),
                        "https://pypi.org/simple".into(),
                        "--index-strategy".into(),
                        "first-index".into(),
                    ];
                    apply_excludes(&mut torch_args);
                    for spec in &torch_specs {
                        torch_args.push(spec.into());
                    }
                    progress
                        .run_uv_streaming(uv, "pip install rocm torch", &torch_args, &environment)
                        .await?;
                }

                let constraints_file = directory.join(".hinomo-rocm-constraints.txt");
                let freeze = crate::background_command(uv)
                    .args([
                        OsStr::new("pip"),
                        OsStr::new("freeze"),
                        OsStr::new("--python"),
                        python.as_os_str(),
                    ])
                    .envs(environment.iter().copied())
                    .env_remove("VIRTUAL_ENV")
                    .stdin(Stdio::null())
                    .kill_on_drop(true)
                    .output()
                    .await?;
                let mut constraints = String::new();
                if freeze.status.success() {
                    for line in String::from_utf8_lossy(&freeze.stdout).lines() {
                        let line = line.trim();
                        if !line.is_empty() && is_rocm_torch_constraint_line(line) {
                            constraints.push_str(line);
                            constraints.push('\n');
                        }
                    }
                }
                if !constraints.is_empty() {
                    fs::write(&constraints_file, &constraints)?;
                }

                let req_file = directory.join(".hinomo-rocm-requirements.txt");
                let install_rest = async {
                    if !other_specs.is_empty() {
                        fs::write(&req_file, other_specs.join("\n") + "\n")?;
                        let mut rest_args: Vec<OsString> = vec![
                            "pip".into(),
                            "install".into(),
                            "--python".into(),
                            python.as_os_str().into(),
                            prerelease.into(),
                            "--extra-index-url".into(),
                            index_url.into(),
                            "--index-strategy".into(),
                            "unsafe-best-match".into(),
                            "-r".into(),
                            req_file.clone().into_os_string(),
                        ];
                        apply_excludes(&mut rest_args);
                        if constraints_file.is_file() {
                            rest_args.extend([
                                "--constraint".into(),
                                constraints_file.clone().into_os_string(),
                            ]);
                        }
                        progress
                            .run_uv_streaming(uv, "pip install", &rest_args, &environment)
                            .await?;
                    }
                    let mut seen_nodeps_torch: std::collections::BTreeSet<String> = torch_specs
                        .iter()
                        .map(|s| dependency_package_name(s))
                        .collect();
                    let extra = sanitize_gfx_arch(Some(gfx_arch));
                    let mut rocm_torch_nodeps: Vec<String> = Vec::new();
                    let mut rocm_nodeps: Vec<String> = Vec::new();
                    for pkg in options.no_deps_packages {
                        if is_nvidia_only_package(&pkg) {
                            continue;
                        }
                        let name = dependency_package_name(&pkg);
                        let rewritten = match name.as_str() {
                            "torch" => Some(format!("torch[device-{extra}]=={ROCM_TORCH_VERSION}")),
                            "torchvision" => Some(format!(
                                "torchvision[device-{extra}]=={ROCM_TORCHVISION_VERSION}"
                            )),
                            "torchaudio" => Some(format!("torchaudio=={ROCM_TORCHAUDIO_VERSION}")),
                            _ => None,
                        };
                        if let Some(spec) = rewritten {
                            if seen_nodeps_torch.insert(name) {
                                rocm_torch_nodeps.push(spec);
                            }
                        } else {
                            rocm_nodeps.push(pkg);
                        }
                    }
                    if !rocm_torch_nodeps.is_empty() {
                        let mut torch_nodeps_args: Vec<OsString> = vec![
                            "pip".into(),
                            "install".into(),
                            "--python".into(),
                            python.as_os_str().into(),
                            "--no-deps".into(),
                            prerelease.into(),
                            "--index".into(),
                            index_url.into(),
                            "--default-index".into(),
                            "https://pypi.org/simple".into(),
                            "--index-strategy".into(),
                            "first-index".into(),
                        ];
                        for spec in rocm_torch_nodeps {
                            torch_nodeps_args.push(spec.into());
                        }
                        progress
                            .run_uv_streaming(
                                uv,
                                "pip install rocm torch --no-deps",
                                &torch_nodeps_args,
                                &environment,
                            )
                            .await?;
                    }
                    if !rocm_nodeps.is_empty() {
                        let mut nodeps_args: Vec<OsString> = vec![
                            "pip".into(),
                            "install".into(),
                            "--python".into(),
                            python.as_os_str().into(),
                            "--no-deps".into(),
                        ];
                        for package in rocm_nodeps {
                            nodeps_args.push(package.into());
                        }
                        progress
                            .run_uv_streaming(
                                uv,
                                "pip install --no-deps",
                                &nodeps_args,
                                &environment,
                            )
                            .await?;
                    }
                    Ok::<(), InstallerError>(())
                }
                .await;
                let _ = fs::remove_file(&req_file);
                let _ = fs::remove_file(&constraints_file);
                install_rest?;
            } else {
                let args: Vec<OsString> = vec![
                    "pip".into(),
                    "install".into(),
                    "--python".into(),
                    python.as_os_str().into(),
                    "-r".into(),
                    pyproject.into_os_string(),
                ];
                progress
                    .run_uv_streaming(uv, "pip install", &args, &environment)
                    .await?;
            }
        } else if source.join("uv.lock").is_file() {
            let mut args: Vec<OsString> = vec![
                "sync".into(),
                "--frozen".into(),
                "--no-install-project".into(),
                "--project".into(),
                source.as_os_str().into(),
                "--python".into(),
                python.as_os_str().into(),
            ];
            if let Some(index) = index {
                args.extend(["--index".into(), index.into()]);
            }
            progress
                .run_uv_streaming(uv, "sync", &args, &environment)
                .await?;
        } else {
            let options = parse_hinomo_install_options(&pyproject)?;
            let mut extra_indexes: Vec<String> = Vec::new();
            if let Some(index) = index {
                extra_indexes.push(index.to_owned());
            }
            for url in options.extra_index_urls {
                if !extra_indexes.contains(&url) {
                    extra_indexes.push(url);
                }
            }

            let mut args: Vec<OsString> = vec![
                "pip".into(),
                "install".into(),
                "--python".into(),
                python.as_os_str().into(),
                "-r".into(),
                pyproject.into_os_string(),
            ];
            for url in &extra_indexes {
                args.extend(["--extra-index-url".into(), url.into()]);
            }
            if !extra_indexes.is_empty() {
                args.extend(["--index-strategy".into(), "unsafe-best-match".into()]);
            }
            progress
                .run_uv_streaming(uv, "pip install", &args, &environment)
                .await?;

            if !options.no_deps_packages.is_empty() {
                progress.phase(
                    InstallPhase::InstallingPackages,
                    "installing Engine packages (--no-deps)",
                )?;
                let mut nodeps_args: Vec<OsString> = vec![
                    "pip".into(),
                    "install".into(),
                    "--python".into(),
                    python.as_os_str().into(),
                    "--no-deps".into(),
                ];
                for url in &extra_indexes {
                    nodeps_args.extend(["--extra-index-url".into(), url.into()]);
                }
                if !extra_indexes.is_empty() {
                    nodeps_args.extend(["--index-strategy".into(), "unsafe-best-match".into()]);
                }
                for package in options.no_deps_packages {
                    nodeps_args.push(package.into());
                }
                progress
                    .run_uv_streaming(uv, "pip install --no-deps", &nodeps_args, &environment)
                    .await?;
            }
        }

        progress.phase(InstallPhase::Finalizing, "recording installation")?;
        if !python.is_file() {
            return Err(InstallerError::EngineSourceMissing(
                "environment has no Python interpreter",
            ));
        }
        if cfg!(windows)
            && matches!(self.compute_backend, ComputeBackend::Cuda)
            && is_kukkiri_engine(&entry.id)
        {
            apply_kukkiri_windows_cuda_runtime_dll(&venv)?;
        }
        let mut marker = InstallMarker {
            schema_version: schema_version(),
            pinned_rev: None,
            active_source_rev: None,
            previous_source_rev: None,
            verification_status: unknown(),
            source_origin: managed_origin(),
            environment_fingerprint: Some(self.environment_fingerprint(entry)?),
            engine_id: entry.id.clone(),
            version: version.to_owned(),
            installed_at_unix_secs: unix_seconds(),
            python_relative: relative_python().to_owned(),
            python_absolute: python,
            accepted_license: true,
        };
        marker.set_source(view);
        progress.check()?;
        write_json_atomically(&directory.join(MARKER_FILE), &marker)
    }

    pub fn uninstall(&self, engine_id: &str) -> Result<(), InstallerError> {
        let entry = self.entry(engine_id)?;
        if entry.byob {
            let config = self.byob_config(&entry.id);
            let directory = config.parent().ok_or(InstallerError::PathEscape)?;
            return match fs::symlink_metadata(&config) {
                Ok(metadata) => {
                    if is_link(&metadata)
                        || !metadata.is_file()
                        || is_link(&fs::symlink_metadata(directory)?)
                    {
                        return Err(InstallerError::PathEscape);
                    }
                    Ok(fs::remove_file(&config)?)
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    Err(InstallerError::NotInstalled)
                }
                Err(error) => Err(error.into()),
            };
        }
        let directory = self.engine_dir(entry);
        match fs::symlink_metadata(&directory) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(InstallerError::NotInstalled)
            }
            Err(error) => return Err(error.into()),
        }
        self.verify_owned(&directory)?;
        let _lock = self.lock_engine(&entry.id)?;
        self.remove_owned_directory(&directory)
    }

    pub fn resolve_engine_command(&self, engine_id: &str) -> Result<EngineCommand, InstallerError> {
        let entry = self.entry(engine_id)?;
        if entry.byob {
            return Err(InstallerError::ByobNotPython);
        }
        if entry.entrypoint.is_none() {
            return Err(InstallerError::EntrypointMissing);
        }
        let directory = self.engine_dir(entry);
        match fs::symlink_metadata(&directory) {
            Ok(_) => self.verify_owned(&directory)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(InstallerError::NotInstalled)
            }
            Err(error) => return Err(error.into()),
        }
        if !self.is_installed(&directory, entry) {
            return Err(InstallerError::NotInstalled);
        }
        let entrypoint = self.engines_root.join(&entry.id).join("entrypoint.py");
        if !entrypoint.is_file() {
            return Err(InstallerError::EntrypointMissing);
        }
        let mut command = EngineCommand {
            env: Default::default(),
            program: venv_python(&directory.join(VENV_DIR)),
            args: vec![entrypoint.into_os_string()],
        };
        sources::no_links(&directory.join(VENV_DIR))?;
        #[cfg(windows)]
        sources::no_links(&command.program)?;
        self.source_env(engine_id, &mut command)?;
        Ok(command)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct MockUv {
        on_path: Option<PathBuf>,
        downloads: AtomicUsize,
        fail_download: bool,
    }

    impl MockUv {
        fn new(on_path: Option<PathBuf>) -> Arc<Self> {
            Arc::new(Self {
                on_path,
                downloads: AtomicUsize::new(0),
                fail_download: false,
            })
        }
    }

    #[async_trait]
    impl UvProvider for MockUv {
        fn find_on_path(&self) -> Option<PathBuf> {
            self.on_path.clone()
        }
        async fn download(&self, destination: &Path) -> Result<(), InstallerError> {
            self.downloads.fetch_add(1, Ordering::SeqCst);
            fs::write(destination, b"mock uv")?;
            if self.fail_download {
                return Err(InstallerError::Download("synthetic network failure".into()));
            }
            Ok(())
        }
    }

    const FAKE_UV: &str = r#"
import json, os, sys
from pathlib import Path

here = Path(__file__).resolve().parent
args = sys.argv[1:]
with (here / "calls.log").open("a", encoding="utf-8") as log:
    log.write(json.dumps({"args": args, "cache": os.environ.get("UV_CACHE_DIR"),
                          "project_env": os.environ.get("UV_PROJECT_ENVIRONMENT")}) + "\n")
fail = here / "fail"
if fail.exists() and fail.read_text().strip() == args[0]:
    sys.stderr.write("synthetic uv failure")
    sys.exit(3)
exe = "Scripts/python.exe" if os.name == "nt" else "bin/python"
if args[0] == "venv":
    venv = Path(args[-1])
    (venv / exe).parent.mkdir(parents=True)
    (venv / exe).write_bytes(b"fake-python")
    (venv / "pyvenv.cfg").write_text("home = fake\n")
else:
    venv = Path(os.environ["UV_PROJECT_ENVIRONMENT"])
    (venv / "payload.bin").write_bytes(bytes(4096))
"#;

    pub(super) struct Fixture {
        root: tempfile::TempDir,
        pub(super) installer: EngineInstaller,
    }

    impl Fixture {
        fn data_root(&self) -> PathBuf {
            self.root.path().join("data")
        }
        fn engines_root(&self) -> PathBuf {
            self.root.path().join("engines")
        }
        pub(super) fn fake_dir(&self) -> PathBuf {
            self.root.path().join("fake-uv")
        }
        fn calls(&self) -> Vec<serde_json::Value> {
            fs::read_to_string(self.fake_dir().join("calls.log"))
                .unwrap_or_default()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        }
    }

    fn fake_uv(directory: &Path) -> PathBuf {
        fs::create_dir_all(directory).unwrap();
        fs::write(directory.join("uv_fake.py"), FAKE_UV).unwrap();
        let python = std::env::var("HINOMO_PYTHON").unwrap_or_else(|_| "python".into());
        let script = directory.join("uv_fake.py");
        if cfg!(windows) {
            let wrapper = directory.join("uv.cmd");
            fs::write(
                &wrapper,
                format!("@echo off\r\n\"{python}\" \"{}\" %*\r\n", script.display()),
            )
            .unwrap();
            wrapper
        } else {
            let wrapper = directory.join("uv");
            fs::write(
                &wrapper,
                format!(
                    "#!/bin/sh\nexec \"{python}\" \"{}\" \"$@\"\n",
                    script.display()
                ),
            )
            .unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
            }
            wrapper
        }
    }

    pub(super) fn fixture(with_lock: bool) -> Fixture {
        let root = tempfile::tempdir().unwrap();
        let engines = root.path().join("engines").join("watermark-lama");
        fs::create_dir_all(&engines).unwrap();
        fs::write(
            engines.join("pyproject.toml"),
            "[project]\nname = \"fixture\"\nversion = \"1.2.3\"\n",
        )
        .unwrap();
        fs::write(engines.join("entrypoint.py"), "").unwrap();
        if with_lock {
            fs::write(engines.join("uv.lock"), "version = 1\n").unwrap();
        }
        let uv = fake_uv(&root.path().join("fake-uv"));
        let provider = MockUv::new(Some(uv));
        let installer = EngineInstaller::new(
            root.path().join("data"),
            root.path().join("engines"),
            EngineCatalog::builtin().unwrap(),
            provider,
        );
        Fixture { root, installer }
    }

    pub(super) fn make_directory_link(link: &Path, target: &Path) {
        #[cfg(windows)]
        {
            let status = hinomo_core::background_command("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .stdout(Stdio::null())
                .status()
                .unwrap();
            assert!(status.success());
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    #[tokio::test]
    async fn rejects_unaccepted_license_and_invalid_ids_before_any_side_effect() {
        let fixture = fixture(true);
        let installer = &fixture.installer;
        assert!(matches!(
            installer.install("watermark-lama", false, |_| {}).await,
            Err(InstallerError::LicenseNotAccepted)
        ));
        for id in [
            "",
            "  ",
            "mock",
            "../watermark-lama",
            "watermark-lama/..",
            "WATERMARK-LAMA",
        ] {
            let error = installer.install(id, true, |_| {}).await.unwrap_err();
            assert!(
                matches!(
                    error,
                    InstallerError::EmptyEngineId | InstallerError::UnknownEngine(_)
                ),
                "{id}: {error:?}"
            );
            assert!(installer.uninstall(id).is_err());
            assert!(installer.status(id).is_err());
            assert!(installer.resolve_engine_command(id).is_err());
        }
        assert!(!fixture.data_root().exists());
        assert!(fixture.calls().is_empty());
    }

    #[tokio::test]
    async fn byob_engines_register_a_sdk_folder_instead_of_installing_python() {
        let fixture = fixture(true);
        let installer = &fixture.installer;
        let id = "upscale-rtx-byob";
        assert!(matches!(
            installer.install(id, true, |_| {}).await,
            Err(InstallerError::ByobRequiresRegistration)
        ));
        assert!(matches!(
            installer.resolve_engine_command(id),
            Err(InstallerError::ByobNotPython)
        ));
        let sdk = fixture.root.path().join("sdk");
        fs::create_dir(&sdk).unwrap();
        let invalid = |result: Result<EngineInstallStatus, InstallerError>| {
            assert!(
                matches!(result, Err(InstallerError::InvalidByobPath(_))),
                "{result:?}"
            );
        };
        invalid(installer.register_byob_path(id, &fixture.root.path().join("missing"), true));
        invalid(installer.register_byob_path(id, &sdk, true));
        fs::write(sdk.join("README.txt"), "sdk").unwrap();
        invalid(installer.register_byob_path(id, &sdk.join("README.txt"), true));
        assert!(matches!(
            installer.register_byob_path(id, &sdk, false),
            Err(InstallerError::LicenseNotAccepted)
        ));
        assert!(matches!(
            installer.register_byob_path("watermark-lama", &sdk, true),
            Err(InstallerError::NotByob)
        ));
        assert!(!installer.status(id).unwrap().installed);

        let status = installer.register_byob_path(id, &sdk, true).unwrap();
        assert!(status.installed && status.byob && status.venv_path.is_none());
        assert_eq!(
            status.byob_path.unwrap(),
            simplified(sdk.canonicalize().unwrap())
        );
        assert_eq!(status.license, "NVIDIA proprietary SDK license");
        installer.uninstall(id).unwrap();
        assert!(!installer.status(id).unwrap().installed);
        assert!(sdk.join("README.txt").is_file());
        assert!(matches!(
            installer.uninstall(id),
            Err(InstallerError::NotInstalled)
        ));
    }

    #[tokio::test]
    async fn install_status_resolve_and_uninstall_with_mock_uv() {
        let fixture = fixture(true);
        let installer = &fixture.installer;
        let id = "watermark-lama";
        let before = installer.status(id).unwrap();
        assert!(!before.installed && before.disk_bytes == 0 && before.venv_path.is_none());
        assert!(matches!(
            installer.resolve_engine_command(id),
            Err(InstallerError::NotInstalled)
        ));

        let mut phases = Vec::new();
        let status = installer
            .install(id, true, |progress| phases.push(progress.phase))
            .await
            .unwrap();
        assert_eq!(
            phases,
            [
                InstallPhase::PreparingUv,
                InstallPhase::CreatingEnvironment,
                InstallPhase::InstallingPackages,
                InstallPhase::Finalizing
            ]
        );
        let directory = fixture.data_root().join("envs").join(id);
        assert!(status.installed && !status.non_commercial && !status.byob);
        assert_eq!(status.license, "Apache-2.0");
        assert_eq!(
            status.venv_path.as_deref(),
            Some(directory.join(".venv").as_path())
        );
        assert!(status.disk_bytes >= 4096, "{}", status.disk_bytes);

        let marker: serde_json::Value =
            serde_json::from_slice(&fs::read(directory.join(MARKER_FILE)).unwrap()).unwrap();
        assert_eq!(marker["schema_version"], 2);
        assert_eq!(
            marker["environment_fingerprint"].as_str().unwrap().len(),
            64
        );
        assert_eq!(marker["engine_id"], id);
        assert_eq!(marker["version"], "1.2.3");
        assert_eq!(marker["accepted_license"], true);
        assert_eq!(marker["python_relative"], relative_python());
        assert!(marker["installed_at_unix_secs"].as_u64().unwrap() > 0);

        let calls = fixture.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0]["args"][0], "venv");
        assert_eq!(calls[1]["args"][0], "sync");
        let sync_args: Vec<&str> = calls[1]["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|arg| arg.as_str().unwrap())
            .collect();
        assert!(sync_args.contains(&"--frozen"));
        assert!(sync_args
            .windows(2)
            .any(|pair| pair == ["--index", "https://download.pytorch.org/whl/cu128"]));
        for call in &calls {
            assert_eq!(
                Path::new(call["cache"].as_str().unwrap()),
                fixture.data_root().join("uv-cache")
            );
        }
        assert_eq!(
            Path::new(calls[1]["project_env"].as_str().unwrap()),
            directory.join(".venv")
        );

        let command = installer.resolve_engine_command(id).unwrap();
        assert_eq!(command.program, venv_python(&directory.join(".venv")));
        assert_eq!(
            command.args,
            [fixture
                .engines_root()
                .join(id)
                .join("entrypoint.py")
                .into_os_string()]
        );
        assert!(matches!(
            installer.install(id, true, |_| {}).await,
            Err(InstallerError::AlreadyInstalled)
        ));

        installer.uninstall(id).unwrap();
        assert!(!directory.exists());
        let after = installer.status(id).unwrap();
        assert!(!after.installed && after.disk_bytes == 0);
        assert!(matches!(
            installer.resolve_engine_command(id),
            Err(InstallerError::NotInstalled)
        ));
        assert!(matches!(
            installer.uninstall(id),
            Err(InstallerError::NotInstalled)
        ));
    }

    #[tokio::test]
    async fn install_without_lock_file_uses_pyproject_and_pytorch_index() {
        let fixture = fixture(false);
        fixture
            .installer
            .install("watermark-lama", true, |_| {})
            .await
            .unwrap();
        let calls = fixture.calls();
        let args: Vec<&str> = calls[1]["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|arg| arg.as_str().unwrap())
            .collect();
        assert_eq!(&args[..2], ["pip", "install"]);
        assert!(args.iter().any(|arg| arg.ends_with("pyproject.toml")));
        assert!(args.windows(2).any(|pair| pair
            == [
                "--extra-index-url",
                "https://download.pytorch.org/whl/cu128"
            ]));
    }

    #[tokio::test]
    async fn failed_install_rolls_back_and_a_stale_partial_directory_is_replaced() {
        let fixture = fixture(true);
        let installer = &fixture.installer;
        let id = "watermark-lama";
        let directory = fixture.data_root().join("envs").join(id);
        fs::write(fixture.fake_dir().join("fail"), "sync").unwrap();
        let error = installer.install(id, true, |_| {}).await.unwrap_err();
        assert!(
            matches!(&error, InstallerError::UvFailed { step: "sync", code: Some(3), stderr_tail } if stderr_tail.contains("synthetic")),
            "{error:?}"
        );
        assert!(!directory.exists());
        assert!(!installer.status(id).unwrap().installed);

        fs::remove_file(fixture.fake_dir().join("fail")).unwrap();
        fs::create_dir_all(directory.join(".venv")).unwrap();
        fs::write(directory.join("stale.bin"), b"partial").unwrap();
        installer.install(id, true, |_| {}).await.unwrap();
        assert!(!directory.join("stale.bin").exists());
        assert!(installer.status(id).unwrap().installed);
    }

    #[tokio::test]
    async fn uninstall_refuses_links_and_leaves_their_targets_intact() {
        let fixture = fixture(true);
        let installer = &fixture.installer;
        let id = "watermark-lama";
        let envs = fixture.data_root().join("envs");
        fs::create_dir_all(&envs).unwrap();
        let outside = fixture.root.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep.txt"), b"keep").unwrap();
        make_directory_link(&envs.join(id), &outside);

        assert!(matches!(
            installer.uninstall(id),
            Err(InstallerError::PathEscape)
        ));
        assert!(matches!(
            installer.status(id),
            Err(InstallerError::PathEscape)
        ));
        assert!(matches!(
            installer.resolve_engine_command(id),
            Err(InstallerError::PathEscape)
        ));
        assert!(matches!(
            installer.install(id, true, |_| {}).await,
            Err(InstallerError::PathEscape)
        ));
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"keep");
        assert!(fixture.calls().is_empty());
    }

    #[tokio::test]
    async fn minor_1_linked_envs_root_refuses_lock_file_creation() {
        let fixture = fixture(true);
        let installer = &fixture.installer;
        let data_root = fixture.data_root();
        fs::create_dir_all(&data_root).unwrap();
        let outside = fixture.root.path().join("outside-envs");
        fs::create_dir(&outside).unwrap();
        make_directory_link(&data_root.join("envs"), &outside);

        assert!(matches!(
            installer.install("watermark-lama", true, |_| {}).await,
            Err(InstallerError::PathEscape)
        ));
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    }

    #[test]
    fn audit_major_tspan_rejects_corrupt_default_and_checks_valid_digest() {
        let dir = tempfile::tempdir().unwrap();
        let id = "upscale-tspan";
        let root = dir.path().join("models").join(id);
        fs::create_dir_all(&root).unwrap();
        let data = [0u8; 4096];
        fs::write(root.join("tspan_2x.pth"), data).unwrap();
        let status = local_weights_status(dir.path(), id);
        assert!(!status.weights_ready);
        assert!(status.weights_note.contains("checksum"));
        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../../../engines/sdk/upscale_weights.json"))
                .unwrap();
        assert_eq!(
            manifest[id]["tspan_2x.pth"],
            "0b20caeea7af5507ec3bdc63ff5a141a28506279d2cfec909c417ecb308d3f93"
        );
        let digest = sha256_hex(&data);
        assert!(
            check_weight_set(&root, &[("tspan_2x.pth", Some(&digest))], "TSPAN 2x").weights_ready
        );
    }

    #[test]
    fn flash_weights_require_complete_verified_set() {
        let dir = tempfile::tempdir().unwrap();
        let id = "upscale-flashvsr-plus";
        let root = dir.path().join("models").join(id);
        fs::create_dir_all(root.join("turbo")).unwrap();
        fs::write(root.join("turbo/dit.safetensors"), b"data").unwrap();
        let partial = local_weights_status(dir.path(), id);
        assert!(!partial.weights_ready && partial.weights_note.contains("missing"));
        let mut manifest: serde_json::Value =
            serde_json::from_str(include_str!("../../../engines/sdk/upscale_weights.json"))
                .unwrap();
        let data = vec![1; 2048];
        let files = manifest["flash-turbo"].as_object_mut().unwrap();
        assert_eq!(files.len(), 4);
        for (name, hash) in files {
            fs::write(root.join(name), &data).unwrap();
            *hash = sha256_hex(&data).into();
        }
        assert!(!local_weights_status(dir.path(), id).weights_ready);
        let status = upscale_status(&root, &["flash-turbo"], &manifest);
        assert!(status.weights_ready);
        assert_eq!(status.weights_bytes, 8192);
    }

    struct MockArchive {
        root: PathBuf,
        calls: AtomicUsize,
    }
    #[async_trait]
    impl sources::SourceProvider for MockArchive {
        async fn fetch(&self, _: &str, rev: &str) -> Result<Vec<u8>, InstallerError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(fs::read(self.root.join(format!("{rev}.zip")))?)
        }
    }

    #[tokio::test]
    async fn original_archives() {
        let Some(dir) = std::env::var_os("HINOMO_TEST_ARCHIVES") else {
            return;
        };
        let root = PathBuf::from(dir);
        assert!(propainter_weights(&root).weights_ready);
        let mut fixture = fixture(false);
        let installer = &mut fixture.installer;
        let provider = Arc::new(MockArchive {
            root,
            calls: AtomicUsize::new(0),
        });
        installer.source_provider = provider.clone();
        let custom = fixture.root.path().join("custom");
        fs::create_dir(&custom).unwrap();
        installer
            .save_paths(
                "upscale-seedvr2-3b",
                EnginePaths {
                    custom_root: Some(custom.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
        for (id, rev, name) in [
            ("watermark-propainterx", sources::PRO_REV, "propainterx"),
            ("upscale-seedvr2-3b", sources::SEED_REV, "seedvr2"),
            ("upscale-seedvr2-7b", sources::SEED_REV, "seedvr2"),
        ] {
            let adapter = installer.engines_root.join(id);
            fs::create_dir(&adapter).unwrap();
            for file in ["pyproject.toml", "entrypoint.py"] {
                fs::copy(
                    installer.engines_root.join("watermark-lama").join(file),
                    adapter.join(file),
                )
                .unwrap();
            }
            assert!(matches!(
                installer.install(id, false, |_| {}).await,
                Err(InstallerError::LicenseNotAccepted)
            ));
            installer.install(id, true, |_| {}).await.unwrap();
            let view = installer.path_view(id).unwrap().unwrap();
            let base = if name == "seedvr2" {
                custom.as_path()
            } else {
                installer.data_dir()
            };
            assert_eq!(
                view.source_dir.unwrap(),
                base.join("sources").join(name).join(rev)
            );
            let marker = installer
                .load_marker(&installer.envs_root().join(id), id)
                .unwrap();
            assert_eq!(marker.pinned_rev.as_deref(), Some(rev));
            assert_eq!(marker.active_source_rev.as_deref(), Some(rev));
            assert_eq!(marker.verification_status, "verified");
            let cmd = installer.resolve_engine_command(id).unwrap();
            sources::verify_launch(&cmd).unwrap();
            if name == "propainterx" {
                assert_eq!(cmd.env[OsStr::new("HINOMO_PROPAINTERX_ACCEPTED")], "1");
                assert_eq!(provider.calls.load(Ordering::SeqCst), 1);
            }
        }
        assert_eq!(provider.calls.load(Ordering::SeqCst), 2);
        let id = "upscale-seedvr2-3b";
        let external = fixture.root.path().join("connected");
        fs::create_dir(&external).unwrap();
        fs::write(external.join("inference_cli.py"), "fixture").unwrap();
        installer
            .save_paths(
                id,
                EnginePaths {
                    external_source_dir: Some(external),
                    ..Default::default()
                },
            )
            .unwrap();
        installer.resolve_engine_command(id).unwrap();
        let marker = installer
            .load_marker(&installer.envs_root().join(id), id)
            .unwrap();
        assert_eq!(
            marker.previous_source_rev.as_deref(),
            Some(sources::SEED_REV)
        );
        assert_eq!(marker.active_source_rev, None);
        assert_eq!(marker.verification_status, "unverified");
    }

    #[tokio::test]
    async fn legacy_venv_and_external_checkout_survive_source_setup() {
        let f = fixture(false);
        let id = "watermark-propainterx";
        let installer = &f.installer;
        assert!(matches!(
            installer.install(id, false, |_| {}).await,
            Err(InstallerError::LicenseNotAccepted)
        ));
        assert!(!installer.data_dir().join("sources").exists());
        let external = f.root.path().join("external");
        fs::create_dir(&external).unwrap();
        fs::write(external.join("inference_propainter.py"), "trusted").unwrap();
        installer
            .save_paths(
                id,
                EnginePaths {
                    external_source_dir: Some(external.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
        let local = installer.engines_root.join(id);
        fs::create_dir_all(&local).unwrap();
        fs::copy(
            installer.engines_root.join("watermark-lama/pyproject.toml"),
            local.join("pyproject.toml"),
        )
        .unwrap();
        fs::write(local.join("entrypoint.py"), "").unwrap();
        let env = installer.envs_root().join(id);
        let python = venv_python(&env.join(VENV_DIR));
        fs::create_dir_all(python.parent().unwrap()).unwrap();
        fs::write(&python, b"existing").unwrap();
        let marker = env.join(MARKER_FILE);
        write_json_atomically(
            &marker,
            &serde_json::json!({
                "engine_id":id,"version":"1","installed_at_unix_secs":1,
                "python_relative":"python","python_absolute":python,"accepted_license":true
            }),
        )
        .unwrap();
        assert!(installer.status(id).unwrap().installed);
        assert_eq!(
            installer.load_marker(&env, id).unwrap().verification_status,
            "unknown"
        );
        if std::env::var_os("HINOMO_PROPAINTERX_DIR").is_some() {
            return;
        }
        installer.install(id, true, |_| {}).await.unwrap();
        let updated = installer.load_marker(&env, id).unwrap();
        assert_eq!(updated.schema_version, 2);
        assert_eq!(updated.source_origin, "external");
        assert_eq!(updated.verification_status, "unverified");
        assert_eq!(fs::read(&python).unwrap(), b"existing");
        installer.uninstall(id).unwrap();
        assert!(external.join("inference_propainter.py").exists());
        fs::rename(&external, f.root.path().join("detached")).unwrap();
        let view = installer.path_view(id).unwrap().unwrap();
        assert!(view.error.is_some());
        assert_eq!(view.settings.external_source_dir, Some(external));
    }

    #[tokio::test]
    async fn overlap_rejected_on_save_and_launch() {
        let f = fixture(false);
        let installer = &f.installer;
        let id = "upscale-seedvr2-3b";
        let data = installer.data_dir();
        let model = data.join("models/upscale-seedvr2-7b");
        fs::create_dir_all(model.join("checkout")).unwrap();
        let weight = model.join("user.safetensors");
        fs::write(&weight, b"original-user-weight").unwrap();
        for path in [model.clone(), model.join("checkout"), data.join("models")] {
            fs::write(path.join("inference_cli.py"), "").unwrap();
            let selection = EnginePaths {
                external_source_dir: Some(path),
                ..Default::default()
            };
            let err = installer.save_paths(id, selection.clone()).unwrap_err();
            assert!(err.to_string().contains("overlap"));
            fs::create_dir_all(data.join("state")).unwrap();
            write_json_atomically(
                &data.join("state/engine-paths.json"),
                &serde_json::json!({"seedvr2":selection}),
            )
            .unwrap();
            let mut cmd = EngineCommand {
                env: Default::default(),
                program: "python".into(),
                args: vec![],
            };
            assert!(installer
                .source_env(id, &mut cmd)
                .unwrap_err()
                .to_string()
                .contains("overlap"));
            assert!(installer
                .prepare_source(
                    id,
                    &mut Reporter::new(CancellationToken::new(), Path::new("test"), |_| {})
                )
                .await
                .unwrap_err()
                .to_string()
                .contains("overlap"));
            assert_eq!(fs::read(&weight).unwrap(), b"original-user-weight");
        }
        let external = data.join("external");
        fs::create_dir_all(external.join("models")).unwrap();
        fs::write(external.join("inference_cli.py"), "").unwrap();
        installer
            .save_paths(
                id,
                EnginePaths {
                    external_source_dir: Some(external.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
        let bad = EnginePaths {
            custom_model_dir: Some(external.join("models")),
            ..Default::default()
        };
        assert!(installer
            .save_paths("watermark-propainterx", bad)
            .unwrap_err()
            .to_string()
            .contains("overlap"));
    }

    #[tokio::test]
    async fn diffueraser_requires_reinstall_when_pipeline_dependencies_change() {
        let f = fixture(false);
        let installer = &f.installer;
        let id = "watermark-diffueraser";
        let source = installer.engines_root.join(id);
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("entrypoint.py"), "").unwrap();
        let manifest = source.join("pyproject.toml");
        let current = include_str!("../../../engines/watermark-diffueraser/pyproject.toml");
        fs::write(
            &manifest,
            "[project]\nname = 'fixture'\nversion = '0.1.0'\ndependencies = ['diffusers==0.29.2']\n",
        )
        .unwrap();
        assert!(installer.install(id, true, |_| {}).await.unwrap().installed);
        fs::write(&manifest, current).unwrap();
        assert!(!installer.status(id).unwrap().installed);
        assert!(matches!(
            installer.resolve_engine_command(id),
            Err(InstallerError::NotInstalled)
        ));
        assert!(installer.install(id, true, |_| {}).await.unwrap().installed);
        assert!(installer.resolve_engine_command(id).is_ok());
    }

    #[test]
    fn diffueraser_ready_only_for_safetensors_without_code() {
        let root = tempfile::tempdir().unwrap();
        let id = "watermark-diffueraser";
        let dir = root.path().join("models").join(id);
        fs::create_dir_all(dir.join("unet")).unwrap();
        fs::write(dir.join("model_index.json"), "{}").unwrap();
        fs::write(dir.join("model.bin"), vec![0; 2048]).unwrap();
        assert!(!local_weights_status(root.path(), id).weights_ready);
        fs::write(dir.join("unet/model.safetensors"), vec![0; 2048]).unwrap();
        assert!(local_weights_status(root.path(), id).weights_ready);
        fs::write(dir.join("unet/pipeline.PY"), "").unwrap();
        assert!(!local_weights_status(root.path(), id).weights_ready);
    }

    #[tokio::test]
    async fn legacy_source_matches_install_view_and_can_return_to_default() {
        if std::env::var_os("HINOMO_PROPAINTERX_DIR").is_some() {
            return;
        }
        let f = fixture(false);
        let installer = &f.installer;
        let id = "watermark-propainterx";
        let legacy = installer.engines_root.join(id).join("ProPainterX");
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("inference_propainter.py"), "").unwrap();
        let view = installer.path_view(id).unwrap().unwrap();
        assert_eq!(view.source_origin, "external");
        assert_eq!(view.source_dir.as_deref(), Some(legacy.as_path()));
        assert_eq!(
            installer
                .prepare_source(
                    id,
                    &mut Reporter::new(CancellationToken::new(), Path::new("test"), |_| {})
                )
                .await
                .unwrap()
                .unwrap()
                .source_dir,
            view.source_dir
        );
        installer.save_paths(id, EnginePaths::default()).unwrap();
        assert!(installer.path_view(id).unwrap().unwrap().source_missing);
        assert!(legacy.is_dir());
    }

    #[test]
    fn seed_sources_share_a_root_but_not_custom_models() {
        let f = fixture(false);
        let installer = &f.installer;
        let id = "upscale-seedvr2-3b";
        let other = "upscale-seedvr2-7b";
        let data = installer.data_dir();
        let models = data.join("own-models");
        fs::create_dir(&models).unwrap();
        installer
            .save_paths(
                id,
                EnginePaths {
                    custom_root: Some(data.into()),
                    custom_model_dir: Some(models.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(installer.saved_model(id).unwrap(), Some(models));
        assert_eq!(installer.saved_model(other).unwrap(), None);
        assert_eq!(
            installer
                .path_view(other)
                .unwrap()
                .unwrap()
                .settings
                .custom_root
                .as_deref(),
            Some(data)
        );
    }

    #[test]
    fn source_junction_is_rejected() {
        let f = fixture(false);
        let data = f.root.path().join("portable");
        fs::create_dir(&data).unwrap();
        make_directory_link(&data.join("sources"), f.root.path());
        let mut installer = f.installer;
        installer.data_root = data.join("engines-env");
        let view = installer.path_view("upscale-seedvr2-7b").unwrap().unwrap();
        assert!(view.error.is_some());
        assert!(matches!(
            sources::state_file(&data.join("sources"), "x"),
            Err(InstallerError::PathEscape)
        ));
        assert!(view.default_source_dir.unwrap().starts_with(&data));
    }

    #[test]
    fn propainter_checkout_requires_all_three_weights() {
        let dir = tempfile::tempdir().unwrap();
        let weights = dir.path().join("weights");
        fs::create_dir_all(&weights).unwrap();
        for name in [
            "ProPainter.pth",
            "raft-things.pth",
            "recurrent_flow_completion.pth",
        ] {
            assert!(!propainter_weights(dir.path()).weights_ready);
            fs::write(weights.join(name), vec![1; 2048]).unwrap();
        }
        let status = propainter_weights(dir.path());
        assert!(!status.weights_ready);
        assert!(status.weights_note.contains("invalid checksum"));
        assert_eq!(status.weights_path, Some(weights));
    }

    #[tokio::test]
    async fn resolve_requires_an_entrypoint_in_catalog_and_on_disk() {
        let fixture = fixture(true);
        let installer = &fixture.installer;
        assert!(matches!(
            installer.resolve_engine_command("mosaic-lada-basicvsrpp"),
            Err(InstallerError::EntrypointMissing)
        ));
        installer
            .install("watermark-lama", true, |_| {})
            .await
            .unwrap();
        fs::remove_file(fixture.engines_root().join("watermark-lama/entrypoint.py")).unwrap();
        assert!(matches!(
            installer.resolve_engine_command("watermark-lama"),
            Err(InstallerError::EntrypointMissing)
        ));
    }

    #[tokio::test]
    async fn ensure_uv_prefers_path_then_downloads_once_and_cleans_failed_downloads() {
        let root = tempfile::tempdir().unwrap();
        let catalog = || EngineCatalog::builtin().unwrap();
        let on_path = MockUv::new(Some(root.path().join("path-uv")));
        let installer = EngineInstaller::new(
            root.path().join("a"),
            root.path(),
            catalog(),
            on_path.clone(),
        );
        assert_eq!(
            installer.ensure_uv().await.unwrap(),
            root.path().join("path-uv")
        );
        assert_eq!(on_path.downloads.load(Ordering::SeqCst), 0);

        let provider = MockUv::new(None);
        let data = root.path().join("b");
        let installer = EngineInstaller::new(&data, root.path(), catalog(), provider.clone());
        let expected = data.join("bin").join(uv_binary_name());
        assert_eq!(installer.ensure_uv().await.unwrap(), expected);
        assert_eq!(installer.ensure_uv().await.unwrap(), expected);
        assert_eq!(provider.downloads.load(Ordering::SeqCst), 1);
        assert_eq!(fs::read_dir(data.join("bin")).unwrap().count(), 1);

        let failing = Arc::new(MockUv {
            on_path: None,
            downloads: AtomicUsize::new(0),
            fail_download: true,
        });
        let data = root.path().join("c");
        let installer = EngineInstaller::new(&data, root.path(), catalog(), failing);
        assert!(matches!(
            installer.ensure_uv().await,
            Err(InstallerError::Download(_))
        ));
        assert_eq!(fs::read_dir(data.join("bin")).unwrap().count(), 0);
    }

    #[test]
    fn uv_asset_names_cover_supported_platforms_only() {
        assert_eq!(
            uv_asset_name("windows", "x86_64").unwrap(),
            "uv-x86_64-pc-windows-msvc.zip"
        );
        assert_eq!(
            uv_asset_name("linux", "aarch64").unwrap(),
            "uv-aarch64-unknown-linux-gnu.tar.gz"
        );
        assert_eq!(
            uv_asset_name("macos", "aarch64").unwrap(),
            "uv-aarch64-apple-darwin.tar.gz"
        );
        assert!(matches!(
            uv_asset_name("freebsd", "x86_64"),
            Err(InstallerError::UnsupportedPlatform)
        ));
    }

    #[test]
    fn checksum_parsing_and_hashing() {
        let digest = sha256_hex(b"abc");
        assert_eq!(
            digest,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            parse_sha256(&format!("{} *uv-x.zip\n", digest.to_uppercase())),
            Some(digest)
        );
        assert_eq!(parse_sha256("not-a-checksum"), None);
        assert_eq!(parse_sha256(""), None);
    }

    #[test]
    fn kukkiri_cuda_runtime_dll_copies_and_verifies_sha256() {
        assert!(is_kukkiri_engine("mosaic-kukkiri-kiyo-v4"));
        assert!(is_kukkiri_engine("mosaic-kukkiri-kiyo-ltx-v12"));
        assert!(!is_kukkiri_engine("mosaic-lada-basicvsrpp"));

        let root = tempfile::tempdir().unwrap();
        let venv = root.path().join(".venv");
        let src_dir = venv
            .join("Lib")
            .join("site-packages")
            .join("nvidia")
            .join("cuda_runtime")
            .join("bin");
        let dst_dir = venv
            .join("Lib")
            .join("site-packages")
            .join("PyNvVideoCodec");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();
        let payload = b"synthetic-cudart64_12-dll-payload-for-sha256-check";
        fs::write(src_dir.join("cudart64_12.dll"), payload).unwrap();

        assert!(apply_kukkiri_windows_cuda_runtime_dll(&venv).unwrap());
        let copied = fs::read(dst_dir.join("cudart64_12.dll")).unwrap();
        assert_eq!(sha256_hex(&copied), sha256_hex(payload));
        assert_eq!(copied, payload);
    }

    #[test]
    fn kukkiri_cuda_runtime_dll_skips_without_pynvvideocodec_and_errors_without_source() {
        let root = tempfile::tempdir().unwrap();
        let venv = root.path().join(".venv");
        fs::create_dir_all(venv.join("Lib").join("site-packages")).unwrap();

        // No PyNvVideoCodec directory: skips cleanly.
        assert!(!apply_kukkiri_windows_cuda_runtime_dll(&venv).unwrap());

        // PyNvVideoCodec present but nvidia/cuda_runtime/bin/cudart64_12.dll missing: error.
        fs::create_dir_all(
            venv.join("Lib")
                .join("site-packages")
                .join("PyNvVideoCodec"),
        )
        .unwrap();
        assert!(matches!(
            apply_kukkiri_windows_cuda_runtime_dll(&venv),
            Err(InstallerError::PostInstallFailed(_))
        ));

        // Source directory present but DLL file missing: error.
        fs::create_dir_all(
            venv.join("Lib")
                .join("site-packages")
                .join("nvidia")
                .join("cuda_runtime")
                .join("bin"),
        )
        .unwrap();
        assert!(matches!(
            apply_kukkiri_windows_cuda_runtime_dll(&venv),
            Err(InstallerError::PostInstallFailed(_))
        ));
    }

    #[test]
    fn kukkiri_cuda_runtime_dll_rejects_links_and_path_escape() {
        let root = tempfile::tempdir().unwrap();
        let outside = root.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("cudart64_12.dll"), b"outside-dll").unwrap();

        // 1) PyNvVideoCodec is a junction/symlink pointing outside the venv.
        let venv1 = root.path().join("venv1");
        let src1 = venv1
            .join("Lib")
            .join("site-packages")
            .join("nvidia")
            .join("cuda_runtime")
            .join("bin");
        fs::create_dir_all(&src1).unwrap();
        fs::write(src1.join("cudart64_12.dll"), b"inside-dll").unwrap();
        make_directory_link(
            &venv1
                .join("Lib")
                .join("site-packages")
                .join("PyNvVideoCodec"),
            &outside,
        );
        assert!(matches!(
            apply_kukkiri_windows_cuda_runtime_dll(&venv1),
            Err(InstallerError::PathEscape)
        ));
        assert_eq!(
            fs::read(outside.join("cudart64_12.dll")).unwrap(),
            b"outside-dll"
        );

        // 2) nvidia/cuda_runtime/bin is a junction/symlink pointing outside the venv.
        let venv2 = root.path().join("venv2");
        let site2 = venv2.join("Lib").join("site-packages");
        fs::create_dir_all(site2.join("PyNvVideoCodec")).unwrap();
        fs::create_dir_all(site2.join("nvidia").join("cuda_runtime")).unwrap();
        make_directory_link(
            &site2.join("nvidia").join("cuda_runtime").join("bin"),
            &outside,
        );
        assert!(matches!(
            apply_kukkiri_windows_cuda_runtime_dll(&venv2),
            Err(InstallerError::PathEscape)
        ));
        assert!(!site2
            .join("PyNvVideoCodec")
            .join("cudart64_12.dll")
            .exists());
    }

    #[tokio::test]
    async fn kukkiri_install_runs_windows_cuda_dll_post_install_hook() {
        let root = tempfile::tempdir().unwrap();
        let engine_dir = root.path().join("engines").join("mosaic-kukkiri-kiyo-v4");
        fs::create_dir_all(&engine_dir).unwrap();
        fs::write(
            engine_dir.join("pyproject.toml"),
            "[project]\nname = \"hinomo-mosaic-kukkiri-kiyo-v4\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        fs::write(engine_dir.join("entrypoint.py"), "").unwrap();

        let fake_dir = root.path().join("fake-uv");
        fs::create_dir_all(&fake_dir).unwrap();
        let fake_script = r#"
import os, sys
from pathlib import Path
args = sys.argv[1:]
exe = "Scripts/python.exe" if os.name == "nt" else "bin/python"
if args[0] == "venv":
    venv = Path(args[-1])
    (venv / exe).parent.mkdir(parents=True)
    (venv / exe).write_bytes(b"fake-python")
else:
    venv = Path(os.environ["UV_PROJECT_ENVIRONMENT"])
    src = venv / "Lib" / "site-packages" / "nvidia" / "cuda_runtime" / "bin"
    dst = venv / "Lib" / "site-packages" / "PyNvVideoCodec"
    src.mkdir(parents=True, exist_ok=True)
    dst.mkdir(parents=True, exist_ok=True)
    (src / "cudart64_12.dll").write_bytes(b"kukkiri-cudart-12")
"#;
        fs::write(fake_dir.join("uv_fake.py"), fake_script).unwrap();
        let python = std::env::var("HINOMO_PYTHON").unwrap_or_else(|_| "python".into());
        let uv = if cfg!(windows) {
            let wrapper = fake_dir.join("uv.cmd");
            fs::write(
                &wrapper,
                format!(
                    "@echo off\r\n\"{python}\" \"{}\" %*\r\n",
                    fake_dir.join("uv_fake.py").display()
                ),
            )
            .unwrap();
            wrapper
        } else {
            let wrapper = fake_dir.join("uv");
            fs::write(
                &wrapper,
                format!(
                    "#!/bin/sh\nexec \"{python}\" \"{}\" \"$@\"\n",
                    fake_dir.join("uv_fake.py").display()
                ),
            )
            .unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
            }
            wrapper
        };

        let installer = EngineInstaller::new(
            root.path().join("data"),
            root.path().join("engines"),
            EngineCatalog::builtin().unwrap(),
            MockUv::new(Some(uv)),
        );
        let status = installer
            .install("mosaic-kukkiri-kiyo-v4", true, |_| {})
            .await
            .unwrap();
        assert!(status.installed);
        if cfg!(windows) {
            let copied = status
                .venv_path
                .unwrap()
                .join("Lib")
                .join("site-packages")
                .join("PyNvVideoCodec")
                .join("cudart64_12.dll");
            assert_eq!(fs::read(copied).unwrap(), b"kukkiri-cudart-12");
        }
    }

    #[tokio::test]
    async fn install_parses_hinomo_extra_indexes_and_runs_two_step_no_deps_pip_install() {
        let fixture = fixture(false);
        let engine_dir = fixture.engines_root().join("mosaic-kukkiri-kiyo-v4");
        fs::create_dir_all(&engine_dir).unwrap();
        let pyproject = engine_dir.join("pyproject.toml");
        fs::write(
            &pyproject,
            r#"[project]
name = "hinomo-mosaic-kukkiri-kiyo-v4"
version = "0.1.0"

[tool.hinomo]
extra_index_urls = ["https://pypi.nvidia.com", "https://download.pytorch.org/whl/cu130"]
no_deps_packages = [
    "torch-tensorrt==2.14.0+cu130",
    "kukkiri @ https://github.com/treehog2/kukkiri/archive/refs/heads/main.zip",
]
"#,
        )
        .unwrap();
        fs::write(engine_dir.join("entrypoint.py"), "").unwrap();

        let parsed = parse_hinomo_install_options(&pyproject).unwrap();
        assert_eq!(
            parsed.extra_index_urls,
            vec![
                "https://pypi.nvidia.com".to_owned(),
                "https://download.pytorch.org/whl/cu130".to_owned()
            ]
        );
        assert_eq!(parsed.no_deps_packages.len(), 2);

        fixture
            .installer
            .install("mosaic-kukkiri-kiyo-v4", true, |_| {})
            .await
            .unwrap();
        let calls = fixture.calls();
        assert_eq!(calls.len(), 3, "{calls:?}");

        let step1: Vec<&str> = calls[1]["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(&step1[..2], ["pip", "install"]);
        assert!(step1.windows(2).any(|p| p
            == [
                "--extra-index-url",
                "https://download.pytorch.org/whl/cu130"
            ]));
        assert!(step1
            .windows(2)
            .any(|p| p == ["--extra-index-url", "https://pypi.nvidia.com"]));
        assert_eq!(
            step1
                .windows(2)
                .filter(|p| p
                    == &[
                        "--extra-index-url",
                        "https://download.pytorch.org/whl/cu130"
                    ])
                .count(),
            1,
            "duplicate extra-index-url should be deduplicated"
        );
        assert!(step1
            .windows(2)
            .any(|p| p == ["--index-strategy", "unsafe-best-match"]));

        let step2: Vec<&str> = calls[2]["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(&step2[..2], ["pip", "install"]);
        assert!(step2.contains(&"--no-deps"));
        assert!(step2
            .windows(2)
            .any(|p| p == ["--extra-index-url", "https://pypi.nvidia.com"]));
        assert!(step2
            .windows(2)
            .any(|p| p == ["--index-strategy", "unsafe-best-match"]));
        assert!(step2.contains(&"torch-tensorrt==2.14.0+cu130"));
        assert!(step2.contains(
            &"kukkiri @ https://github.com/treehog2/kukkiri/archive/refs/heads/main.zip"
        ));

        // Missing [tool.hinomo] returns empty defaults cleanly.
        let empty = parse_hinomo_install_options(
            &fixture
                .engines_root()
                .join("watermark-lama")
                .join("pyproject.toml"),
        )
        .unwrap();
        assert!(empty.extra_index_urls.is_empty());
        assert!(empty.no_deps_packages.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn bundled_hip_info_is_scoped_to_managed_rocm_and_respects_visibility() {
        let data = tempfile::tempdir().unwrap();
        let engine = data.path().join(r"engines-env\envs\example.rocm-gfx1201");
        let python = venv_python(&engine.join(VENV_DIR));
        let helper = python.with_file_name("hipInfo.exe");
        fs::create_dir_all(python.parent().unwrap()).unwrap();
        fs::write(&helper, []).unwrap();
        let mut cmd = EngineCommand {
            program: python,
            args: vec![],
            env: Default::default(),
        };
        cmd.env.insert("HINOMO_DATA_DIR".into(), data.path().into());
        cmd.env
            .insert("HINOMO_COMPUTE_BACKEND".into(), "rocm".into());
        assert_eq!(engine_hip_info(&cmd), None);
        fs::write(engine.join(MARKER_FILE), []).unwrap();
        let visibility = [
            "HIP_VISIBLE_DEVICES",
            "ROCR_VISIBLE_DEVICES",
            "CUDA_VISIBLE_DEVICES",
        ];
        if visibility.iter().all(|k| std::env::var_os(k).is_none()) {
            assert_eq!(engine_hip_info(&cmd), Some(helper));
        }
        for key in visibility {
            cmd.env.insert(key.into(), "0".into());
            assert_eq!(engine_hip_info(&cmd), None);
            cmd.env.remove(OsStr::new(key));
        }
        cmd.env
            .insert("HINOMO_COMPUTE_BACKEND".into(), "cuda".into());
        assert_eq!(engine_hip_info(&cmd), None);
        cmd.env
            .insert("HINOMO_COMPUTE_BACKEND".into(), "rocm".into());
        cmd.env.insert(
            "HINOMO_DATA_DIR".into(),
            data.path().join("elsewhere").into(),
        );
        assert_eq!(engine_hip_info(&cmd), None);
    }

    #[tokio::test]
    async fn rocm_and_cuda_environments_coexist_without_reusing_each_others_wheels() {
        let fixture = fixture(true);
        let id = "watermark-lama";
        let cuda = fixture.installer;
        let original = cuda.install(id, true, |_| {}).await.unwrap();
        let amd = cuda.with_compute_backend(ComputeBackend::Rocm {
            gfx_arch: "gfx1030".into(),
            index_url: DEFAULT_ROCM_STABLE_INDEX.into(),
        });
        assert!(!amd.status(id).unwrap().installed);
        assert!(matches!(
            amd.resolve_engine_folder(id, EngineFolderKind::Runtime),
            Err(InstallerError::NotInstalled)
        ));
        assert!(matches!(
            amd.resolve_engine_command(id),
            Err(InstallerError::NotInstalled)
        ));
        let rocm = amd.install(id, true, |_| {}).await.unwrap();
        assert_ne!(original.venv_path, rocm.venv_path);
        let opened = amd
            .resolve_engine_folder(id, EngineFolderKind::Runtime)
            .unwrap();
        assert_eq!(
            opened.join(VENV_DIR).canonicalize().unwrap(),
            rocm.venv_path.as_ref().unwrap().canonicalize().unwrap()
        );
        assert_eq!(
            amd.resolve_engine_command(id).unwrap().program,
            venv_python(rocm.venv_path.as_ref().unwrap())
        );
        amd.uninstall(id).unwrap();
        let cuda = amd.with_compute_backend(ComputeBackend::Cuda);
        assert!(cuda.status(id).unwrap().installed);
        assert_eq!(cuda.status(id).unwrap().venv_path, original.venv_path);
    }

    #[tokio::test]
    async fn rocm_provisioning_bypasses_lock_rewrites_torch_and_strips_nvidia_deps() {
        let fixture = fixture(true);
        fs::write(
            fixture
                .engines_root()
                .join("watermark-lama")
                .join("pyproject.toml"),
            r#"
[project]
name = "hinomo-watermark-lama-test"
version = "0.2.0"
dependencies = [
    "torch==2.7.1",
    "torchvision==0.22.1",
    "simple-lama-inpainting==0.1.0",
    "nvidia-cuda-runtime-cu12",
    "PyNvVideoCodec>=2.0",
    "tensorrt-cu13>=11.3",
    "triton-windows; sys_platform == 'win32'",
]
[tool.hinomo]
no_deps_packages = [
    "torch-tensorrt==2.14.0+cu130",
    "torchaudio==2.11.0+cu130",
    "psutil",
]
"#,
        )
        .unwrap();
        let installer = fixture
            .installer
            .with_compute_backend(ComputeBackend::Rocm {
                gfx_arch: "gfx1030".into(),
                index_url: DEFAULT_ROCM_STABLE_INDEX.into(),
            });
        let status = installer
            .install("watermark-lama", true, |_| {})
            .await
            .unwrap();
        assert!(status.installed);

        let log_text =
            fs::read_to_string(fixture.root.path().join("fake-uv").join("calls.log")).unwrap();
        let calls: Vec<serde_json::Value> = log_text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let all_args: Vec<Vec<String>> = calls
            .iter()
            .map(|c| {
                c["args"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap().to_owned())
                    .collect()
            })
            .collect();

        assert!(!all_args
            .iter()
            .any(|a| a.first().map(String::as_str) == Some("sync")));
        let torch_call = all_args
            .iter()
            .find(|a| a.iter().any(|s| s == "--index"))
            .expect("expected ROCm torch install call");
        assert!(torch_call
            .windows(2)
            .any(|p| p == ["--index", "https://stable.repo.amd.com/rocm/whl-next/"]));
        assert!(torch_call.iter().any(|s| s == "--prerelease=disallow"));
        assert!(!all_args.iter().flatten().any(|s| s == "--prerelease=allow"));
        assert!(torch_call
            .iter()
            .any(|s| s == &format!("torch[device-gfx1030]=={ROCM_TORCH_VERSION}")));
        assert!(torch_call
            .iter()
            .any(|s| s == &format!("torchvision[device-gfx1030]=={ROCM_TORCHVISION_VERSION}")));

        let rocm_nodeps_call = all_args
            .iter()
            .find(|a| a.iter().any(|s| s == "--no-deps") && a.iter().any(|s| s == "--index"))
            .expect("expected ROCm torch --no-deps install call");
        assert!(rocm_nodeps_call
            .windows(2)
            .any(|p| p == ["--index", DEFAULT_ROCM_STABLE_INDEX]));
        assert!(rocm_nodeps_call
            .iter()
            .any(|s| s == &format!("torchaudio=={ROCM_TORCHAUDIO_VERSION}")));

        let nodeps_call = all_args
            .iter()
            .find(|a| a.iter().any(|s| s == "--no-deps") && !a.iter().any(|s| s == "--index"))
            .expect("expected filtered --no-deps call");
        assert!(nodeps_call.iter().any(|s| s == "psutil"));
        assert!(!nodeps_call.iter().any(|s| s.contains("tensorrt")));
        assert!(!nodeps_call.iter().any(|s| s.contains("torchaudio")));

        let (torch_only, other) = split_rocm_dependencies(
            &[
                "torch==2.7.1".into(),
                "nvidia-cuda-runtime-cu12".into(),
                "numpy>=2.0".into(),
            ],
            "GFX1030:sramecc+",
        );
        assert_eq!(
            torch_only,
            vec![format!("torch[device-gfx1030]=={ROCM_TORCH_VERSION}")]
        );
        assert_eq!(other, vec!["numpy>=2.0"]);
    }

    #[tokio::test]
    async fn rocm_kukkiri_ltx_provisioning_installs_rocm_torchaudio_nodeps() {
        let fixture = fixture(true);
        let engine_dir = fixture.engines_root().join("mosaic-kukkiri-kiyo-ltx-v12");
        fs::create_dir_all(&engine_dir).unwrap();
        fs::write(
            engine_dir.join("pyproject.toml"),
            include_str!("../../../engines/mosaic-kukkiri-kiyo-ltx-v12/pyproject.toml"),
        )
        .unwrap();
        let installer = fixture
            .installer
            .with_compute_backend(ComputeBackend::Rocm {
                gfx_arch: "gfx1030".into(),
                index_url: DEFAULT_ROCM_STABLE_INDEX.into(),
            });
        let status = installer
            .install("mosaic-kukkiri-kiyo-ltx-v12", true, |_| {})
            .await
            .unwrap();
        assert!(status.installed);

        let log_text =
            fs::read_to_string(fixture.root.path().join("fake-uv").join("calls.log")).unwrap();
        let all_args: Vec<Vec<String>> = log_text
            .lines()
            .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
            .map(|c| {
                c["args"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap().to_owned())
                    .collect()
            })
            .collect();

        let rocm_nodeps = all_args
            .iter()
            .find(|a| a.iter().any(|s| s == "--no-deps") && a.iter().any(|s| s == "--index"))
            .expect("expected ROCm torchaudio --no-deps call");
        assert!(rocm_nodeps
            .windows(2)
            .any(|p| p == ["--index", DEFAULT_ROCM_STABLE_INDEX]));
        assert!(rocm_nodeps
            .iter()
            .any(|s| s == &format!("torchaudio=={ROCM_TORCHAUDIO_VERSION}")));

        let plain_nodeps = all_args
            .iter()
            .find(|a| a.iter().any(|s| s == "--no-deps") && !a.iter().any(|s| s == "--index"))
            .expect("expected plain --no-deps call");
        for expected in ["dllist", "psutil", "cloudpickle"] {
            assert!(plain_nodeps.iter().any(|s| s == expected), "{expected}");
        }
        for pkg in ["ltx-core @", "ltx-pipelines @", "kukkiri @"] {
            assert!(
                plain_nodeps.iter().any(|s| s.starts_with(pkg)),
                "missing {pkg}"
            );
        }
        let id = "mosaic-kukkiri-kiyo-ltx-v12";
        let revision = crate::updates::pinned(id).unwrap();
        let archive =
            format!("kukkiri @ https://github.com/kjm0202/kukkiri/archive/{revision}.zip");
        assert!(plain_nodeps.contains(&archive));
        assert!(
            include_str!("../../../engines/mosaic-kukkiri-kiyo-v4/pyproject.toml")
                .contains(&archive)
        );

        let directory = installer.engine_dir(installer.entry(id).unwrap());
        let mut marker = installer.load_marker(&directory, id).unwrap();
        marker.active_source_rev = Some("0".repeat(40));
        write_json_atomically(&directory.join(MARKER_FILE), &marker).unwrap();
        assert!(!installer.status(id).unwrap().installed);
        assert!(matches!(
            installer.resolve_engine_command(id),
            Err(InstallerError::NotInstalled)
        ));
        assert!(!all_args
            .iter()
            .flatten()
            .any(|s| s.contains("torch-tensorrt")
                || s.contains("PyNvVideoCodec")
                || s.contains("triton-windows")));
    }
}
