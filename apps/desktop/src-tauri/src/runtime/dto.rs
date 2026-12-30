use hinomo_core::domain::{CheckpointMode, HardwareTier, OutputArtifact, Stage, TermEntry};
use hinomo_core::job::JobState;
use hinomo_media::{MediaInfo, VideoCodec};
use hinomo_runtime::catalog::ResourceKind;
use hinomo_runtime::installer::WeightsState;
use hinomo_runtime::pipeline::{
    UpscaleSize, MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID, UPSCALE_TSPAN_ENGINE_ID,
    WATERMARK_LAMA_ENGINE_ID,
};
use hinomo_runtime::privacy::{RecoveryInfo, RecoveryStage};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
pub struct ProbeMediaResponse {
    pub path: PathBuf,
    pub media_info: MediaInfo,
    pub preview_frame_data_url: String,
    pub preview_timestamp_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct FrameResponse {
    pub timestamp_ms: u64,
    pub data_url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct EngineCatalogItem {
    pub compute_backend: hinomo_runtime::catalog::ComputeBackend,
    pub unavailable_reason: Option<&'static str>,
    pub paths: Option<hinomo_runtime::installer::PathView>,
    pub weights_status: WeightsState,
    pub weights_managed: bool,
    pub estimated_weights_gb: Option<f64>,
    pub estimated_runtime_gb: Option<f64>,
    pub weights_ready: bool,
    pub weights_bytes: u64,
    pub weights_path: Option<String>,
    pub weights_note: String,
    pub id: String,
    pub stage: Stage,
    pub display_name: String,
    pub license: String,
    pub non_commercial: bool,
    pub byob: bool,
    pub resource_kind: ResourceKind,
    pub min_vram_mb: u64,
    pub entrypoint: Option<String>,
    pub installable: bool,
    pub installed: bool,
    pub disk_bytes: u64,
    pub venv_path: Option<PathBuf>,
    pub byob_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ClipRangeInput {
    pub start_ms: u64,
    pub end_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PreviewSampleInput {
    pub hardware_tier: Option<HardwareTier>,
    #[serde(default)]
    pub stages: Vec<VideoStageInput>,
    pub source_path: PathBuf,
    pub start_ms: u64,
    pub end_ms: u64,
    #[serde(default)]
    pub mask_regions: Vec<[f64; 4]>,
    #[serde(default = "default_crop_padding")]
    pub crop_padding: u32,
    #[serde(default)]
    pub dry_run_inpaint: bool,
    #[serde(default)]
    pub private_mode: bool,
    #[serde(default = "default_frame_samples")]
    pub frame_samples: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreviewFramePairDto {
    pub timestamp_ms: u64,
    pub before_data_url: String,
    pub after_data_url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PreviewSampleResponse {
    pub start_ms: u64,
    pub end_ms: u64,
    pub width: u32,
    pub height: u32,
    pub frames: Vec<PreviewFramePairDto>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HardwareTierResponse {
    pub compute_backend: hinomo_runtime::catalog::ComputeBackend,
    pub detected: bool,
    pub tier: HardwareTier,
    pub tier_key: String,
    pub tier_label: String,
    pub total_vram_mb: u64,
    pub available_vram_mb: u64,
    pub recommended_params: BTreeMap<String, serde_json::Map<String, serde_json::Value>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum VideoStageInput {
    WatermarkRemoval {
        #[serde(default)]
        keep_zones: Vec<[f64; 4]>,
        #[serde(default = "default_true")]
        allow_download: bool,
        #[serde(default)]
        auto_detect: Option<serde_json::Value>,
        #[serde(default)]
        neighbor_length: Option<u32>,
        #[serde(default)]
        ref_stride: Option<u32>,
        #[serde(default)]
        subvideo_length: Option<u32>,
        #[serde(default)]
        raft_iter: Option<u32>,
        #[serde(default)]
        mask_dilation: Option<u32>,
        #[serde(default)]
        fp16: Option<bool>,
        #[serde(default = "default_lama_engine_id")]
        engine_id: String,
        #[serde(default)]
        mask_regions: Vec<[f64; 4]>,
        #[serde(default)]
        crop_padding: Option<u32>,
        #[serde(default)]
        chunk_frames: Option<u32>,
        #[serde(default)]
        max_img_size: Option<u32>,
        #[serde(default)]
        num_inference_steps: Option<u32>,
        #[serde(default)]
        model_path: Option<PathBuf>,
        #[serde(default)]
        dry_run_inpaint: bool,
    },
    MosaicRestoration {
        #[serde(default = "default_kukkiri_engine_id")]
        engine_id: String,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        sensitivity: Option<String>,
        #[serde(default)]
        staged_mode: Option<String>,
        #[serde(default)]
        staged_passes: Option<u32>,
        #[serde(default)]
        min_free_vram_mb: Option<u64>,
        #[serde(default)]
        skip_check: bool,
        #[serde(default = "default_true")]
        allow_download: bool,
        #[serde(default)]
        dry_run_restore: bool,
    },
    Upscaling {
        #[serde(default)]
        mode: Option<String>,
        #[serde(default)]
        sparse_ratio: Option<f64>,
        #[serde(default)]
        local_range: Option<u32>,
        #[serde(default)]
        color_fix: Option<bool>,
        #[serde(default = "default_tspan_engine_id")]
        engine_id: String,
        #[serde(default)]
        scale: Option<f64>,
        #[serde(default)]
        output_size: Option<UpscaleSize>,
        #[serde(default)]
        tile_size: Option<u32>,
        #[serde(default)]
        tile_overlap: Option<u32>,
        #[serde(default)]
        precision: Option<String>,
        #[serde(default)]
        attention: Option<String>,
        #[serde(default)]
        color_correction: Option<String>,
        #[serde(default)]
        vae_encode_tile_size: Option<u32>,
        #[serde(default)]
        vae_decode_tile_size: Option<u32>,
        #[serde(default)]
        vae_overlap: Option<u32>,
        #[serde(default)]
        batch_size: Option<u32>,
        #[serde(default)]
        blocks_to_swap: Option<u32>,
        #[serde(default)]
        model_path: Option<PathBuf>,
        #[serde(default)]
        dry_run_upscale: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TranslationProfileView {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub model: String,
    pub is_local: bool,
    pub has_credential: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SaveTranslationProfileInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub base_url: String,
    pub model: String,
    pub is_local: bool,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub clear_api_key: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TermDictionaryView {
    pub name: String,
    pub entries: Vec<TermEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SaveTermDictionaryInput {
    pub name: String,
    pub entries: Vec<TermEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SubtitleJobInput {
    pub stt_engine_id: String,
    #[serde(default = "default_source_language")]
    pub source_language: String,
    #[serde(default = "default_target_language")]
    pub target_language: String,
    #[serde(default)]
    pub dry_run_stt: bool,
    #[serde(default)]
    pub remote_profile_id: Option<String>,
    #[serde(default)]
    pub local_profile_id: Option<String>,
    #[serde(default)]
    pub local_only: bool,
    #[serde(default = "default_local_required_vram_mb")]
    pub local_required_vram_mb: u64,
    #[serde(default)]
    pub dictionary_name: Option<String>,
    #[serde(default = "default_true")]
    pub write_srt: bool,
    #[serde(default)]
    pub dual_subtitles: bool,
    #[serde(default)]
    pub soft_mux: bool,
    #[serde(default)]
    pub approve_private_remote: bool,
    pub approved_private_remote_origin: Option<String>,
    pub private_remote_approval_id: Option<String>,
    #[serde(default)]
    pub chunk_lines: Option<usize>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SubmitJobInput {
    #[serde(default)]
    pub checkpoint_mode: CheckpointMode,
    pub source_path: PathBuf,
    pub output_directory: PathBuf,
    pub clip_range: Option<ClipRangeInput>,
    #[serde(default)]
    pub stages: Vec<VideoStageInput>,
    #[serde(default)]
    pub hardware_tier: Option<HardwareTier>,
    #[serde(default)]
    pub mask_regions: Vec<[f64; 4]>,
    #[serde(default = "default_crop_padding")]
    pub crop_padding: u32,
    #[serde(default = "default_output_codec")]
    pub codec: VideoCodec,
    #[serde(default)]
    pub private_mode: bool,
    #[serde(default)]
    pub dry_run_inpaint: bool,
    #[serde(default)]
    pub subtitle: Option<SubtitleJobInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecoverablePrivateSession {
    pub session_id: String,
    pub kind: String,
    pub completed_parts: u32,
    pub total_parts: u32,
    pub total_bytes: u64,
    pub updated_epoch_s: u64,
    pub can_resume: bool,
    pub model_label: Option<String>,
}

impl From<RecoveryInfo> for RecoverablePrivateSession {
    fn from(info: RecoveryInfo) -> Self {
        let cp = info.checkpoint;
        Self {
            session_id: info.session_id,
            kind: if cp
                .as_ref()
                .is_some_and(|c| matches!(c.stage, RecoveryStage::Restored(_)))
            {
                "kukkiri_restored"
            } else if cp.is_some() {
                "kukkiri_parts"
            } else {
                "private_workspace"
            }
            .into(),
            completed_parts: cp.as_ref().map_or(0, |c| c.completed_parts),
            total_parts: cp.as_ref().map_or(0, |c| c.total_parts),
            total_bytes: info.total_bytes,
            updated_epoch_s: info.updated_epoch_s,
            can_resume: cp.as_ref().is_some_and(|c| c.blocked.is_none()),
            model_label: cp.map(|_| "kiyo-ltx-v1.2".into()),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct JobSummary {
    pub id: String,
    pub source_media: String,
    pub output_directory: PathBuf,
    pub state: String,
    pub phase: String,
    pub completed: u64,
    pub total: u64,
    pub message: Option<String>,
    pub outputs: Vec<OutputArtifact>,
    pub untranslated_count: usize,
    pub private_mode: bool,
    pub codec: Option<VideoCodec>,
    pub failure: Option<String>,
    pub stage_order: Vec<Stage>,
    pub completed_stages: Vec<Stage>,
    pub resumable: bool,
    pub run_generation: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct JobProgressEvent {
    pub job_id: String,
    pub stage_id: String,
    pub state: String,
    pub phase: String,
    pub completed: u64,
    pub total: u64,
    pub message: Option<String>,
    pub outputs: Vec<OutputArtifact>,
    pub untranslated_count: usize,
    pub failure: Option<String>,
    pub private_mode: bool,
    pub stage_order: Vec<Stage>,
    pub completed_stages: Vec<Stage>,
    pub resumable: bool,
    pub run_generation: u64,
}

fn default_source_language() -> String {
    "ja".to_owned()
}

fn default_target_language() -> String {
    "ko".to_owned()
}

fn default_local_required_vram_mb() -> u64 {
    2048
}

pub(super) fn non_null_params(
    value: serde_json::Value,
) -> serde_json::Map<String, serde_json::Value> {
    let serde_json::Value::Object(mut map) = value else {
        unreachable!()
    };
    map.retain(|_, v| !v.is_null());
    map
}
pub(super) fn default_true() -> bool {
    true
}

fn default_lama_engine_id() -> String {
    WATERMARK_LAMA_ENGINE_ID.to_owned()
}

fn default_kukkiri_engine_id() -> String {
    MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID.to_owned()
}

fn default_tspan_engine_id() -> String {
    UPSCALE_TSPAN_ENGINE_ID.to_owned()
}

pub(super) fn default_crop_padding() -> u32 {
    64
}

pub(super) fn default_output_codec() -> VideoCodec {
    if cfg!(target_os = "macos") {
        VideoCodec::H264
    } else {
        VideoCodec::Hevc
    }
}

pub(super) fn parse_video_codec(name: Option<&str>) -> Option<VideoCodec> {
    match name? {
        "hevc" => Some(VideoCodec::Hevc),
        "av1" => Some(VideoCodec::Av1),
        "h264" => Some(VideoCodec::H264),
        _ => None,
    }
}

fn default_frame_samples() -> usize {
    3
}

pub(super) fn state_label(state: JobState) -> &'static str {
    match state {
        JobState::Queued => "queued",
        JobState::Running => "running",
        JobState::Completed => "completed",
        JobState::Failed => "failed",
        JobState::Cancelled => "cancelled",
    }
}

pub fn resolve_data_dir() -> PathBuf {
    let exe = env::current_exe().ok();
    resolve_data_dir_with(
        env::var_os("HINOMO_DATA_DIR").map(PathBuf::from),
        exe.as_deref(),
        default_data_dir,
    )
}

pub(super) fn resolve_data_dir_with(
    override_dir: Option<PathBuf>,
    exe: Option<&Path>,
    fallback: impl FnOnce() -> PathBuf,
) -> PathBuf {
    if let Some(dir) = override_dir.filter(|dir| !dir.as_os_str().is_empty()) {
        return dir;
    }
    if let Some(dir) = exe
        .and_then(Path::parent)
        .filter(|dir| !dir.ends_with("Contents/MacOS"))
    {
        if dir.join("portable.txt").is_file() {
            return dir.join("data");
        }
    }
    fallback()
}

fn default_data_dir() -> PathBuf {
    #[cfg(windows)]
    if let Some(local_app_data) = env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local_app_data).join("HinomoStudio");
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = env::home_dir() {
        return home.join("Library/Application Support/io.hinomo.studio");
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        if let Some(xdg) = env::var_os("XDG_DATA_HOME") {
            return PathBuf::from(xdg).join("hinomo-studio");
        }
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home).join(".local/share/hinomo-studio");
        }
    }
    env::temp_dir().join("hinomo-studio")
}

pub fn resolve_engines_dir() -> PathBuf {
    if let Some(override_dir) = env::var_os("HINOMO_ENGINES_DIR") {
        if !override_dir.is_empty() {
            return PathBuf::from(override_dir);
        }
    }
    resolve_engines_dir_with(env::current_dir().ok(), env::current_exe().ok())
}

pub(super) fn resolve_engines_dir_with(cwd: Option<PathBuf>, exe: Option<PathBuf>) -> PathBuf {
    // Packaged applications must never import Python from the launch directory.
    if let Some(contents) = exe
        .as_deref()
        .and_then(Path::parent)
        .filter(|dir| dir.ends_with("MacOS"))
        .and_then(Path::parent)
        .filter(|dir| dir.ends_with("Contents"))
    {
        return contents.join("Resources/engines");
    }
    let mut candidates = Vec::new();
    if let Some(cwd) = cwd {
        candidates.push(cwd.join("engines"));
        candidates.push(cwd.join("../../engines"));
    }
    if let Some(dir) = exe.as_deref().and_then(Path::parent) {
        candidates.push(dir.join("engines"));
        candidates.push(dir.join("../engines"));
        candidates.push(dir.join("../../engines"));
        candidates.push(dir.join("../../../engines"));
    }
    #[cfg(debug_assertions)]
    candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../engines"));
    for candidate in candidates {
        if candidate
            .join("watermark-lama")
            .join("entrypoint.py")
            .is_file()
        {
            return candidate.canonicalize().unwrap_or(candidate);
        }
    }
    PathBuf::from("engines")
}
