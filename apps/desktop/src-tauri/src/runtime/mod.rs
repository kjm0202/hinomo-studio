mod dto;
mod engines;
mod jobs;
mod media;
mod power;
mod specs;
mod subtitles;
use crate::operations::OperationRegistry;
pub use crate::operations::{EngineInstallProgressEvent, OperationSnapshot, PreviewProgressEvent};
use async_trait::async_trait;
pub use dto::{
    resolve_data_dir, resolve_engines_dir, ClipRangeInput, EngineCatalogItem, FrameResponse,
    HardwareTierResponse, JobProgressEvent, JobSummary, PreviewFramePairDto, PreviewSampleInput,
    PreviewSampleResponse, ProbeMediaResponse, RecoverablePrivateSession, SaveTermDictionaryInput,
    SaveTranslationProfileInput, SubmitJobInput, SubtitleJobInput, TermDictionaryView,
    TranslationProfileView, VideoStageInput,
};
use hinomo_media::{MediaTools, NvencCodec, VideoEncoderBackend};
use hinomo_runtime::catalog::EngineCatalog;
use hinomo_runtime::ffmpeg::{
    detect_ffmpeg_status, install_managed_ffmpeg, FfmpegInstallProgress, FfmpegStatus,
};
use hinomo_runtime::installer::{ComputeBackend, EngineInstaller, GithubUvProvider, UvProvider};
use hinomo_runtime::keyring::{MemorySecretStore, SecretStore};
use hinomo_runtime::persistence::SqliteStore;
use hinomo_runtime::pipeline::WATERMARK_LAMA_ENGINE_ID;
use hinomo_runtime::scheduler::{NoCompletionHook, Scheduler};
use hinomo_runtime::supervisor::{
    AutoGpuMonitor, EngineCommand, GpuDeviceInfo, GpuMonitor, Supervisor, SupervisorConfig,
};
use hinomo_runtime::translate::{
    OpenAiTransport, TranslateError, TranslationRequest, TranslationResponse, TranslationService,
    TranslationTransport,
};
use jobs::ActiveJob;
use power::PowerState;
pub use power::{
    PowerActionStatusResponse, PowerCountdownEvent, SchedulePowerActionInput,
    SystemResourcesResponse,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::{env, fs};
use uuid::Uuid;

struct DisabledTranslationTransport;

#[async_trait]
impl TranslationTransport for DisabledTranslationTransport {
    async fn complete(
        &self,
        _request: TranslationRequest<'_>,
    ) -> Result<TranslationResponse, TranslateError> {
        Err(TranslateError::Transport)
    }
}

pub struct AppRuntime {
    operations: OperationRegistry,
    data_dir: PathBuf,
    engines_dir: PathBuf,
    catalog: EngineCatalog,
    installer: Arc<EngineInstaller>,
    sqlite: Arc<SqliteStore>,
    secrets: Arc<dyn SecretStore>,
    scheduler: Scheduler,
    gpu_monitor: Arc<dyn GpuMonitor>,
    encoder_backend: VideoEncoderBackend,
    compute_backend: ComputeBackend,
    cached_gpu_info: Mutex<Option<GpuDeviceInfo>>,
    supported_codecs: Mutex<Option<Vec<NvencCodec>>>,
    ffmpeg_install_lock: Arc<tokio::sync::Mutex<()>>,
    jobs: Arc<Mutex<HashMap<String, ActiveJob>>>,
    profile_lock: Mutex<()>,
    used_approvals: Mutex<HashSet<Uuid>>,
    protected_work: Arc<AtomicU64>,
    power: Mutex<PowerState>,
    next_job_order: AtomicU64,
    engine_command_overrides: HashMap<String, EngineCommand>,
}

impl AppRuntime {
    pub fn initialize_default() -> Result<Self, String> {
        let data_dir = resolve_data_dir();
        let engines_dir = resolve_engines_dir();
        let app_dir = env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf));
        let media_tools = MediaTools::discover(app_dir.as_deref(), Some(&data_dir))
            .map(|(tools, _)| tools)
            .unwrap_or_default();
        let uv_provider: Arc<dyn UvProvider> =
            Arc::new(GithubUvProvider::new().map_err(|error| error.to_string())?);
        #[cfg(any(windows, target_os = "linux"))]
        let secrets: Arc<dyn SecretStore> = Arc::new(hinomo_runtime::keyring::OsSecretStore);
        #[cfg(not(any(windows, target_os = "linux")))]
        let secrets: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::default());
        let transport: Arc<dyn TranslationTransport> = Arc::new(
            OpenAiTransport::new(secrets.clone(), Duration::from_secs(60))
                .map_err(|error| error.to_string())?,
        );
        let gpu_monitor: Arc<dyn GpuMonitor> = Arc::new(AutoGpuMonitor::default());
        let initial_gpu_info = Self::probe_gpu_info_sync(gpu_monitor.clone());
        let compute_backend = ComputeBackend::from_device_info(initial_gpu_info.as_ref());
        let encoder_backend = media_tools.detect_encoder_backend();
        Self::new_with_backends(
            data_dir,
            engines_dir,
            gpu_monitor,
            uv_provider,
            media_tools,
            None,
            secrets,
            transport,
            initial_gpu_info,
            compute_backend,
            encoder_backend,
        )
    }

    fn probe_gpu_info_sync(monitor: Arc<dyn GpuMonitor>) -> Option<GpuDeviceInfo> {
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok()?
                .block_on(monitor.device_info())
        })
        .join()
        .ok()
        .flatten()
    }

    pub fn new(
        data_dir: PathBuf,
        engines_dir: PathBuf,
        gpu_monitor: Arc<dyn GpuMonitor>,
        uv_provider: Arc<dyn UvProvider>,
        media_tools: MediaTools,
        engine_command_override: Option<EngineCommand>,
    ) -> Result<Self, String> {
        Self::new_with_services(
            data_dir,
            engines_dir,
            gpu_monitor,
            uv_provider,
            media_tools,
            engine_command_override,
            Arc::new(MemorySecretStore::default()),
            Arc::new(DisabledTranslationTransport),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_services(
        data_dir: PathBuf,
        engines_dir: PathBuf,
        gpu_monitor: Arc<dyn GpuMonitor>,
        uv_provider: Arc<dyn UvProvider>,
        media_tools: MediaTools,
        engine_command_override: Option<EngineCommand>,
        secrets: Arc<dyn SecretStore>,
        translation_transport: Arc<dyn TranslationTransport>,
    ) -> Result<Self, String> {
        let compute_backend = ComputeBackend::from_device_info(None);
        let encoder_backend = media_tools.detect_encoder_backend();
        Self::new_with_backends(
            data_dir,
            engines_dir,
            gpu_monitor,
            uv_provider,
            media_tools,
            engine_command_override,
            secrets,
            translation_transport,
            None,
            compute_backend,
            encoder_backend,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new_with_backends(
        data_dir: PathBuf,
        engines_dir: PathBuf,
        gpu_monitor: Arc<dyn GpuMonitor>,
        uv_provider: Arc<dyn UvProvider>,
        media_tools: MediaTools,
        engine_command_override: Option<EngineCommand>,
        secrets: Arc<dyn SecretStore>,
        translation_transport: Arc<dyn TranslationTransport>,
        initial_gpu_info: Option<GpuDeviceInfo>,
        compute_backend: ComputeBackend,
        encoder_backend: VideoEncoderBackend,
    ) -> Result<Self, String> {
        let data_dir = std::path::absolute(data_dir).map_err(|error| error.to_string())?;
        fs::create_dir_all(&data_dir).map_err(|error| error.to_string())?;
        let catalog = EngineCatalog::builtin().map_err(|error| error.to_string())?;
        let installer_catalog = EngineCatalog::builtin().map_err(|error| error.to_string())?;
        let installer = Arc::new(
            EngineInstaller::new(
                data_dir.join("engines-env"),
                &engines_dir,
                installer_catalog,
                uv_provider,
            )
            .with_compute_backend(compute_backend.clone()),
        );
        let sqlite = Arc::new(
            SqliteStore::open(&data_dir.join("hinomo.sqlite"))
                .map_err(|error| error.to_string())?,
        );
        let work_root = data_dir.join("work");
        let private_root = data_dir.join("private");
        let supervisor = Supervisor::new(gpu_monitor.clone(), SupervisorConfig::default())
            .with_media_tools(media_tools);
        let translation = TranslationService::new(translation_transport, Duration::from_secs(30));
        let scheduler = Scheduler::new(
            supervisor,
            translation,
            sqlite.clone(),
            &work_root,
            &private_root,
            Arc::new(NoCompletionHook),
        )
        .map_err(|error| error.to_string())?;

        let mut engine_command_overrides = HashMap::new();
        if let Some(command) = engine_command_override {
            engine_command_overrides.insert(WATERMARK_LAMA_ENGINE_ID.to_owned(), command);
        }

        Ok(Self {
            data_dir,
            engines_dir,
            catalog,
            operations: OperationRegistry::default(),
            installer,
            sqlite,
            secrets,
            scheduler,
            gpu_monitor,
            encoder_backend,
            compute_backend,
            cached_gpu_info: Mutex::new(initial_gpu_info),
            supported_codecs: Mutex::new(None),
            ffmpeg_install_lock: Arc::new(tokio::sync::Mutex::new(())),
            jobs: Arc::new(Mutex::new(HashMap::new())),
            profile_lock: Mutex::new(()),
            used_approvals: Mutex::default(),
            protected_work: Arc::default(),
            power: Mutex::new(PowerState::Idle),
            next_job_order: AtomicU64::new(1),
            engine_command_overrides,
        })
    }

    pub fn with_engine_command_overrides(
        mut self,
        overrides: HashMap<String, EngineCommand>,
    ) -> Self {
        self.engine_command_overrides.extend(overrides);
        self
    }

    fn current_media_tools(&self) -> MediaTools {
        self.scheduler.media_tools()
    }

    pub fn set_media_tools(&self, tools: MediaTools) {
        self.scheduler.set_media_tools(tools);
    }

    pub fn get_ffmpeg_status(&self) -> FfmpegStatus {
        let _guard = self.ffmpeg_install_lock.blocking_lock();
        let app_dir = env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf));
        let status = detect_ffmpeg_status(app_dir.as_deref(), &self.data_dir, None);
        if status.available {
            if let (Some(ff), Some(fp)) = (&status.ffmpeg_path, &status.ffprobe_path) {
                self.set_media_tools(MediaTools::new(ff, fp));
            }
        }
        status
    }

    pub async fn install_ffmpeg<F>(&self, on_progress: F) -> Result<FfmpegStatus, String>
    where
        F: Fn(FfmpegInstallProgress) + Send + Sync + 'static,
    {
        let _work = self.begin_protected_work()?;
        let _guard = self.ffmpeg_install_lock.lock().await;
        let data_dir = self.data_dir.clone();
        let (tools, status) = install_managed_ffmpeg(&data_dir, on_progress).await?;
        self.set_media_tools(tools);
        Ok(status)
    }

    fn engine_env(&self) -> BTreeMap<OsString, OsString> {
        let mut vars = BTreeMap::from([
            (
                OsString::from("HINOMO_DATA_DIR"),
                self.data_dir.as_os_str().to_owned(),
            ),
            (
                OsString::from("HINOMO_COMPUTE_BACKEND"),
                OsString::from(self.compute_backend.label()),
            ),
        ]);
        if matches!(self.compute_backend, ComputeBackend::Rocm { .. })
            && [
                "HIP_VISIBLE_DEVICES",
                "ROCR_VISIBLE_DEVICES",
                "CUDA_VISIBLE_DEVICES",
            ]
            .iter()
            .all(|key| env::var_os(key).is_none())
        {
            if let Some(index) = self
                .cached_gpu_info
                .lock()
                .ok()
                .and_then(|g| g.as_ref().and_then(|info| info.hip_device_index))
            {
                vars.insert(
                    OsString::from("HIP_VISIBLE_DEVICES"),
                    OsString::from(index.to_string()),
                );
            }
        }
        if let Some(bin_dir) = self.current_media_tools().bin_dir() {
            let mut paths = vec![bin_dir.to_path_buf()];
            if let Some(existing) = env::var_os("PATH") {
                paths.extend(env::split_paths(&existing));
            }
            if let Ok(joined) = env::join_paths(paths) {
                vars.insert(OsString::from("PATH"), joined);
            }
        }
        vars
    }

    pub fn compute_backend(&self) -> &ComputeBackend {
        &self.compute_backend
    }

    pub fn encoder_backend(&self) -> VideoEncoderBackend {
        self.encoder_backend
    }

    pub fn gpu_device_info(&self) -> Option<GpuDeviceInfo> {
        self.cached_gpu_info
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }

    fn resolve_engine_command(&self, engine_id: &str) -> Result<EngineCommand, String> {
        let mut command = match self.engine_command_overrides.get(engine_id) {
            Some(command) => command.clone(),
            None => self
                .installer
                .resolve_engine_command(engine_id)
                .map_err(|error| error.to_string())?,
        };
        command.env.extend(self.engine_env());
        Ok(command)
    }

    fn resolve_lama_command(&self) -> Result<EngineCommand, String> {
        self.resolve_engine_command(WATERMARK_LAMA_ENGINE_ID)
    }

    pub(crate) fn data_dir(&self) -> &Path {
        &self.data_dir
    }
}

#[cfg(test)]
mod tests;
