use crate::{
    persistence::StoreError,
    supervisor::{ArtifactValidation, AttemptReport, EngineCommand},
    translate::TranslationPlan,
};
use hinomo_core::{
    domain::{
        Job, OomBackoffDelta, OomBackoffPolicy, OutputArtifact, Stage, SubtitleOutputOptions,
        SubtitleTrack, TermDictionary,
    },
    job::JobState,
};
use hinomo_media::{MediaTools, NvencCodec, VideoEncoderBackend};
use serde_json::{Map, Value};
use std::{io, num::NonZeroUsize, path::PathBuf};
use thiserror::Error;
use tokio::{sync::mpsc, task::JoinHandle};
use tokio_util::sync::CancellationToken;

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
    #[error("{0}")]
    Vram(crate::supervisor::RecoveryError),
    #[error("SeedVR2 7B ran out of memory during inference ({free_mb} MiB free before launch). Reduce resolution or use SeedVR2 3B.")]
    SeedOutOfMemory { free_mb: u64 },
    #[error("GPU ownership could not be safely released")]
    GpuUnavailable,
    #[error("Job state transition rejected")]
    State,
    #[error("Job is not resumable")]
    NotResumable,
    #[error("Cannot resume {engine_id}: {reason}. Reinstall this engine for the current GPU in Engine Settings and resume again.")]
    ResumeEngine { engine_id: String, reason: String },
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
    pub(super) cancel: CancellationToken,
    pub(super) worker: JoinHandle<Result<JobResult, SchedulerError>>,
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
