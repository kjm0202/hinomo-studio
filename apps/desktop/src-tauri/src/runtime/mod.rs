mod dto;
mod engines;
mod intermediates;
mod jobs;
mod media;
mod playback;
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
use hinomo_media::MediaTools;
use hinomo_runtime::catalog::{ComputeBackend, EngineCatalog};
use hinomo_runtime::ffmpeg::{
    detect_with_tools, install_managed_ffmpeg, FfmpegInstallProgress, FfmpegStatus,
};
use hinomo_runtime::installer::{EngineInstaller, GithubUvProvider, UvProvider};
use hinomo_runtime::keyring::{MemorySecretStore, SecretStore};
use hinomo_runtime::persistence::SqliteStore;
use hinomo_runtime::pipeline::WATERMARK_LAMA_ENGINE_ID;
use hinomo_runtime::scheduler::{NoCompletionHook, Scheduler};
use hinomo_runtime::supervisor::{EngineCommand, GpuMonitor, Supervisor, SupervisorConfig};
use hinomo_runtime::translate::{
    OpenAiTransport, TranslateError, TranslationRequest, TranslationResponse, TranslationService,
    TranslationTransport,
};
pub use intermediates::HistoryEntry;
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
    catalog: EngineCatalog,
    installer: Arc<EngineInstaller>,
    sqlite: Arc<SqliteStore>,
    secrets: Arc<dyn SecretStore>,
    scheduler: Scheduler,
    gpu_monitor: Arc<dyn GpuMonitor>,
    ffmpeg_install_lock: Arc<tokio::sync::Mutex<()>>,
    jobs: Arc<Mutex<HashMap<String, ActiveJob>>>,
    playback: Mutex<Option<playback::Session>>,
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
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        let secrets: Arc<dyn SecretStore> = Arc::new(hinomo_runtime::keyring::OsSecretStore);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        let secrets: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::default());
        let transport: Arc<dyn TranslationTransport> = Arc::new(
            OpenAiTransport::new(secrets.clone(), Duration::from_secs(60))
                .map_err(|error| error.to_string())?,
        );
        #[cfg(target_os = "macos")]
        let gpu = hinomo_runtime::supervisor::apple::AppleSilicon::default();
        #[cfg(not(target_os = "macos"))]
        let gpu = hinomo_runtime::supervisor::NvidiaSmi::default();
        Self::new_with_services(
            data_dir,
            engines_dir,
            Arc::new(gpu),
            uv_provider,
            media_tools,
            None,
            secrets,
            transport,
        )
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
        let data_dir = std::path::absolute(data_dir).map_err(|error| error.to_string())?;
        fs::create_dir_all(&data_dir).map_err(|error| error.to_string())?;
        let catalog =
            EngineCatalog::for_backend(gpu_monitor.backend()).map_err(|error| error.to_string())?;
        let installer = Arc::new(EngineInstaller::new(
            data_dir.join("engines-env"),
            &engines_dir,
            catalog.clone(),
            uv_provider,
        ));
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
            catalog,
            operations: OperationRegistry::default(),
            installer,
            sqlite,
            secrets,
            scheduler,
            gpu_monitor,
            ffmpeg_install_lock: Arc::new(tokio::sync::Mutex::new(())),
            jobs: Arc::new(Mutex::new(HashMap::new())),
            playback: Mutex::default(),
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

    fn apple_mps(&self) -> bool {
        self.catalog.backend() == ComputeBackend::AppleMps
    }

    fn validate_video_tools(
        &self,
        codec: Option<hinomo_media::VideoCodec>,
        needs_h264: bool,
    ) -> Result<(), String> {
        if self.apple_mps() {
            let tools = self.current_media_tools();
            if !tools.has_valid_ffprobe() {
                return Err("FFprobe unavailable. Install FFmpeg and recheck in Settings.".into());
            }
            let codecs = tools.supported_codecs();
            // Both kukkiri adapters need the temporary H.264 pass even for HEVC exports.
            if needs_h264 && !codecs.contains(&hinomo_media::VideoCodec::H264) {
                return Err(
                    "kukkiri requires FFmpeg with H.264 VideoToolbox hardware encoding".into(),
                );
            }
            if let Some(codec) = codec.filter(|codec| !codecs.contains(codec)) {
                return Err(format!(
                    "{} hardware encoding is unavailable on this Mac",
                    codec.codec_name()
                ));
            }
            if codecs.is_empty() {
                return Err("No VideoToolbox hardware encoder available".into());
            }
            self.gpu_monitor
                .unified_memory_ready()
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn set_media_tools(&self, tools: MediaTools) {
        self.scheduler.set_media_tools(tools);
    }

    pub fn get_ffmpeg_status(&self) -> FfmpegStatus {
        let _guard = self.ffmpeg_install_lock.blocking_lock();
        let app_dir = env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf));
        let (status, tools) = detect_with_tools(app_dir.as_deref(), &self.data_dir, None);
        self.set_media_tools(tools.unwrap_or_default());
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
        // The Python weight manager rejects symlinks, including macOS /var and /tmp aliases.
        let data_dir = if self.apple_mps() {
            self.data_dir
                .canonicalize()
                .unwrap_or_else(|_| self.data_dir.clone())
        } else {
            self.data_dir.clone()
        };
        let mut vars =
            BTreeMap::from([(OsString::from("HINOMO_DATA_DIR"), data_dir.into_os_string())]);
        let tools = self.current_media_tools();
        if let Some(bin_dir) = tools.bin_dir() {
            let mut paths = vec![bin_dir.to_path_buf()];
            if let Some(dir) = tools
                .ffprobe_path()
                .parent()
                .filter(|dir| dir.is_absolute() && *dir != bin_dir)
            {
                paths.push(dir.to_owned());
            }
            if let Some(existing) = env::var_os("PATH") {
                paths.extend(env::split_paths(&existing));
            }
            if let Ok(joined) = env::join_paths(paths) {
                vars.insert(OsString::from("PATH"), joined);
            }
        }
        vars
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
