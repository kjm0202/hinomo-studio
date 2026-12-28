use crate::{
    catalog::EngineCatalog,
    persistence::{MemoryStore, RecoveryReport, SqliteStore, StoreError, StoredStagePlan},
    pipeline::{
        extract_preview_pairs, PipelineError, PreviewSampleRequest, PreviewSampleResult,
        PreviewStagesRequest, VideoStageSpec, CHECKPOINT_PARAM,
    },
    privacy::{OutputContract, PrivateWorkspaces, RecoveryMeta, RecoverySession, RecoveryStage},
    supervisor::{
        ArtifactValidation, AttemptDisposition, AttemptReport, AttemptRequest, EngineCommand,
        Supervisor, ValidatedArtifact,
    },
    translate::{OwnedChunk, TranslationPlan, TranslationService},
};
use hinomo_core::{
    domain::{
        BatchConstraint, CheckpointMode, Job, OomBackoffDelta, OomBackoffPolicy, OomDecision,
        OomParameters, OutputArtifact, OutputArtifactKind, SourceMedia, Stage,
        SubtitleOutputOptions, SubtitleTrack, TermDictionary, TranslationLocation,
    },
    ipc::{EngineErrorCode, EventBody, IpcEvent, RunSpec},
    job::{JobBranch, JobState, JobStateMachine},
    translation::{
        build_dual_subtitle_track, format_srt, parse_stt_track_json, ResponseClassification,
        TranslationDecision,
    },
};
use hinomo_media::{ArtifactExpectation, MediaTools, NvencCodec, VideoEncoderBackend};
use serde_json::{Map, Value};
use std::{
    collections::{BTreeMap, HashSet},
    ffi::OsString,
    fs, io,
    num::{NonZeroU32, NonZeroUsize},
    path::{Component, Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use thiserror::Error;
use tokio::{
    sync::{broadcast, mpsc, Notify},
    task::{JoinHandle, JoinSet},
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum SchedulerError {
    #[error("invalid Job configuration")]
    InvalidJob,
    #[error("general and Private Mode workspaces must be disjoint")]
    OverlappingWorkspaces,
    #[error("Job cancelled")]
    Cancelled,
    #[error("Engine Stage failed")]
    StageFailed,
    #[error("GPU ownership could not be safely released")]
    GpuUnavailable,
    #[error("Job state transition rejected")]
    State,
    #[error("Job is not resumable")]
    NotResumable,
    #[error("Job is already active")]
    JobAlreadyActive,
    #[error("Job storage failed: {0}")]
    Store(#[from] StoreError),
    #[error("Job workspace I/O failed")]
    Io(#[from] io::Error),
    #[error("Job worker failed")]
    Worker,
}

#[derive(Clone)]
pub struct VideoStage {
    pub stage: Stage,
    pub stage_id: String,
    pub engine_id: String,
    pub command: EngineCommand,
    pub artifact_name: PathBuf,
    pub params: Map<String, Value>,
    pub backoff: OomBackoffPolicy,
    pub required_vram_mb: u64,
    pub validation: ArtifactValidation,
}

#[derive(Clone)]
pub struct SttStageSpec {
    pub stage_id: String,
    pub engine_id: String,
    pub command: EngineCommand,
    pub artifact_name: PathBuf,
    pub params: Map<String, Value>,
    pub required_vram_mb: u64,
}

#[derive(Debug, Clone)]
pub struct SubtitleTranslationConfig {
    pub target_language: String,
    pub dictionary: TermDictionary,
    pub chunk_lines: NonZeroUsize,
    pub overlap: usize,
    pub remote: Option<crate::translate::TranslationEndpoint>,
    pub local: Option<crate::translate::TranslationEndpoint>,
    pub local_required_vram_mb: u64,
    pub approval: Option<crate::translate::SessionApproval>,
    pub local_only: bool,
}

impl SubtitleTranslationConfig {
    pub fn into_plan(self, track: SubtitleTrack) -> TranslationPlan {
        TranslationPlan {
            track,
            target_language: self.target_language,
            dictionary: self.dictionary,
            chunk_lines: self.chunk_lines,
            overlap: self.overlap,
            remote: self.remote,
            local: self.local,
            local_required_vram_mb: self.local_required_vram_mb,
            approval: self.approval,
            local_only: self.local_only,
        }
    }
}

pub struct JobRequest {
    pub job: Job,
    pub stages: Vec<VideoStage>,
    pub translation: Option<TranslationPlan>,
    pub stt: Option<SttStageSpec>,
    pub stt_translation: Option<SubtitleTranslationConfig>,
    pub subtitle_output: Option<SubtitleOutputOptions>,
    pub priority: i32,
}

#[derive(Debug, Clone)]
pub struct FinalEncodeConfig {
    pub codec: NvencCodec,
    pub backend: VideoEncoderBackend,
    pub media_tools: MediaTools,
}

impl FinalEncodeConfig {
    pub fn new(codec: NvencCodec, media_tools: MediaTools) -> Self {
        let backend = media_tools.detect_encoder_backend();
        Self {
            codec,
            backend,
            media_tools,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct JobProgressUpdate {
    pub job_id: String,
    pub stage_id: String,
    pub phase: String,
    pub completed: u64,
    pub total: u64,
    pub message: Option<String>,
}

#[derive(Default)]
pub struct SubmitOptions {
    pub final_encode: Option<FinalEncodeConfig>,
    pub progress: Option<mpsc::UnboundedSender<JobProgressUpdate>>,
}

pub struct JobResult {
    pub job_id: String,
    pub state: JobState,
    pub outputs: Vec<OutputArtifact>,
    pub subtitle_track: Option<SubtitleTrack>,
    pub untranslated_count: usize,
    pub attempts: Vec<AttemptReport>,
    pub failure: Option<String>,
}

impl JobResult {
    pub fn untranslated_warning(&self) -> Option<usize> {
        (self.untranslated_count > 0).then_some(self.untranslated_count)
    }
    pub fn oom_backoffs(&self) -> impl Iterator<Item = &OomBackoffDelta> {
        self.attempts
            .iter()
            .filter_map(|attempt| attempt.oom_backoff.as_ref())
    }
}

pub trait CompletionHook: Send + Sync {
    fn completed(&self, job_id: &str);
}
pub struct NoCompletionHook;
impl CompletionHook for NoCompletionHook {
    fn completed(&self, _job_id: &str) {}
}

pub struct JobHandle {
    cancel: CancellationToken,
    worker: JoinHandle<Result<JobResult, SchedulerError>>,
}
impl JobHandle {
    pub fn cancel(&self) {
        self.cancel.cancel();
    }
    pub fn cancel_token(&self) -> CancellationToken {
        self.cancel.clone()
    }
    pub async fn wait(self) -> Result<JobResult, SchedulerError> {
        self.worker.await.map_err(|_| SchedulerError::Worker)?
    }
    pub fn is_finished(&self) -> bool {
        self.worker.is_finished()
    }
}

#[derive(Clone)]
pub struct Scheduler {
    inner: Arc<SchedulerInner>,
}
struct SchedulerInner {
    supervisor: Supervisor,
    translation: TranslationService,
    sqlite: Arc<SqliteStore>,
    memory: MemoryStore,
    work_root: PathBuf,
    private: PrivateWorkspaces,
    gpu: Arc<GpuGate>,
    hook: Arc<dyn CompletionHook>,
    recovery: RecoveryReport,
    catalog: EngineCatalog,
    active_jobs: Mutex<HashSet<String>>,
    _lock: fs::File,
}

struct ActiveJobGuard {
    inner: Arc<SchedulerInner>,
    job_id: String,
}

impl Drop for ActiveJobGuard {
    fn drop(&mut self) {
        if let Ok(mut active) = self.inner.active_jobs.lock() {
            active.remove(&self.job_id);
        }
    }
}

impl SchedulerInner {
    fn try_claim_job(self: &Arc<Self>, job_id: &str) -> Result<ActiveJobGuard, SchedulerError> {
        if job_id.is_empty() {
            return Err(SchedulerError::InvalidJob);
        }
        let mut active = self.active_jobs.lock().map_err(|_| SchedulerError::State)?;
        if !active.insert(job_id.to_owned()) {
            return Err(SchedulerError::JobAlreadyActive);
        }
        Ok(ActiveJobGuard {
            inner: self.clone(),
            job_id: job_id.to_owned(),
        })
    }
}

impl Scheduler {
    pub fn new(
        supervisor: Supervisor,
        translation: TranslationService,
        sqlite: Arc<SqliteStore>,
        work_root: &Path,
        private_root: &Path,
        hook: Arc<dyn CompletionHook>,
    ) -> Result<Self, SchedulerError> {
        fs::create_dir_all(work_root)?;
        let work_root = work_root.canonicalize()?;
        let mut private = PrivateWorkspaces::new(private_root)?;
        private.media_tools = supervisor.media_tools.clone();
        if workspace_roots_overlap(&work_root, private.root()) {
            return Err(SchedulerError::OverlappingWorkspaces);
        }
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(work_root.join(".scheduler-lock"))?;
        fs2::FileExt::try_lock_exclusive(&lock)?;
        private.cleanup_orphans()?;
        let recovery = sqlite.reconcile_workspaces(&work_root)?;
        let catalog = EngineCatalog::builtin().map_err(|_| SchedulerError::InvalidJob)?;
        Ok(Self {
            inner: Arc::new(SchedulerInner {
                supervisor,
                translation,
                sqlite,
                memory: MemoryStore::default(),
                work_root,
                private,
                gpu: Arc::new(GpuGate::default()),
                hook,
                recovery,
                catalog,
                active_jobs: Mutex::new(HashSet::new()),
                _lock: lock,
            }),
        })
    }

    pub fn pause(&self) {
        self.inner.gpu.set_paused(true);
    }
    /// After a local HTTP timeout, the caller confirms the provider has stopped inference.
    /// The next GPU operation must still pass its own VRAM check before execution.
    pub fn resume(&self) {
        self.inner.gpu.resume();
    }
    pub fn media_tools(&self) -> MediaTools {
        self.inner.supervisor.media_tools.get()
    }

    pub fn set_media_tools(&self, tools: MediaTools) {
        self.inner.supervisor.media_tools.set(tools);
    }

    pub fn private_workspaces(&self) -> PrivateWorkspaces {
        self.inner.private.clone()
    }

    pub fn private_jobs(&self) -> Result<usize, StoreError> {
        self.inner.memory.job_count()
    }

    pub fn startup_recovery(&self) -> &RecoveryReport {
        &self.inner.recovery
    }

    pub fn submit(&self, request: JobRequest) -> JobHandle {
        self.submit_with_options(request, SubmitOptions::default())
    }

    pub fn submit_with_options(&self, request: JobRequest, options: SubmitOptions) -> JobHandle {
        let claim = self.inner.try_claim_job(&request.job.id);
        match claim {
            Ok(guard) => self.submit_claimed(request, options, guard, None),
            Err(error) => {
                let cancel = CancellationToken::new();
                let worker = tokio::spawn(async move { Err(error) });
                JobHandle { cancel, worker }
            }
        }
    }

    pub fn submit_restored(
        &self,
        job_id: String,
        output_directory: &Path,
        session: RecoverySession,
        options: SubmitOptions,
    ) -> Result<JobHandle, SchedulerError> {
        let guard = self.inner.try_claim_job(&job_id)?;
        let checkpoint = session
            .inspect()?
            .checkpoint
            .ok_or(SchedulerError::NotResumable)?;
        let RecoveryStage::Restored(path) = checkpoint.stage else {
            return Err(SchedulerError::NotResumable);
        };
        let video = ValidatedArtifact::from_existing(session.path(), &path)?;
        let source = self.inner.validate_job_path(&checkpoint.source)?;
        let directory = self.inner.prepare_output_directory(output_directory)?;
        if checkpoint.blocked.is_some() {
            return Err(SchedulerError::NotResumable);
        }
        let contract = checkpoint.contract;
        let subtitles: SubtitleResult = if contract.has_subtitle_pipeline {
            let name = contract
                .completed_subtitles
                .ok_or(SchedulerError::NotResumable)?;
            let file =
                ValidatedArtifact::from_existing(session.path(), &session.path().join(name))?;
            let tracks: SubtitleResult = serde_json::from_reader(fs::File::open(file.path())?)
                .map_err(|_| SchedulerError::NotResumable)?;
            if tracks.track.is_none() {
                return Err(SchedulerError::NotResumable);
            }
            tracks
        } else {
            SubtitleResult::default()
        };
        let mut encode = options.final_encode.ok_or(SchedulerError::InvalidJob)?;
        encode.codec = contract.final_codec;
        let inner = self.inner.clone();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let worker = tokio::spawn(async move {
            let _guard = guard;
            let result = publish_encoded_outputs(
                &directory,
                session.path(),
                &video,
                &source,
                &subtitle_output_stem(&source, true),
                checkpoint.clip_range,
                checkpoint.has_audio,
                &encode,
                subtitles.original_track.as_ref(),
                subtitles.track.as_ref(),
                contract.subtitle_options.as_ref(),
                &token,
            )
            .await;
            let (state, outputs, failure) = match result {
                Ok(outputs) => {
                    session.discard()?;
                    inner.hook.completed(&job_id);
                    (JobState::Completed, outputs, None)
                }
                Err(SchedulerError::Cancelled) => {
                    session.discard()?;
                    (JobState::Cancelled, Vec::new(), None)
                }
                Err(e) => (JobState::Failed, Vec::new(), Some(e.to_string())),
            };
            Ok(JobResult {
                job_id,
                state,
                outputs,
                failure,
                subtitle_track: subtitles.track,
                untranslated_count: subtitles.untranslated,
                attempts: Vec::new(),
            })
        });
        Ok(JobHandle { cancel, worker })
    }

    pub fn submit_recovery(
        &self,
        request: JobRequest,
        options: SubmitOptions,
        session: RecoverySession,
    ) -> Result<JobHandle, SchedulerError> {
        if !request.job.private_mode.0
            || request.stages.len() != 1
            || request.stages[0].engine_id != crate::pipeline::MOSAIC_KUKKIRI_LTX_ENGINE_ID
        {
            return Err(SchedulerError::InvalidJob);
        }
        let guard = self.inner.try_claim_job(&request.job.id)?;
        Ok(self.submit_claimed(request, options, guard, Some(session)))
    }

    fn submit_claimed(
        &self,
        request: JobRequest,
        options: SubmitOptions,
        guard: ActiveJobGuard,
        recovery: Option<RecoverySession>,
    ) -> JobHandle {
        let cancel = CancellationToken::new();
        let inner = self.inner.clone();
        let token = cancel.clone();
        let worker = tokio::spawn(async move {
            let _active_guard = guard;
            let result = inner
                .run(request, options, token, recovery.as_ref())
                .await?;
            if matches!(result.state, JobState::Completed | JobState::Cancelled) {
                if let Some(session) = recovery {
                    session.discard()?;
                }
            }
            Ok(result)
        });
        JobHandle { cancel, worker }
    }

    pub fn resume_job(
        &self,
        job_id: &str,
        options: SubmitOptions,
    ) -> Result<JobHandle, SchedulerError> {
        self.resume_job_with_env(job_id, options, &BTreeMap::new())
    }

    pub fn resume_job_with_env(
        &self,
        job_id: &str,
        options: SubmitOptions,
        engine_env: &BTreeMap<OsString, OsString>,
    ) -> Result<JobHandle, SchedulerError> {
        let guard = self.inner.try_claim_job(job_id)?;
        let stored = self
            .inner
            .sqlite
            .load_resumable_job(job_id)
            .map_err(|_| SchedulerError::NotResumable)?;
        let stages = stored
            .stages
            .into_iter()
            .map(|stage| {
                let batch_constraint = if stage.backoff == "FourNPlusOne" {
                    BatchConstraint::FourNPlusOne
                } else {
                    BatchConstraint::Any
                };
                let backoff = OomBackoffPolicy {
                    batch_constraint,
                    min_tile_size: stage.min_tile_size.unwrap_or(1).max(1),
                    ..OomBackoffPolicy::for_engine(&stage.engine_id)
                };
                VideoStage {
                    stage: stage.stage,
                    stage_id: stage.stage_id,
                    engine_id: stage.engine_id,
                    command: EngineCommand {
                        env: engine_env.clone(),
                        program: stage.program,
                        args: stage.args,
                    },
                    artifact_name: stage.artifact_name,
                    params: stage.params,
                    backoff,
                    required_vram_mb: stage.required_vram_mb,
                    validation: stage.validation,
                }
            })
            .collect();
        let request = JobRequest {
            job: stored.job,
            stages,
            translation: None,
            stt: None,
            stt_translation: None,
            subtitle_output: None,
            priority: 0,
        };
        Ok(self.submit_claimed(request, options, guard, None))
    }

    pub async fn run_preview_sample(
        &self,
        media_tools: &MediaTools,
        request: PreviewSampleRequest,
        cancel: CancellationToken,
    ) -> Result<PreviewSampleResult, PipelineError> {
        self.run_preview_stages(
            media_tools,
            PreviewStagesRequest {
                hardware_tier: None,
                source_media: request.source_media,
                sample: request.sample,
                stages: vec![VideoStageSpec::watermark_lama(
                    request.engine_command,
                    request.params,
                )?],
                private_mode: request.private_mode,
                frame_samples: request.frame_samples,
            },
            cancel,
        )
        .await
    }

    pub async fn run_preview_stages(
        &self,
        media_tools: &MediaTools,
        request: PreviewStagesRequest,
        cancel: CancellationToken,
    ) -> Result<PreviewSampleResult, PipelineError> {
        hinomo_core::domain::StageOrder::new(request.stages.iter().map(|s| s.stage).collect())?;
        if request.stages.is_empty() || request.stages.iter().any(|s| !s.stage.is_video()) {
            return Err(PipelineError::InvalidStagePlan(
                "preview requires video stages",
            ));
        }
        let source_path = self
            .inner
            .validate_job_path(request.source_media.path())
            .map_err(|_| {
                PipelineError::Supervisor(crate::supervisor::SupervisorError::InvalidRequest)
            })?;
        let mut after_path = source_path.clone();
        let range = request.sample.range();
        let mut lease =
            self.inner
                .gpu
                .acquire(false, 0, &cancel)
                .await
                .map_err(|error| match error {
                    SchedulerError::Cancelled => PipelineError::Cancelled,
                    SchedulerError::GpuUnavailable => PipelineError::GpuUnavailable,
                    _ => PipelineError::Supervisor(
                        crate::supervisor::SupervisorError::InvalidRequest,
                    ),
                })?;

        let mut workspace = self.inner.private.create()?;
        let preview_id = format!("preview-{}", Uuid::new_v4());
        for (index, stage) in request.stages.into_iter().enumerate() {
            let required_vram_mb = self
                .inner
                .catalog
                .gpu_requirement(&stage.engine_id, Some(stage.stage), stage.required_vram_mb)
                .map_err(|_| PipelineError::InvalidStagePlan("invalid preview engine"))?;
            let params = crate::pipeline::resolve_video_params(
                &self.inner.catalog,
                &stage.engine_id,
                request.hardware_tier,
                &stage.params,
            )?;
            let attempt = AttemptRequest {
                command: stage.engine_command,
                job_id: preview_id.clone(),
                stage_id: format!("preview-{index}"),
                spec: RunSpec {
                    engine_id: stage.engine_id,
                    attempt: NonZeroU32::MIN,
                    source_media: SourceMedia::new(&after_path)?,
                    output_path: PathBuf::from(format!("preview-{index}.mkv")),
                    clip_range: (index == 0).then_some(range),
                    private_mode: request.private_mode,
                    params,
                },
                work_root: workspace.path().to_path_buf(),
                required_vram_mb: if lease.recovering {
                    required_vram_mb.max(1)
                } else {
                    required_vram_mb
                },
                validation: ArtifactValidation::Media(ArtifactExpectation {
                    video_codec: Some("ffv1".into()),
                    ..Default::default()
                }),
            };

            let raw_report = self.inner.supervisor.execute(attempt, cancel.clone()).await;
            let report = match self.inner.accept_preview_attempt(raw_report) {
                Ok(report) => report,
                Err(error) => {
                    let _ = workspace.cleanup();
                    return Err(error);
                }
            };
            if report.available_before_mb.is_some() {
                lease.confirm_recovered();
            }

            let artifact = match report.disposition {
                AttemptDisposition::Completed(artifact) => artifact,
                AttemptDisposition::Cancelled => {
                    workspace.cleanup()?;
                    return Err(PipelineError::Cancelled);
                }
                AttemptDisposition::Failed { code, message } => {
                    workspace.cleanup()?;
                    return Err(PipelineError::EngineFailed {
                        code: format!("{code:?}"),
                        message,
                    });
                }
            };

            after_path = artifact.path().to_path_buf();
        }
        drop(lease);
        let tools = media_tools.clone();
        let frame_count = request.frame_samples.clamp(1, 5);
        let extracted = tokio::task::spawn_blocking(move || {
            extract_preview_pairs(&tools, &source_path, &after_path, range, frame_count)
        })
        .await
        .map_err(|_| PipelineError::TaskJoin)?;
        workspace.cleanup()?;
        extracted
    }
}

pub(crate) fn workspace_roots_overlap(general: &Path, private: &Path) -> bool {
    #[cfg(windows)]
    {
        // Windows paths can refer to the same directory with different casing.
        let general = PathBuf::from(general.to_string_lossy().to_lowercase());
        let private = PathBuf::from(private.to_string_lossy().to_lowercase());
        general.starts_with(&private) || private.starts_with(&general)
    }
    #[cfg(not(windows))]
    {
        general.starts_with(private) || private.starts_with(general)
    }
}

fn canonicalize_if_present(path: &Path) -> io::Result<Option<PathBuf>> {
    match path.canonicalize() {
        Ok(path) => Ok(Some(path)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => match fs::symlink_metadata(path) {
            Err(metadata_error) if metadata_error.kind() == io::ErrorKind::NotFound => Ok(None),
            _ => Err(error),
        },
        Err(error) => Err(error),
    }
}

pub(crate) fn normalize_job_path(path: &Path) -> io::Result<PathBuf> {
    let mut prefix = std::path::absolute(path)?;
    let mut missing: Vec<OsString> = Vec::new();
    let mut resolved = loop {
        if let Some(existing) = canonicalize_if_present(&prefix)? {
            break existing;
        }
        match prefix.components().next_back() {
            Some(Component::Normal(name)) => missing.push(name.to_os_string()),
            Some(Component::ParentDir) => missing.push("..".into()),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "unresolvable path",
                ))
            }
        }
        if !prefix.pop() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unresolvable path",
            ));
        }
    };
    for component in missing.into_iter().rev() {
        if component == ".." {
            resolved.pop();
        } else {
            resolved.push(component);
        }
        if let Some(existing) = canonicalize_if_present(&resolved)? {
            resolved = existing;
        }
    }
    Ok(resolved)
}

struct VideoResult {
    artifact: Option<ValidatedArtifact>,
    attempts: Vec<AttemptReport>,
    failure: Option<SchedulerError>,
}
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct SubtitleResult {
    original_track: Option<SubtitleTrack>,
    track: Option<SubtitleTrack>,
    untranslated: usize,
}
type Machine = Arc<Mutex<JobStateMachine>>;

struct LocalBranch<'a> {
    machine: &'a Machine,
    cancel: &'a CancellationToken,
    video_finished: &'a Arc<AtomicBool>,
}

impl SchedulerInner {
    fn accept_preview_attempt(
        &self,
        raw_report: Result<AttemptReport, crate::supervisor::SupervisorError>,
    ) -> Result<AttemptReport, PipelineError> {
        match self.gpu.accept_attempt(raw_report) {
            Ok(report) => Ok(report),
            Err(SchedulerError::GpuUnavailable) => Err(PipelineError::GpuUnavailable),
            Err(_) => Err(PipelineError::EngineFailed {
                code: "ENGINE_CRASH".into(),
                message: "preview Engine execution failed".into(),
            }),
        }
    }

    fn validate_job_path(&self, path: &Path) -> Result<PathBuf, SchedulerError> {
        let path = normalize_job_path(path).map_err(|_| SchedulerError::InvalidJob)?;
        if workspace_roots_overlap(&path, &self.work_root)
            || workspace_roots_overlap(&path, self.private.root())
        {
            return Err(SchedulerError::InvalidJob);
        }
        Ok(path)
    }

    fn prepare_output_directory(&self, path: &Path) -> Result<PathBuf, SchedulerError> {
        let directory = self.validate_job_path(path)?;
        fs::create_dir_all(&directory)?;
        self.validate_job_path(&directory)
    }

    async fn run(
        self: Arc<Self>,
        mut request: JobRequest,
        options: SubmitOptions,
        user_cancel: CancellationToken,
        recovery: Option<&RecoverySession>,
    ) -> Result<JobResult, SchedulerError> {
        let source = request.job.source_media.path();
        let source_path = self.validate_job_path(source)?;
        let output_directory = self.validate_job_path(&request.job.output_directory)?;
        for stage in &mut request.stages {
            stage.required_vram_mb = self
                .catalog
                .gpu_requirement(&stage.engine_id, Some(stage.stage), stage.required_vram_mb)
                .map_err(|_| SchedulerError::InvalidJob)?;
            let defaults = self
                .catalog
                .get(&stage.engine_id)
                .map(|entry| serde_json::to_value(&entry.default_params))
                .transpose()
                .map_err(|_| SchedulerError::InvalidJob)?;
            let empty = Map::new();
            let defaults = defaults
                .as_ref()
                .and_then(Value::as_object)
                .unwrap_or(&empty);
            stage.params = crate::pipeline::resolve_video_params(
                &self.catalog,
                &stage.engine_id,
                None,
                &stage.params,
            )
            .map_err(|_| SchedulerError::InvalidJob)?;
            stage.params.remove("backoff");
            stage.backoff = stage
                .backoff
                .with_engine_floor(&stage.engine_id)
                .with_effective_constraint(defaults)
                .with_effective_constraint(&stage.params);
        }
        if let Some(stt) = &mut request.stt {
            if stt.stage_id.trim().is_empty() {
                return Err(SchedulerError::InvalidJob);
            }
            let has_json_ext = stt
                .artifact_name
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
            if !has_json_ext {
                return Err(SchedulerError::InvalidJob);
            }
            stt.required_vram_mb = self
                .catalog
                .gpu_requirement(
                    &stt.engine_id,
                    Some(Stage::SpeechRecognition),
                    stt.required_vram_mb,
                )
                .map_err(|_| SchedulerError::InvalidJob)?;
            let defaults = self
                .catalog
                .get(&stt.engine_id)
                .map(|entry| serde_json::to_value(&entry.default_params))
                .transpose()
                .map_err(|_| SchedulerError::InvalidJob)?;
            let empty = Map::new();
            let defaults = defaults
                .as_ref()
                .and_then(Value::as_object)
                .unwrap_or(&empty);
            stt.params = OomBackoffPolicy::effective_params(defaults, &stt.params);
        }
        if request.stt.is_some() && request.translation.is_some() {
            return Err(SchedulerError::InvalidJob);
        }
        if request.stt_translation.is_some() && request.stt.is_none() {
            return Err(SchedulerError::InvalidJob);
        }
        let job = &request.job;
        if job.id.is_empty()
            || request
                .stages
                .iter()
                .map(|stage| stage.stage)
                .collect::<Vec<_>>()
                != job.stage_order.stages()
            || request.stages.iter().any(|stage| stage.stage_id.is_empty())
        {
            return Err(SchedulerError::InvalidJob);
        }
        let distinct: std::collections::HashSet<_> =
            request.stages.iter().map(|stage| &stage.stage_id).collect();
        if distinct.len() != request.stages.len() {
            return Err(SchedulerError::InvalidJob);
        }
        let subtitles_enabled = request.translation.is_some()
            || request.stt.is_some()
            || request.stt_translation.is_some();
        let mut state = JobStateMachine::new(!request.stages.is_empty(), subtitles_enabled)
            .map_err(|_| SchedulerError::InvalidJob)?;
        state.start().map_err(|_| SchedulerError::State)?;
        let machine = Arc::new(Mutex::new(state));
        let mut private_workspace = if job.private_mode.0 {
            Some(self.private.create()?)
        } else {
            None
        };
        let mut recovery_meta = if let Some(private) = private_workspace.as_ref().filter(|_| {
            request
                .stages
                .iter()
                .any(|stage| stage.engine_id == crate::pipeline::MOSAIC_KUKKIRI_LTX_ENGINE_ID)
        }) {
            let contract = OutputContract {
                final_codec: options
                    .final_encode
                    .as_ref()
                    .map(|c| c.codec)
                    .ok_or(SchedulerError::InvalidJob)?,
                stage_order: job.stage_order.stages().to_vec(),
                expected_stage_count: request.stages.len()
                    + usize::from(request.stt.is_some())
                    + usize::from(
                        request.translation.is_some() || request.stt_translation.is_some(),
                    ),
                has_subtitle_pipeline: subtitles_enabled,
                subtitle_options: request.subtitle_output.clone(),
                ..Default::default()
            };
            let meta = RecoveryMeta::capture(
                &self.supervisor.media_tools.get(),
                &source_path,
                job.clip_range,
                contract,
            )?;
            if let Some(session) = recovery {
                session.prepare_parts(&meta)?;
            } else {
                meta.save(private.path())?;
            }
            Some(meta)
        } else {
            None
        };
        let workspace = if let Some(private) = &private_workspace {
            self.memory.begin(&job.id)?;
            private.path().to_path_buf()
        } else {
            let proposed = self.work_root.join(Uuid::new_v4().to_string());
            fs::create_dir(&proposed)?;
            let stored_plan: Vec<StoredStagePlan> = request
                .stages
                .iter()
                .map(|stage| StoredStagePlan {
                    stage: stage.stage,
                    stage_id: stage.stage_id.clone(),
                    engine_id: stage.engine_id.clone(),
                    program: stage.command.program.clone(),
                    args: stage.command.args.clone(),
                    artifact_name: stage.artifact_name.clone(),
                    params: stage.params.clone(),
                    validation: stage.validation.clone(),
                    backoff: format!("{:?}", stage.backoff.batch_constraint),
                    min_tile_size: (stage.backoff.min_tile_size > 1)
                        .then_some(stage.backoff.min_tile_size),
                    required_vram_mb: stage.required_vram_mb,
                })
                .collect();
            let plan =
                serde_json::to_string(&stored_plan).map_err(|_| SchedulerError::InvalidJob)?;
            let sqlite = self.sqlite.clone();
            let registered_job = job.clone();
            let proposed_workspace = proposed.clone();
            let final_codec = options
                .final_encode
                .as_ref()
                .map(|cfg| cfg.codec.codec_name().to_owned());
            let has_subtitle_pipeline = request.stt.is_some()
                || request.translation.is_some()
                || request.stt_translation.is_some()
                || request.subtitle_output.is_some();
            let registration = tokio::task::spawn_blocking(move || {
                sqlite.begin_with_plan_codec_and_subtitle(
                    &registered_job,
                    &proposed_workspace,
                    &plan,
                    final_codec.as_deref(),
                    has_subtitle_pipeline,
                )
            })
            .await
            .map_err(|_| SchedulerError::Worker)?;
            let workspace = match registration {
                Ok(path) => path,
                Err(error) => {
                    let _ = fs::remove_dir(&proposed);
                    return Err(error.into());
                }
            };
            if workspace != proposed {
                fs::remove_dir(&proposed)?;
            }
            let workspace = workspace.canonicalize()?;
            if !workspace.starts_with(&self.work_root) || workspace == self.work_root {
                return Err(SchedulerError::InvalidJob);
            }
            workspace
        };
        let work_cancel = user_cancel.child_token();
        let video_finished = Arc::new(AtomicBool::new(request.stages.is_empty()));
        let progress_tx = options.progress.clone();
        let mut all_attempts = Vec::new();
        let mut stt_failure: Option<SchedulerError> = None;
        let mut active_translation = request.translation.clone();
        let mut stt_preloaded_track: Option<SubtitleTrack> = None;

        if let Some(stt_spec) = &request.stt {
            match self
                .run_stt(
                    &request,
                    stt_spec,
                    &workspace,
                    &source_path,
                    &work_cancel,
                    progress_tx.as_ref(),
                )
                .await
            {
                Ok((track, attempt)) => {
                    all_attempts.push(attempt);
                    if let Some(cfg) = request.stt_translation.clone() {
                        active_translation = Some(cfg.into_plan(track));
                    } else {
                        stt_preloaded_track = Some(track);
                    }
                }
                Err((error, maybe_attempt)) => {
                    if let Some(attempt) = maybe_attempt {
                        all_attempts.push(*attempt);
                    }
                    stt_failure = Some(error);
                    work_cancel.cancel();
                }
            }
        }

        let (video, subtitles) = if stt_failure.is_some() {
            (
                VideoResult {
                    artifact: None,
                    attempts: Vec::new(),
                    failure: None,
                },
                Ok(SubtitleResult {
                    original_track: None,
                    track: None,
                    untranslated: 0,
                }),
            )
        } else {
            let encoder_backend = options
                .final_encode
                .as_ref()
                .map(|cfg| cfg.backend)
                .unwrap_or(VideoEncoderBackend::Nvenc);
            let video = async {
                let result = self
                    .run_video(
                        &request,
                        &workspace,
                        &source_path,
                        &machine,
                        &work_cancel,
                        &video_finished,
                        encoder_backend,
                        progress_tx.as_ref(),
                    )
                    .await;
                if result.failure.is_some() {
                    work_cancel.cancel();
                }
                result
            };
            let subtitles = async {
                let result = self
                    .run_subtitles(
                        &request,
                        active_translation.as_ref(),
                        stt_preloaded_track.as_ref(),
                        &machine,
                        &work_cancel,
                        &video_finished,
                    )
                    .await;
                if result.is_err() {
                    work_cancel.cancel();
                }
                result
            };
            tokio::join!(video, subtitles)
        };
        all_attempts.extend(video.attempts);
        let mut failure = stt_failure.or(video.failure).or_else(|| {
            subtitles
                .as_ref()
                .err()
                .map(|_| SchedulerError::StageFailed)
        });
        let subtitles = subtitles.unwrap_or(SubtitleResult {
            original_track: None,
            track: None,
            untranslated: 0,
        });
        let mut state = if user_cancel.is_cancelled() {
            JobState::Cancelled
        } else if failure.is_some() {
            JobState::Failed
        } else {
            machine.lock().unwrap().state()
        };
        if state == JobState::Running || state == JobState::Queued {
            state = JobState::Failed;
            failure = Some(SchedulerError::State);
        }
        if state != JobState::Completed {
            let mut core = machine.lock().unwrap();
            if core.state() == JobState::Running {
                if state == JobState::Cancelled {
                    let _ = core.cancel();
                } else {
                    let _ = core.fail();
                }
            }
        }
        let mut outputs = Vec::new();
        if state == JobState::Completed && !job.private_mode.0 {
            if let Err(error) = self.verify_job_source(job).await {
                state = JobState::Failed;
                failure = Some(error);
            }
        }
        if state == JobState::Completed
            && recovery_meta
                .as_ref()
                .is_some_and(|meta| !meta.valid(self.private.root()))
        {
            state = JobState::Failed;
            failure = Some(SchedulerError::NotResumable);
        }
        if state == JobState::Completed && recovery.is_none() {
            if let Some(meta) = &mut recovery_meta {
                let saved = video
                    .artifact
                    .as_ref()
                    .filter(|_| !meta.contract.has_subtitle_pipeline || subtitles.track.is_some())
                    .ok_or(SchedulerError::StageFailed)
                    .and_then(|artifact| {
                        meta.complete(&workspace, artifact.path(), &subtitles)
                            .map_err(Into::into)
                    });
                if let Err(error) = saved {
                    state = JobState::Failed;
                    failure = Some(error);
                }
            }
        }
        if state == JobState::Completed {
            let subtitle_stem = subtitle_output_stem(&source_path, job.private_mode.0);
            let published = match (options.final_encode.as_ref(), video.artifact.as_ref()) {
                (Some(final_encode), Some(video_artifact)) => {
                    if let Some(tx) = &options.progress {
                        let _ = tx.send(JobProgressUpdate {
                            job_id: job.id.clone(),
                            stage_id: "final-encode".into(),
                            phase: "final_encode".into(),
                            completed: 0,
                            total: 1,
                            message: if job.private_mode.0 {
                                None
                            } else {
                                Some(format!(
                                    "encoding {} with audio passthrough",
                                    final_encode.codec.encoder_for(final_encode.backend)
                                ))
                            },
                        });
                    }
                    let encoded = match self.prepare_output_directory(&output_directory) {
                        Ok(directory) => {
                            publish_encoded_outputs(
                                &directory,
                                &workspace,
                                video_artifact,
                                &source_path,
                                &subtitle_stem,
                                job.clip_range,
                                recovery_meta.as_ref().is_some_and(|meta| meta.has_audio),
                                final_encode,
                                subtitles.original_track.as_ref(),
                                subtitles.track.as_ref(),
                                request.subtitle_output.as_ref(),
                                &user_cancel,
                            )
                            .await
                        }
                        Err(error) => Err(error),
                    };
                    if encoded.is_ok() {
                        if let Some(tx) = &options.progress {
                            let _ = tx.send(JobProgressUpdate {
                                job_id: job.id.clone(),
                                stage_id: "final-encode".into(),
                                phase: "final_encode".into(),
                                completed: 1,
                                total: 1,
                                message: None,
                            });
                        }
                    }
                    encoded
                }
                _ => self
                    .prepare_output_directory(&output_directory)
                    .and_then(|directory| {
                        publish_outputs(
                            &directory,
                            &subtitle_stem,
                            video.artifact.as_ref(),
                            subtitles.original_track.as_ref(),
                            subtitles.track.as_ref(),
                            request.subtitle_output.as_ref(),
                        )
                    }),
            };
            match published {
                Ok(published) => outputs = published,
                Err(SchedulerError::Cancelled) => {
                    state = JobState::Cancelled;
                    failure = Some(SchedulerError::Cancelled);
                }
                Err(error) => {
                    state = JobState::Failed;
                    failure = Some(error);
                }
            }
        }
        let stored = if job.private_mode.0 {
            self.memory.finish(&job.id)
        } else {
            self.sqlite
                .finish(&job.id, state, &outputs, subtitles.untranslated)
        };
        if let Err(error) = stored {
            for output in &outputs {
                let _ = fs::remove_file(&output.path);
            }
            return Err(error.into());
        }
        if let Some(private) = &mut private_workspace {
            if state == JobState::Failed && recovery_meta.is_some() && recovery.is_none() {
                private.retain_recoverable()?;
            } else {
                private.cleanup()?;
            }
        } else if matches!(state, JobState::Completed | JobState::Cancelled) {
            let _ = self
                .sqlite
                .cleanup_finished_workspace(&job.id, &self.work_root);
        }
        if state == JobState::Completed {
            self.hook.completed(&job.id);
        }
        Ok(JobResult {
            job_id: job.id.clone(),
            state,
            outputs,
            subtitle_track: subtitles.track,
            untranslated_count: subtitles.untranslated,
            attempts: all_attempts,
            failure: failure.map(|error| error.to_string()),
        })
    }

    async fn run_stt(
        &self,
        request: &JobRequest,
        stt: &SttStageSpec,
        workspace: &Path,
        source_path: &Path,
        cancel: &CancellationToken,
        progress: Option<&mpsc::UnboundedSender<JobProgressUpdate>>,
    ) -> Result<(SubtitleTrack, AttemptReport), (SchedulerError, Option<Box<AttemptReport>>)> {
        let source = SourceMedia::new(self.validate_job_path(source_path).map_err(|e| (e, None))?)
            .map_err(|_| (SchedulerError::InvalidJob, None))?;
        let mut lease = self
            .gpu
            .acquire(false, request.priority, cancel)
            .await
            .map_err(|e| (e, None))?;
        let spec = RunSpec {
            engine_id: stt.engine_id.clone(),
            attempt: NonZeroU32::MIN,
            source_media: source,
            output_path: stt.artifact_name.clone(),
            clip_range: request.job.clip_range,
            private_mode: request.job.private_mode,
            params: stt.params.clone(),
        };
        let (observer, forwarder) = if let Some(tx) = progress {
            let (event_tx, event_rx) = broadcast::channel::<IpcEvent>(128);
            let handle = spawn_progress_forwarder(
                event_rx,
                tx.clone(),
                request.job.id.clone(),
                stt.stage_id.clone(),
            );
            (Some(event_tx), Some(handle))
        } else {
            (None, None)
        };
        let raw_report = self
            .supervisor
            .execute_with_events(
                AttemptRequest {
                    command: stt.command.clone(),
                    job_id: request.job.id.clone(),
                    stage_id: stt.stage_id.clone(),
                    spec,
                    work_root: workspace.into(),
                    required_vram_mb: if lease.recovering {
                        stt.required_vram_mb.max(1)
                    } else {
                        stt.required_vram_mb
                    },
                    validation: ArtifactValidation::NonEmptyFile,
                },
                cancel.clone(),
                observer,
            )
            .await;
        if let Some(handle) = forwarder {
            let _ = handle.await;
        }
        let report = self.gpu.accept_attempt(raw_report).map_err(|e| (e, None))?;
        if report.available_before_mb.is_some() {
            lease.confirm_recovered();
        }
        drop(lease);

        match report.disposition.clone() {
            AttemptDisposition::Completed(artifact) => {
                let bytes = match fs::read(artifact.path()) {
                    Ok(bytes) => bytes,
                    Err(_) => return Err((SchedulerError::StageFailed, Some(Box::new(report)))),
                };
                match parse_stt_track_json(&bytes) {
                    Ok(track) => Ok((track, report)),
                    Err(_) => Err((SchedulerError::StageFailed, Some(Box::new(report)))),
                }
            }
            AttemptDisposition::Cancelled => {
                Err((SchedulerError::Cancelled, Some(Box::new(report))))
            }
            AttemptDisposition::Failed { .. } => {
                Err((SchedulerError::StageFailed, Some(Box::new(report))))
            }
        }
    }

    async fn verify_job_source(&self, job: &Job) -> Result<(), SchedulerError> {
        let sqlite = self.sqlite.clone();
        let job = job.clone();
        tokio::task::spawn_blocking(move || sqlite.verify_source(&job))
            .await
            .map_err(|_| SchedulerError::Worker)??;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_video(
        &self,
        request: &JobRequest,
        workspace: &Path,
        source_path: &Path,
        machine: &Machine,
        cancel: &CancellationToken,
        video_finished: &AtomicBool,
        encoder_backend: VideoEncoderBackend,
        progress: Option<&mpsc::UnboundedSender<JobProgressUpdate>>,
    ) -> VideoResult {
        let mut artifact = None;
        let mut attempts = Vec::new();
        let result: Result<(), SchedulerError> = async {
            if request.stages.is_empty() {
                return Ok(());
            }
            let checkpoints = if request.job.private_mode.0 {
                Vec::new()
            } else {
                self.sqlite.checkpoints(&request.job.id)?
            };
            let mut resumable = true;
            for (index, stage) in request.stages.iter().enumerate() {
                if cancel.is_cancelled() {
                    return Err(SchedulerError::Cancelled);
                }
                let mut params = stage.params.clone();
                let mode: CheckpointMode = params
                    .remove(CHECKPOINT_PARAM)
                    .map(serde_json::from_value)
                    .transpose()
                    .map_err(|_| SchedulerError::InvalidJob)?
                    .unwrap_or_default();
                let nvenc =
                    mode == CheckpointMode::NearLosslessNvenc && index + 1 < request.stages.len();
                let mut checkpoint_validation = stage.validation.clone();
                if nvenc {
                    if let ArtifactValidation::Media(expected) = &mut checkpoint_validation {
                        expected.video_codec = Some("hevc".into());
                    }
                }
                if resumable {
                    if let Some(previous) = checkpoints
                        .iter()
                        .find(|entry| entry.stage_id == stage.stage_id)
                        .and_then(|entry| {
                            ValidatedArtifact::from_existing(workspace, &entry.path).ok()
                        })
                    {
                        if previous
                            .verify_media(
                                &self.supervisor.media_tools.get(),
                                &checkpoint_validation,
                                std::time::Duration::from_secs(5),
                            )
                            .await
                            .is_ok()
                        {
                            if let Some(tx) = progress {
                                let _ = tx.send(JobProgressUpdate {
                                    job_id: request.job.id.clone(),
                                    stage_id: stage.stage_id.clone(),
                                    phase: "checkpoint_reused".into(),
                                    completed: 1,
                                    total: 1,
                                    message: if request.job.private_mode.0 {
                                        None
                                    } else {
                                        Some("skipped stage using saved checkpoint".into())
                                    },
                                });
                            }
                            artifact = Some(previous);
                            continue;
                        }
                    }
                    resumable = false;
                }
                let source = match &artifact {
                    Some(artifact) => {
                        SourceMedia::new(artifact.path()).map_err(|_| SchedulerError::InvalidJob)?
                    }
                    None => SourceMedia::new(self.validate_job_path(source_path)?)
                        .map_err(|_| SchedulerError::InvalidJob)?,
                };
                let clip_range = if artifact.is_some() {
                    None
                } else {
                    request.job.clip_range
                };
                let mut lease = self.gpu.acquire(false, request.priority, cancel).await?;

                let mut attempt = 1;
                let mut backoff_delta = None;
                loop {
                    let spec = RunSpec {
                        engine_id: stage.engine_id.clone(),
                        attempt: NonZeroU32::new(attempt).unwrap(),
                        source_media: source.clone(),
                        output_path: stage.artifact_name.clone(),
                        clip_range,
                        private_mode: request.job.private_mode,
                        params: params.clone(),
                    };
                    let (observer, forwarder) = if let Some(tx) = progress {
                        let (event_tx, event_rx) = broadcast::channel::<IpcEvent>(128);
                        let handle = spawn_progress_forwarder(
                            event_rx,
                            tx.clone(),
                            request.job.id.clone(),
                            stage.stage_id.clone(),
                        );
                        (Some(event_tx), Some(handle))
                    } else {
                        (None, None)
                    };
                    let report = self
                        .supervisor
                        .execute_with_events(
                            AttemptRequest {
                                command: stage.command.clone(),
                                job_id: request.job.id.clone(),
                                stage_id: stage.stage_id.clone(),
                                spec,
                                work_root: workspace.into(),
                                required_vram_mb: if lease.recovering {
                                    stage.required_vram_mb.max(1)
                                } else {
                                    stage.required_vram_mb
                                },
                                validation: stage.validation.clone(),
                            },
                            cancel.clone(),
                            observer,
                        )
                        .await;
                    if let Some(handle) = forwarder {
                        let _ = handle.await;
                    }
                    let mut report = self.gpu.accept_attempt(report)?;
                    if report.available_before_mb.is_some() {
                        lease.confirm_recovered();
                    }
                    report.oom_backoff = backoff_delta;
                    let disposition = report.disposition.clone();
                    attempts.push(report);
                    match disposition {
                        AttemptDisposition::Completed(verified) => {
                            if artifact.is_none() && !request.job.private_mode.0 {
                                self.verify_job_source(&request.job).await?;
                            }
                            let verified = if nvenc {
                                let encoded = encode_checkpoint(
                                    &self.supervisor.media_tools.get(),
                                    workspace,
                                    &verified,
                                    &checkpoint_validation,
                                    encoder_backend,
                                    cancel,
                                )
                                .await?;
                                fs::remove_file(verified.path())?;
                                if let Some(last) = attempts.last_mut() {
                                    last.disposition =
                                        AttemptDisposition::Completed(encoded.clone());
                                }
                                encoded
                            } else {
                                verified
                            };
                            if request.job.private_mode.0 {
                                self.memory.commit_checkpoint(
                                    &request.job.id,
                                    &stage.stage_id,
                                    &verified,
                                )?;
                            } else {
                                self.sqlite.commit_checkpoint(
                                    &request.job.id,
                                    &stage.stage_id,
                                    &verified,
                                )?;
                            }
                            artifact = Some(verified);
                            break;
                        }
                        AttemptDisposition::Failed {
                            code: EngineErrorCode::Oom,
                            ..
                        } => {
                            let current: OomParameters =
                                serde_json::from_value(Value::Object(params.clone()))
                                    .map_err(|_| SchedulerError::InvalidJob)?;
                            match stage.backoff.after_oom(attempt, current) {
                                OomDecision::Retry(delta) => {
                                    let reduced = serde_json::to_value(&delta.after)
                                        .map_err(|_| SchedulerError::InvalidJob)?;
                                    for (key, value) in reduced.as_object().unwrap() {
                                        if !value.is_null() {
                                            params.insert(key.clone(), value.clone());
                                        }
                                    }
                                    if let Some(new_tile) = delta.after.tile_size {
                                        if let Some(overlap) =
                                            params.get("tile_overlap").and_then(Value::as_u64)
                                        {
                                            let max_overlap =
                                                u64::from((new_tile / 2).saturating_sub(1));
                                            if overlap > max_overlap {
                                                params.insert(
                                                    "tile_overlap".into(),
                                                    serde_json::json!(max_overlap),
                                                );
                                            }
                                        }
                                    }
                                    let enc_tile = delta.after.vae_encode_tile_size.or_else(|| {
                                        params
                                            .get("vae_encode_tile_size")
                                            .and_then(Value::as_u64)
                                            .map(|v| v as u32)
                                    });
                                    let dec_tile = delta.after.vae_decode_tile_size.or_else(|| {
                                        params
                                            .get("vae_decode_tile_size")
                                            .and_then(Value::as_u64)
                                            .map(|v| v as u32)
                                    });
                                    let min_vae_tile = match (enc_tile, dec_tile) {
                                        (Some(a), Some(b)) => Some(a.min(b)),
                                        (Some(a), None) | (None, Some(a)) => Some(a),
                                        (None, None) => None,
                                    };
                                    if let Some(min_tile) = min_vae_tile {
                                        if let Some(overlap) =
                                            params.get("vae_overlap").and_then(Value::as_u64)
                                        {
                                            let max_overlap =
                                                u64::from((min_tile / 2).saturating_sub(1));
                                            if overlap > max_overlap {
                                                params.insert(
                                                    "vae_overlap".into(),
                                                    serde_json::json!(max_overlap),
                                                );
                                            }
                                        }
                                    }
                                    params.insert(
                                        "backoff".into(),
                                        serde_json::to_value(&delta)
                                            .map_err(|_| SchedulerError::InvalidJob)?,
                                    );
                                    backoff_delta = Some(delta);
                                    attempt += 1;
                                }
                                OomDecision::Fail => return Err(SchedulerError::StageFailed),
                            }
                        }
                        AttemptDisposition::Cancelled => return Err(SchedulerError::Cancelled),
                        _ => return Err(SchedulerError::StageFailed),
                    }
                }
                if index + 1 == request.stages.len() {
                    self.finish_video(machine, video_finished)?;
                    return Ok(());
                }
            }
            self.finish_video(machine, video_finished)?;
            Ok(())
        }
        .await;
        VideoResult {
            artifact,
            attempts,
            failure: result.err(),
        }
    }

    fn finish_video(
        &self,
        machine: &Machine,
        video_finished: &AtomicBool,
    ) -> Result<(), SchedulerError> {
        machine
            .lock()
            .unwrap()
            .finish_branch(JobBranch::Video)
            .map_err(|_| SchedulerError::State)?;
        video_finished.store(true, Ordering::Release);
        self.gpu.notify.notify_waiters();
        Ok(())
    }

    async fn run_subtitles(
        &self,
        request: &JobRequest,
        plan: Option<&TranslationPlan>,
        preloaded_track: Option<&SubtitleTrack>,
        machine: &Machine,
        cancel: &CancellationToken,
        video_finished: &Arc<AtomicBool>,
    ) -> Result<SubtitleResult, SchedulerError> {
        let Some(plan) = plan else {
            if let Some(track) = preloaded_track {
                machine
                    .lock()
                    .unwrap()
                    .finish_branch(JobBranch::Subtitles)
                    .map_err(|_| SchedulerError::State)?;
                return Ok(SubtitleResult {
                    original_track: Some(track.clone()),
                    track: Some(track.clone()),
                    untranslated: 0,
                });
            }
            return Ok(SubtitleResult {
                original_track: None,
                track: None,
                untranslated: 0,
            });
        };
        let policy = plan
            .policy(&request.job.id, request.job.private_mode)
            .map_err(|_| SchedulerError::InvalidJob)?;
        let original_track = plan.track.clone();
        let mut track = plan.track.clone();
        let mut untranslated = 0;
        let mut remote = JoinSet::new();
        let mut local = JoinSet::new();
        let plan = Arc::new(plan.clone());
        let branch = LocalBranch {
            machine,
            cancel,
            video_finished,
        };
        let orchestration: Result<(), SchedulerError> = async {
        for chunk in plan.chunks() {
            match policy.initial_route(chunk.lines.len()) {
                TranslationDecision::Use(TranslationLocation::Remote) => {
                    let service = self.translation.clone();
                    let plan = plan.clone();
                    let id = request.job.id.clone();
                    let private = request.job.private_mode;
                    let cancel = cancel.clone();
                    let gpu = self.gpu.clone();
                    remote.spawn(async move {
                        gpu.wait_unpaused(&cancel).await?;
                        let response = tokio::select! { _ = cancel.cancelled() => return Err(SchedulerError::Cancelled), response = service.translate_chunk(&id, private, &plan, TranslationLocation::Remote, &chunk) => response };
                        Ok::<_, SchedulerError>((chunk, response))
                    });
                }
                TranslationDecision::Use(TranslationLocation::Local) => {
                    self.queue_local(&mut local, request, &branch, plan.clone(), chunk)?
                }
                TranslationDecision::KeepOriginal { untranslated_count } => {
                    untranslated += untranslated_count
                }
                TranslationDecision::Accept => return Err(SchedulerError::State),
            }
        }
        while let Some(result) = remote.join_next().await {
            let (chunk, response) = result.map_err(|_| SchedulerError::Worker)??;
            let decision = match &response {
                Ok(classification) => policy.after_response(
                    TranslationLocation::Remote,
                    classification,
                    chunk.lines.len(),
                ),
                Err(_) => policy.after_failure(TranslationLocation::Remote, chunk.lines.len()),
            };
            match decision {
                TranslationDecision::Accept => {
                    apply_translation(&mut track, &chunk, response.ok().unwrap())?
                }
                TranslationDecision::Use(TranslationLocation::Local) => {
                    self.queue_local(&mut local, request, &branch, plan.clone(), chunk)?
                }
                TranslationDecision::KeepOriginal { untranslated_count } => {
                    untranslated += untranslated_count
                }
                _ => return Err(SchedulerError::State),
            }
        }
        machine
            .lock()
            .unwrap()
            .finish_branch(JobBranch::Subtitles)
            .map_err(|_| SchedulerError::State)?;
        while let Some(result) = local.join_next().await {
            let (chunk, response) = result.map_err(|_| SchedulerError::Worker)??;
            let decision = match &response {
                Ok(classification) => policy.after_response(
                    TranslationLocation::Local,
                    classification,
                    chunk.lines.len(),
                ),
                Err(_) => policy.after_failure(TranslationLocation::Local, chunk.lines.len()),
            };
            match decision {
                TranslationDecision::Accept => {
                    apply_translation(&mut track, &chunk, response.ok().unwrap())?
                }
                TranslationDecision::KeepOriginal { untranslated_count } => {
                    untranslated += untranslated_count
                }
                _ => return Err(SchedulerError::State),
            }
            machine
                .lock()
                .unwrap()
                .finish_local_fallback()
                .map_err(|_| SchedulerError::State)?;
        }
        Ok(())
        }.await;
        if orchestration.is_err() {
            cancel.cancel();
            remote.abort_all();
            while remote.join_next().await.is_some() {}
            while local.join_next().await.is_some() {}
        }
        orchestration?;
        if untranslated < track.cues.len() {
            track.language = plan.target_language.clone();
        }
        Ok(SubtitleResult {
            original_track: Some(original_track),
            track: Some(track),
            untranslated,
        })
    }

    fn queue_local(
        &self,
        local: &mut JoinSet<LocalResult>,
        request: &JobRequest,
        branch: &LocalBranch<'_>,
        plan: Arc<TranslationPlan>,
        chunk: OwnedChunk,
    ) -> Result<(), SchedulerError> {
        branch
            .machine
            .lock()
            .unwrap()
            .enqueue_local_fallback(1)
            .map_err(|_| SchedulerError::State)?;
        let service = self.translation.clone();
        let supervisor = self.supervisor.clone();
        let gpu = self.gpu.clone();
        let cancel = branch.cancel.clone();
        let video_finished = branch.video_finished.clone();
        let id = request.job.id.clone();
        let private = request.job.private_mode;
        let priority = request.priority;
        local.spawn(async move {
            let mut lease = match gpu.acquire_after_video(priority, &cancel, video_finished).await {
                Ok(lease) => lease,
                Err(SchedulerError::GpuUnavailable) => {
                    return Ok((chunk, Err(crate::translate::TranslateError::Transport)))
                }
                Err(error) => return Err(error),
            };
            if cancel.is_cancelled() {
                return Err(SchedulerError::Cancelled);
            }
            let ready = tokio::select! { _ = cancel.cancelled() => return Err(SchedulerError::Cancelled), result = supervisor.check_available(plan.local_required_vram_mb) => result };
            match ready {
                Ok(Some(_)) => lease.confirm_recovered(),
                _ => return Ok((chunk, Err(crate::translate::TranslateError::Transport))),
            }
            let response = service
                .translate_chunk(&id, private, &plan, TranslationLocation::Local, &chunk)
                .await;
            if matches!(response, Err(crate::translate::TranslateError::Timeout)) {
                gpu.block_local_timeout();
            }
            if cancel.is_cancelled() {
                return Err(SchedulerError::Cancelled);
            }
            Ok((chunk, response))
        });
        Ok(())
    }
}

type LocalResult = Result<
    (
        OwnedChunk,
        Result<ResponseClassification, crate::translate::TranslateError>,
    ),
    SchedulerError,
>;

fn spawn_progress_forwarder(
    mut event_rx: broadcast::Receiver<IpcEvent>,
    forward_tx: mpsc::UnboundedSender<JobProgressUpdate>,
    job_id: String,
    stage_id: String,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            match event_rx.recv().await {
                Ok(event) => {
                    if let EventBody::Progress { report } = event.body {
                        let _ = forward_tx.send(JobProgressUpdate {
                            job_id: job_id.clone(),
                            stage_id: stage_id.clone(),
                            phase: "stage".into(),
                            completed: report.completed(),
                            total: report.total().get(),
                            message: report.message().map(str::to_owned),
                        });
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

fn apply_translation(
    track: &mut SubtitleTrack,
    chunk: &OwnedChunk,
    classification: ResponseClassification,
) -> Result<(), SchedulerError> {
    let ResponseClassification::Valid(lines) = classification else {
        return Err(SchedulerError::State);
    };
    if lines.len() != chunk.lines.len() {
        return Err(SchedulerError::State);
    }
    for (cue, text) in track.cues[chunk.start_index..chunk.start_index + lines.len()]
        .iter_mut()
        .zip(lines)
    {
        cue.text = text;
    }
    Ok(())
}

async fn encode_checkpoint(
    tools: &MediaTools,
    workspace: &Path,
    source: &ValidatedArtifact,
    validation: &ArtifactValidation,
    backend: VideoEncoderBackend,
    cancel: &CancellationToken,
) -> Result<ValidatedArtifact, SchedulerError> {
    let path = workspace.join(format!("checkpoint-{}.mkv", Uuid::new_v4()));
    let mut command = tools
        .final_encode_command_with_backend(source.path(), &path, NvencCodec::Hevc, backend)
        .map_err(|_| SchedulerError::InvalidJob)?;
    let end = command.args.len() - 1;
    command.args.splice(end..end, backend.near_lossless_args());
    let result = async {
        let mut child = crate::background_command(command.program)
            .args(command.args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let status = tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                child.kill().await?;
                return Err(SchedulerError::Cancelled);
            }
            status = child.wait() => status?,
        };
        if !status.success() {
            return Err(SchedulerError::StageFailed);
        }
        let artifact = ValidatedArtifact::from_existing(workspace, &path)?;
        artifact
            .verify_media(tools, validation, std::time::Duration::from_secs(5))
            .await?;
        Ok(artifact)
    }
    .await;
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn publish_encoded_outputs(
    directory: &Path,
    workspace: &Path,
    video: &ValidatedArtifact,
    source_media: &Path,
    subtitle_stem: &str,
    clip_range: Option<hinomo_core::domain::ClipRange>,
    require_audio: bool,
    final_encode: &FinalEncodeConfig,
    original_subtitles: Option<&SubtitleTrack>,
    subtitles: Option<&SubtitleTrack>,
    subtitle_options: Option<&SubtitleOutputOptions>,
    cancel: &CancellationToken,
) -> Result<Vec<OutputArtifact>, SchedulerError> {
    if cancel.is_cancelled() {
        return Err(SchedulerError::Cancelled);
    }
    let mut subtitle_artifacts = Vec::new();
    let mut temp_mux_srt: Option<PathBuf> = None;
    let mut mux_subtitle_path: Option<PathBuf> = None;
    let mut mux_subtitle_lang: Option<String> = None;

    if let Some(track) = subtitles {
        match subtitle_options {
            Some(opts) => {
                if opts.write_srt || opts.dual_subtitles {
                    match write_configured_subtitles(
                        directory,
                        subtitle_stem,
                        original_subtitles,
                        track,
                        opts,
                    ) {
                        Ok(written) => {
                            if opts.soft_mux && opts.write_srt {
                                if let Some(primary) = written.first() {
                                    mux_subtitle_path = Some(primary.path.clone());
                                    mux_subtitle_lang = Some(effective_subtitle_lang(track, opts));
                                }
                            }
                            subtitle_artifacts = written;
                        }
                        Err(error) => return Err(error),
                    }
                }
                if opts.soft_mux && mux_subtitle_path.is_none() {
                    let temp_path = workspace.join(format!("soft-mux-{}.srt", Uuid::new_v4()));
                    if let Err(error) = write_srt_file_new(&temp_path, track) {
                        for artifact in &subtitle_artifacts {
                            let _ = fs::remove_file(&artifact.path);
                        }
                        return Err(error);
                    }
                    mux_subtitle_lang = Some(effective_subtitle_lang(track, opts));
                    mux_subtitle_path = Some(temp_path.clone());
                    temp_mux_srt = Some(temp_path);
                }
            }
            None => {
                subtitle_artifacts = publish_outputs(
                    directory,
                    subtitle_stem,
                    None,
                    original_subtitles,
                    Some(track),
                    None,
                )?;
            }
        }
    }

    let destination = directory.join(format!(
        "video-{}.{}",
        Uuid::new_v4(),
        final_encode.codec.file_extension()
    ));
    let command = match final_encode
        .media_tools
        .final_encode_with_audio_and_subtitles_command_with_backend(
            video.path(),
            source_media,
            clip_range,
            mux_subtitle_path.as_deref(),
            mux_subtitle_lang.as_deref(),
            &destination,
            final_encode.codec,
            final_encode.backend,
        ) {
        Ok(command) => command,
        Err(_) => {
            if let Some(temp) = &temp_mux_srt {
                let _ = fs::remove_file(temp);
            }
            for artifact in &subtitle_artifacts {
                let _ = fs::remove_file(&artifact.path);
            }
            return Err(SchedulerError::StageFailed);
        }
    };
    let mut child = match crate::background_command(&command.program)
        .args(&command.args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            if let Some(temp) = &temp_mux_srt {
                let _ = fs::remove_file(temp);
            }
            for artifact in &subtitle_artifacts {
                let _ = fs::remove_file(&artifact.path);
            }
            return Err(error.into());
        }
    };
    let status = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            let _ = fs::remove_file(&destination);
            if let Some(temp) = &temp_mux_srt {
                let _ = fs::remove_file(temp);
            }
            for artifact in &subtitle_artifacts {
                let _ = fs::remove_file(&artifact.path);
            }
            return Err(SchedulerError::Cancelled);
        }
        status = child.wait() => status,
    };
    if let Some(temp) = &temp_mux_srt {
        let _ = fs::remove_file(temp);
    }
    let status = match status {
        Ok(status) => status,
        Err(error) => {
            let _ = fs::remove_file(&destination);
            for artifact in &subtitle_artifacts {
                let _ = fs::remove_file(&artifact.path);
            }
            return Err(error.into());
        }
    };
    if !status.success() {
        let _ = fs::remove_file(&destination);
        for artifact in &subtitle_artifacts {
            let _ = fs::remove_file(&artifact.path);
        }
        return Err(SchedulerError::StageFailed);
    }
    let expectation = ArtifactExpectation {
        video_codec: Some(final_encode.codec.codec_name().into()),
        ..Default::default()
    };
    let verify_tools = final_encode.media_tools.clone();
    let verify_path = destination.clone();
    let expect_subtitle = mux_subtitle_path.is_some();
    let verified = tokio::task::spawn_blocking(move || {
        let info = verify_tools.verify_artifact(&verify_path, &expectation)?;
        info.require_audio(require_audio)?;
        if expect_subtitle && info.subtitle_codecs.is_empty() {
            return Err(hinomo_media::MediaError::InvalidArtifact(
                "expected soft-muxed subtitle stream",
            ));
        }
        Ok::<_, hinomo_media::MediaError>(info)
    })
    .await
    .map_err(|_| SchedulerError::Worker)?;
    if verified.is_err() {
        let _ = fs::remove_file(&destination);
        for artifact in &subtitle_artifacts {
            let _ = fs::remove_file(&artifact.path);
        }
        return Err(SchedulerError::StageFailed);
    }
    let mut outputs = vec![OutputArtifact {
        kind: OutputArtifactKind::Video,
        path: destination,
    }];
    outputs.append(&mut subtitle_artifacts);
    Ok(outputs)
}

fn publish_outputs(
    directory: &Path,
    subtitle_stem: &str,
    video: Option<&ValidatedArtifact>,
    original_subtitles: Option<&SubtitleTrack>,
    subtitles: Option<&SubtitleTrack>,
    subtitle_options: Option<&SubtitleOutputOptions>,
) -> Result<Vec<OutputArtifact>, SchedulerError> {
    let mut outputs: Vec<OutputArtifact> = Vec::new();
    let result: Result<(), SchedulerError> = (|| {
        if let Some(video) = video {
            let extension = video
                .path()
                .extension()
                .and_then(|extension| extension.to_str())
                .unwrap_or("mkv");
            let destination = directory.join(format!("video-{}.{}", Uuid::new_v4(), extension));
            let mut output = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&destination)?;
            outputs.push(OutputArtifact {
                kind: OutputArtifactKind::Video,
                path: destination,
            });
            io::copy(&mut fs::File::open(video.path())?, &mut output)?;
            output.sync_all()?;
        }
        if let Some(track) = subtitles {
            match subtitle_options {
                Some(opts) => {
                    let mut extra = write_configured_subtitles(
                        directory,
                        subtitle_stem,
                        original_subtitles,
                        track,
                        opts,
                    )?;
                    outputs.append(&mut extra);
                }
                None => {
                    let destination = directory.join(format!("subtitles-{}.srt", Uuid::new_v4()));
                    write_srt_file_new(&destination, track)?;
                    outputs.push(OutputArtifact {
                        kind: OutputArtifactKind::SubtitleTrack,
                        path: destination,
                    });
                }
            }
        }
        Ok(())
    })();
    if let Err(error) = result {
        for output in &outputs {
            let _ = fs::remove_file(&output.path);
        }
        return Err(error);
    }
    Ok(outputs)
}

fn write_srt_file_new(path: &Path, track: &SubtitleTrack) -> Result<(), SchedulerError> {
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)?;
    file.write_all(format_srt(track).as_bytes())?;
    file.sync_all()?;
    Ok(())
}

fn write_srt_unique(
    directory: &Path,
    stem: &str,
    suffix: &str,
    track: &SubtitleTrack,
) -> Result<PathBuf, SchedulerError> {
    let base_path = directory.join(format!("{stem}.{suffix}.srt"));
    match write_srt_file_new(&base_path, track) {
        Ok(()) => return Ok(base_path),
        Err(SchedulerError::Io(ref err)) if err.kind() == io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(err),
    }
    for _ in 0..16 {
        let short_id = &Uuid::new_v4().simple().to_string()[..8];
        let candidate = directory.join(format!("{stem}.{suffix}-{short_id}.srt"));
        match write_srt_file_new(&candidate, track) {
            Ok(()) => return Ok(candidate),
            Err(SchedulerError::Io(ref err)) if err.kind() == io::ErrorKind::AlreadyExists => {
                continue;
            }
            Err(err) => return Err(err),
        }
    }
    Err(SchedulerError::Io(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to allocate unique subtitle filename",
    )))
}

fn write_configured_subtitles(
    directory: &Path,
    stem: &str,
    original_subtitles: Option<&SubtitleTrack>,
    translated: &SubtitleTrack,
    opts: &SubtitleOutputOptions,
) -> Result<Vec<OutputArtifact>, SchedulerError> {
    let mut written: Vec<OutputArtifact> = Vec::new();
    let lang = sanitize_lang_tag(&effective_subtitle_lang(translated, opts));
    let result: Result<(), SchedulerError> = (|| {
        if opts.write_srt {
            let srt_path = write_srt_unique(directory, stem, &lang, translated)?;
            written.push(OutputArtifact {
                kind: OutputArtifactKind::SubtitleTrack,
                path: srt_path,
            });
        }
        if opts.dual_subtitles {
            let orig = original_subtitles.unwrap_or(translated);
            let dual_track = build_dual_subtitle_track(orig, translated)
                .map_err(|_| SchedulerError::StageFailed)?;
            let dual_path = write_srt_unique(directory, stem, "dual", &dual_track)?;
            written.push(OutputArtifact {
                kind: OutputArtifactKind::SubtitleTrack,
                path: dual_path,
            });
        }
        Ok(())
    })();
    if let Err(error) = result {
        for artifact in &written {
            let _ = fs::remove_file(&artifact.path);
        }
        return Err(error);
    }
    Ok(written)
}

fn effective_subtitle_lang(track: &SubtitleTrack, opts: &SubtitleOutputOptions) -> String {
    let track_lang = track.language.trim();
    if !track_lang.is_empty() {
        track_lang.to_owned()
    } else if !opts.target_language.trim().is_empty() {
        opts.target_language.trim().to_owned()
    } else {
        "sub".into()
    }
}

fn subtitle_output_stem(source_media: &Path, private: bool) -> String {
    if private {
        return format!("subtitles-{}", Uuid::new_v4());
    }
    let raw = source_media
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "output".into()
    } else {
        trimmed.to_owned()
    }
}

fn sanitize_lang_tag(lang: &str) -> String {
    let cleaned: String = lang
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "sub".into()
    } else {
        cleaned
    }
}

#[derive(Default)]
struct GpuGate {
    state: Mutex<GateState>,
    notify: Notify,
}
#[derive(Default)]
struct GateState {
    active: bool,
    paused: bool,
    blocked: GpuBlock,
    next: u64,
    waiting: Vec<Waiter>,
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum GpuBlock {
    #[default]
    Ready,
    LocalTimeout {
        resume_requested: bool,
    },
    TreeUnconfirmed,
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
struct GpuLease {
    gate: Arc<GpuGate>,
    recovering: bool,
}
impl GpuLease {
    fn confirm_recovered(&mut self) {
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
    fn accept_attempt(
        &self,
        report: Result<AttemptReport, crate::supervisor::SupervisorError>,
    ) -> Result<AttemptReport, SchedulerError> {
        match report {
            Ok(report) => Ok(report),
            Err(crate::supervisor::SupervisorError::TreeTermination) => {
                self.block_tree();
                Err(SchedulerError::GpuUnavailable)
            }
            Err(_) => Err(SchedulerError::StageFailed),
        }
    }

    fn block_tree(&self) {
        self.state.lock().unwrap().blocked = GpuBlock::TreeUnconfirmed;
        self.notify.notify_waiters();
    }
    fn block_local_timeout(&self) {
        let mut state = self.state.lock().unwrap();
        if state.blocked != GpuBlock::TreeUnconfirmed {
            state.blocked = GpuBlock::LocalTimeout {
                resume_requested: false,
            };
        }
        drop(state);
        self.notify.notify_waiters();
    }
    fn resume(&self) {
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
    fn set_paused(&self, paused: bool) {
        self.state.lock().unwrap().paused = paused;
        self.notify.notify_waiters();
    }
    async fn wait_unpaused(&self, cancel: &CancellationToken) -> Result<(), SchedulerError> {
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
    async fn acquire(
        self: &Arc<Self>,
        local: bool,
        priority: i32,
        cancel: &CancellationToken,
    ) -> Result<GpuLease, SchedulerError> {
        self.acquire_when(local, priority, cancel, None).await
    }

    async fn acquire_after_video(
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
                    GpuBlock::TreeUnconfirmed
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_subtitle_names_do_not_identify_the_source() {
        let source = Path::new("private-original.mp4");
        let stem = subtitle_output_stem(source, true);
        assert!(!stem.contains("private-original"));
        assert_ne!(stem, subtitle_output_stem(source, true));
        assert_eq!(subtitle_output_stem(source, false), "private-original");
    }

    #[tokio::test]
    async fn final_major_02_forced_wait_io_error_blocks_gpu() {
        let gate = Arc::new(GpuGate::default());
        let waited = crate::supervisor::wait_child(
            async { Err(io::Error::other("synthetic child wait I/O failure")) },
            std::time::Duration::from_secs(1),
        )
        .await;
        assert!(
            matches!(
                &waited,
                Err(crate::supervisor::SupervisorError::TreeTermination)
            ),
            "a forced child wait I/O error was not classified as TreeTermination"
        );
        let report = waited.map(|_| unreachable!("injected wait must fail"));
        assert!(matches!(
            gate.accept_attempt(report),
            Err(SchedulerError::GpuUnavailable)
        ));
        gate.resume();
        assert!(matches!(
            gate.acquire(false, 0, &CancellationToken::new()).await,
            Err(SchedulerError::GpuUnavailable)
        ));
    }

    #[tokio::test]
    async fn major_m3_resume_does_not_release_unconfirmed_engine_tree() {
        let gate = Arc::new(GpuGate::default());
        gate.block_tree();
        gate.resume();
        assert!(matches!(
            gate.acquire(false, 0, &CancellationToken::new()).await,
            Err(SchedulerError::GpuUnavailable)
        ));
    }

    struct ReadyGpuStub;
    #[async_trait::async_trait]
    impl crate::supervisor::GpuMonitor for ReadyGpuStub {
        async fn available_vram_mb(&self) -> Result<u64, crate::supervisor::RecoveryError> {
            Ok(16384)
        }
    }

    struct UnusedTransportStub;
    #[async_trait::async_trait]
    impl crate::translate::TranslationTransport for UnusedTransportStub {
        async fn complete(
            &self,
            _request: crate::translate::TranslationRequest<'_>,
        ) -> Result<crate::translate::TranslationResponse, crate::translate::TranslateError>
        {
            Err(crate::translate::TranslateError::Transport)
        }
    }

    fn make_test_scheduler(root: &Path) -> Scheduler {
        let sqlite = Arc::new(SqliteStore::open(&root.join("state.sqlite")).unwrap());
        let supervisor = Supervisor::new(
            Arc::new(ReadyGpuStub),
            crate::supervisor::SupervisorConfig::default(),
        );
        let translation = TranslationService::new(
            Arc::new(UnusedTransportStub),
            std::time::Duration::from_secs(5),
        );
        Scheduler::new(
            supervisor,
            translation,
            sqlite,
            &root.join("work"),
            &root.join("private"),
            Arc::new(NoCompletionHook),
        )
        .unwrap()
    }

    fn dummy_preview_request(source: &Path) -> PreviewSampleRequest {
        PreviewSampleRequest {
            source_media: SourceMedia::new(source).unwrap(),
            sample: hinomo_core::domain::PreviewSample::new(
                hinomo_core::domain::ClipRange::new(0, 1000).unwrap(),
            )
            .unwrap(),
            engine_command: EngineCommand {
                env: Default::default(),
                program: "python".into(),
                args: Vec::new(),
            },
            params: crate::pipeline::WatermarkLamaParams {
                mask_regions: vec![[0.1, 0.1, 0.2, 0.2]],
                crop_padding: 16,
                dry_run_inpaint: true,
            },
            private_mode: hinomo_core::domain::PrivateMode(true),
            frame_samples: 1,
        }
    }

    #[tokio::test]
    async fn major_2_preview_sample_rejected_when_gpu_gate_blocked() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source.mp4");
        fs::write(&source, b"stub").unwrap();
        let scheduler = make_test_scheduler(root.path());
        scheduler.inner.gpu.block_tree();

        let err = scheduler
            .run_preview_sample(
                &MediaTools::default(),
                dummy_preview_request(&source),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, PipelineError::GpuUnavailable), "{err:?}");
    }

    #[tokio::test]
    async fn major_2_preview_tree_termination_blocks_scheduler_gpu_gate() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source.mp4");
        fs::write(&source, b"stub").unwrap();
        let scheduler = make_test_scheduler(root.path());

        let err = scheduler
            .inner
            .accept_preview_attempt(Err(crate::supervisor::SupervisorError::TreeTermination))
            .unwrap_err();
        assert!(matches!(err, PipelineError::GpuUnavailable), "{err:?}");

        // TreeUnconfirmed must remain blocked even after resume() and block subsequent jobs & previews.
        scheduler.resume();
        assert!(matches!(
            scheduler
                .inner
                .gpu
                .acquire(false, 0, &CancellationToken::new())
                .await,
            Err(SchedulerError::GpuUnavailable)
        ));
        let preview_err = scheduler
            .run_preview_sample(
                &MediaTools::default(),
                dummy_preview_request(&source),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(preview_err, PipelineError::GpuUnavailable),
            "{preview_err:?}"
        );
    }

    #[tokio::test]
    async fn progress_forwarder_continues_after_broadcast_lag() {
        use hinomo_core::ipc::{IpcHeader, ProgressReport, ProtocolVersion};
        use std::num::NonZeroU64;

        let make_progress = |seq: u64, completed: u64| IpcEvent {
            header: IpcHeader {
                protocol_version: ProtocolVersion::V1,
                job_id: "job-lag".into(),
                stage_id: "stage-lag".into(),
                attempt_id: "attempt-1".into(),
                sequence: NonZeroU64::new(seq).unwrap(),
            },
            body: EventBody::Progress {
                report: ProgressReport::new(completed, NonZeroU64::new(10).unwrap(), None).unwrap(),
            },
        };

        let (event_tx, event_rx) = broadcast::channel::<IpcEvent>(2);
        let (forward_tx, mut forward_rx) = mpsc::unbounded_channel();

        // Overflow the capacity-2 broadcast channel before spawning the forwarder so
        // the first recv() returns RecvError::Lagged.
        for i in 1..=5 {
            let _ = event_tx.send(make_progress(i, i));
        }

        let handle =
            spawn_progress_forwarder(event_rx, forward_tx, "job-lag".into(), "stage-lag".into());

        let _ = event_tx.send(make_progress(6, 6));
        drop(event_tx);
        handle.await.unwrap();

        let mut received = Vec::new();
        while let Ok(update) = forward_rx.try_recv() {
            received.push(update.completed);
        }
        assert!(
            received.contains(&6),
            "forwarder stopped early on Lagged; received={received:?}"
        );
    }
}
