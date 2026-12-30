use crate::{
    catalog::EngineCatalog,
    privacy::PrivateWorkspaces,
    scheduler::{JobRequest, SttStageSpec, SubtitleTranslationConfig, VideoStage},
    supervisor::{
        ArtifactValidation, AttemptDisposition, AttemptRequest, EngineCommand, Supervisor,
        SupervisorError,
    },
};
use hinomo_core::{
    domain::{
        recommended_params, CheckpointMode, ClipRange, HardwareTier, Job, OomBackoffPolicy,
        PreviewSample, PrivateMode, SourceMedia, Stage, StageOrder, SubtitleOutputOptions,
    },
    ipc::RunSpec,
};
use hinomo_media::{ArtifactExpectation, MediaCommand, MediaError, MediaInfo, MediaTools};
use serde_json::{json, Map, Value};
use std::{
    collections::HashMap,
    num::NonZeroU32,
    path::{Path, PathBuf},
};
use thiserror::Error;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub const WATERMARK_PROPAINTERX_ENGINE_ID: &str = "watermark-propainterx";
pub const UPSCALE_FLASHVSR_PLUS_ENGINE_ID: &str = "upscale-flashvsr-plus";

pub(crate) const CHECKPOINT_PARAM: &str = "_hinomo_checkpoint_mode";

impl JobRequest {
    pub fn set_checkpoint_mode(&mut self, mode: CheckpointMode) {
        let intermediate = self.stages.len().saturating_sub(1);
        for stage in &mut self.stages[..intermediate] {
            match mode {
                CheckpointMode::LosslessFfv1 => {
                    stage.params.remove(CHECKPOINT_PARAM);
                }
                CheckpointMode::NearLosslessNvenc => {
                    stage.params.insert(CHECKPOINT_PARAM.into(), json!(mode));
                }
            }
        }
    }
}

pub struct PreviewStagesRequest {
    pub hardware_tier: Option<HardwareTier>,
    pub source_media: SourceMedia,
    pub sample: PreviewSample,
    pub stages: Vec<VideoStageSpec>,
    pub private_mode: PrivateMode,
    pub frame_samples: usize,
}

pub const WATERMARK_LAMA_ENGINE_ID: &str = "watermark-lama";
pub const WATERMARK_DIFFUERASER_ENGINE_ID: &str = "watermark-diffueraser";
pub const MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID: &str = "mosaic-kukkiri-kiyo-v4";
pub const MOSAIC_LADA_ENGINE_ID: &str = "mosaic-lada-basicvsrpp";
pub const MOSAIC_KUKKIRI_LTX_ENGINE_ID: &str = "mosaic-kukkiri-kiyo-ltx-v12";
pub const UPSCALE_TSPAN_ENGINE_ID: &str = "upscale-tspan";
pub const UPSCALE_SEEDVR2_3B_ENGINE_ID: &str = "upscale-seedvr2-3b";
pub const UPSCALE_SEEDVR2_7B_ENGINE_ID: &str = "upscale-seedvr2-7b";
pub const STT_KOTOBA_WHISPER_ENGINE_ID: &str = "stt-kotoba-whisper";
pub const KOTOBA_MPS_MODEL_ID: &str = "kotoba-tech/kotoba-whisper-v2.0";
pub const STT_WHISPERX_ENGINE_ID: &str = "stt-whisperx";

#[derive(Debug, Error)]
pub enum PipelineError {
    #[error("mask_regions must contain at least one valid normalized [x, y, w, h] region within 0..=1 bounds")]
    InvalidMaskRegions,
    #[error("invalid Engine parameters: {0}")]
    InvalidParams(&'static str),
    #[error("invalid Stage pipeline plan: {0}")]
    InvalidStagePlan(&'static str),
    #[error("GPU ownership could not be safely released")]
    GpuUnavailable,
    #[error("invalid domain input: {0}")]
    Domain(#[from] hinomo_core::domain::DomainError),
    #[error("media operation failed: {0}")]
    Media(#[from] MediaError),
    #[error("Engine execution failed: {0}")]
    Supervisor(#[from] SupervisorError),
    #[error("Engine stage failed ({code}): {message}")]
    EngineFailed { code: String, message: String },
    #[error("preview execution cancelled")]
    Cancelled,
    #[error("workspace I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("background task failed")]
    TaskJoin,
}

#[derive(Debug, Clone)]
pub struct WatermarkLamaParams {
    pub mask_regions: Vec<[f64; 4]>,
    pub crop_padding: u32,
    pub dry_run_inpaint: bool,
}

pub fn validate_mask_regions(regions: &[[f64; 4]]) -> Result<(), PipelineError> {
    if regions.is_empty() {
        return Err(PipelineError::InvalidMaskRegions);
    }
    for &[x, y, w, h] in regions {
        if ![x, y, w, h]
            .into_iter()
            .all(|value| value.is_finite() && (0.0..=1.0).contains(&value))
            || w <= 0.0
            || h <= 0.0
            || x + w > 1.0
            || y + h > 1.0
        {
            return Err(PipelineError::InvalidMaskRegions);
        }
    }
    Ok(())
}

impl WatermarkLamaParams {
    pub fn for_tier(mask_regions: Vec<[f64; 4]>, tier: HardwareTier) -> Self {
        let crop_padding = recommended_params(WATERMARK_LAMA_ENGINE_ID, tier)
            .get("crop_padding")
            .and_then(Value::as_u64)
            .unwrap_or(64) as u32;
        Self {
            mask_regions,
            crop_padding,
            dry_run_inpaint: false,
        }
    }

    pub fn validate(&self) -> Result<(), PipelineError> {
        validate_mask_regions(&self.mask_regions)
    }

    pub fn to_ipc_params(&self) -> Result<Map<String, Value>, PipelineError> {
        self.validate()?;
        let mut params = Map::new();
        params.insert("mask_regions".into(), json!(self.mask_regions));
        params.insert("crop_padding".into(), json!(self.crop_padding));
        params.insert("dry_run_inpaint".into(), json!(self.dry_run_inpaint));
        Ok(params)
    }
}

#[derive(Debug, Clone)]
pub struct WatermarkDiffuEraserParams {
    pub mask_regions: Vec<[f64; 4]>,
    pub crop_padding: u32,
    pub chunk_frames: u32,
    pub max_img_size: u32,
    pub num_inference_steps: u32,
    pub dry_run_inpaint: bool,
}

impl WatermarkDiffuEraserParams {
    pub fn for_tier(mask_regions: Vec<[f64; 4]>, tier: HardwareTier) -> Self {
        let defaults = recommended_params(WATERMARK_DIFFUERASER_ENGINE_ID, tier);
        Self {
            mask_regions,
            crop_padding: defaults
                .get("crop_padding")
                .and_then(Value::as_u64)
                .unwrap_or(64) as u32,
            chunk_frames: defaults
                .get("chunk_frames")
                .and_then(Value::as_u64)
                .unwrap_or(16) as u32,
            max_img_size: defaults
                .get("max_img_size")
                .and_then(Value::as_u64)
                .unwrap_or(960) as u32,
            num_inference_steps: defaults
                .get("num_inference_steps")
                .and_then(Value::as_u64)
                .unwrap_or(2) as u32,
            dry_run_inpaint: false,
        }
    }

    pub fn validate(&self) -> Result<(), PipelineError> {
        validate_mask_regions(&self.mask_regions)?;
        self.validate_settings()
    }
    pub fn validate_settings(&self) -> Result<(), PipelineError> {
        if !(1..=64).contains(&self.chunk_frames) {
            return Err(PipelineError::InvalidParams(
                "DiffuEraser chunk_frames must be between 1 and 64",
            ));
        }
        if !(1..=50).contains(&self.num_inference_steps) {
            return Err(PipelineError::InvalidParams(
                "DiffuEraser num_inference_steps must be between 1 and 50",
            ));
        }
        if !(256..=4096).contains(&self.max_img_size) {
            return Err(PipelineError::InvalidParams(
                "DiffuEraser max_img_size must be between 256 and 4096",
            ));
        }
        Ok(())
    }

    pub fn to_ipc_params(&self) -> Result<Map<String, Value>, PipelineError> {
        self.validate()?;
        let mut params = Map::new();
        params.insert("mask_regions".into(), json!(self.mask_regions));
        params.insert("crop_padding".into(), json!(self.crop_padding));
        params.insert("chunk_frames".into(), json!(self.chunk_frames));
        params.insert("max_img_size".into(), json!(self.max_img_size));
        params.insert(
            "num_inference_steps".into(),
            json!(self.num_inference_steps),
        );
        params.insert("dry_run_inpaint".into(), json!(self.dry_run_inpaint));
        Ok(params)
    }
}

#[derive(Debug, Clone)]
pub struct MosaicKukkiriParams {
    pub model: String,
    pub sensitivity: String,
    pub skip_check: bool,
    pub dry_run_restore: bool,
}

impl Default for MosaicKukkiriParams {
    fn default() -> Self {
        Self {
            model: "kiyo-v4".into(),
            sensitivity: "high".into(),
            skip_check: false,
            dry_run_restore: false,
        }
    }
}

impl MosaicKukkiriParams {
    pub fn for_tier(tier: HardwareTier) -> Self {
        let defaults = recommended_params(MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID, tier);
        Self {
            model: defaults
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or("kiyo-v4")
                .to_owned(),
            sensitivity: defaults
                .get("sensitivity")
                .and_then(Value::as_str)
                .unwrap_or("high")
                .to_owned(),
            skip_check: false,
            dry_run_restore: false,
        }
    }

    pub fn validate(&self) -> Result<(), PipelineError> {
        if self.model != "kiyo-v4" {
            return Err(PipelineError::InvalidParams(
                "mosaic model must be 'kiyo-v4'",
            ));
        }
        if !matches!(self.sensitivity.as_str(), "low" | "medium" | "high") {
            return Err(PipelineError::InvalidParams(
                "mosaic sensitivity must be low, medium or high",
            ));
        }
        Ok(())
    }

    pub fn to_ipc_params(&self) -> Result<Map<String, Value>, PipelineError> {
        self.validate()?;
        let mut params = Map::new();
        params.insert("model".into(), json!(self.model));
        params.insert("sensitivity".into(), json!(self.sensitivity));
        params.insert("skip_check".into(), json!(self.skip_check));
        params.insert("dry_run_restore".into(), json!(self.dry_run_restore));
        Ok(params)
    }
}

#[derive(Debug, Clone)]
pub struct MosaicKukkiriLtxParams {
    pub model: String,
    pub sensitivity: String,
    pub staged_mode: String,
    pub staged_passes: u32,
    pub min_free_vram_mb: u64,
    pub skip_check: bool,
    pub dry_run_restore: bool,
}

impl Default for MosaicKukkiriLtxParams {
    fn default() -> Self {
        Self {
            model: "kiyo-ltx-v1.2".into(),
            sensitivity: "high".into(),
            staged_mode: "auto".into(),
            staged_passes: 3,
            min_free_vram_mb: 7680,
            skip_check: false,
            dry_run_restore: false,
        }
    }
}

impl MosaicKukkiriLtxParams {
    pub fn for_tier(tier: HardwareTier) -> Self {
        let defaults = recommended_params(MOSAIC_KUKKIRI_LTX_ENGINE_ID, tier);
        Self {
            model: defaults
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or("kiyo-ltx-v1.2")
                .to_owned(),
            sensitivity: defaults
                .get("sensitivity")
                .and_then(Value::as_str)
                .unwrap_or("high")
                .to_owned(),
            staged_mode: defaults
                .get("staged_mode")
                .and_then(Value::as_str)
                .unwrap_or("auto")
                .to_owned(),
            staged_passes: defaults
                .get("staged_passes")
                .and_then(Value::as_u64)
                .unwrap_or(3) as u32,
            min_free_vram_mb: 7680,
            skip_check: false,
            dry_run_restore: false,
        }
    }

    pub fn validate(&self) -> Result<(), PipelineError> {
        if self.model != "kiyo-ltx-v1.2" {
            return Err(PipelineError::InvalidParams(
                "LTX mosaic model must be 'kiyo-ltx-v1.2'",
            ));
        }
        if !matches!(self.sensitivity.as_str(), "low" | "medium" | "high") {
            return Err(PipelineError::InvalidParams(
                "LTX mosaic sensitivity must be low, medium or high",
            ));
        }
        if !matches!(self.staged_mode.as_str(), "auto" | "single" | "staged") {
            return Err(PipelineError::InvalidParams(
                "LTX staged_mode must be auto, single or staged",
            ));
        }
        if self.staged_passes == 0 || self.staged_passes > 8 {
            return Err(PipelineError::InvalidParams(
                "LTX staged_passes must be between 1 and 8",
            ));
        }
        Ok(())
    }

    pub fn to_ipc_params(&self) -> Result<Map<String, Value>, PipelineError> {
        self.validate()?;
        let mut params = Map::new();
        params.insert("model".into(), json!(self.model));
        params.insert("sensitivity".into(), json!(self.sensitivity));
        params.insert("staged_mode".into(), json!(self.staged_mode));
        params.insert("staged_passes".into(), json!(self.staged_passes));
        params.insert("min_free_vram_mb".into(), json!(self.min_free_vram_mb));
        params.insert("skip_check".into(), json!(self.skip_check));
        params.insert("dry_run_restore".into(), json!(self.dry_run_restore));
        Ok(params)
    }
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpscaleSize {
    pub width: u32,
    pub height: u32,
}

impl UpscaleSize {
    pub(crate) fn from_params(params: &Map<String, Value>) -> Result<Option<Self>, PipelineError> {
        params
            .get("output_size")
            .map(|value| {
                serde_json::from_value(value.clone()).map_err(|_| {
                    PipelineError::InvalidParams("output_size requires width and height")
                })
            })
            .transpose()
    }
}

// Keep the integer representation used by existing IPC specs and checkpoints.
fn scale_value(scale: f64) -> Value {
    if scale.fract() == 0.0 {
        json!(scale as u32)
    } else {
        json!(scale)
    }
}

fn validate_upscale_output(scale: f64, size: Option<UpscaleSize>) -> Result<(), PipelineError> {
    if !matches!(scale, 1.5 | 2.0 | 3.0 | 4.0) {
        return Err(PipelineError::InvalidParams("scale must be 1.5, 2, 3 or 4"));
    }
    if let Some(size) = size {
        if [size.width, size.height]
            .iter()
            .any(|n| *n == 0 || n % 2 != 0)
        {
            return Err(PipelineError::InvalidParams(
                "output_size dimensions must be positive even integers",
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct UpscaleTspanParams {
    pub scale: f64,
    pub output_size: Option<UpscaleSize>,
    pub tile_size: u32,
    pub tile_overlap: u32,
    pub model_path: Option<PathBuf>,
    pub dry_run_upscale: bool,
}

impl Default for UpscaleTspanParams {
    fn default() -> Self {
        Self {
            scale: 2.0,
            output_size: None,
            tile_size: 512,
            tile_overlap: 32,
            model_path: None,
            dry_run_upscale: false,
        }
    }
}

impl UpscaleTspanParams {
    pub fn for_tier(tier: HardwareTier) -> Self {
        let defaults = recommended_params(UPSCALE_TSPAN_ENGINE_ID, tier);
        Self {
            scale: defaults.get("scale").and_then(Value::as_f64).unwrap_or(2.0),
            output_size: None,
            tile_size: defaults
                .get("tile_size")
                .and_then(Value::as_u64)
                .unwrap_or(512) as u32,
            tile_overlap: defaults
                .get("tile_overlap")
                .and_then(Value::as_u64)
                .unwrap_or(32) as u32,
            model_path: None,
            dry_run_upscale: false,
        }
    }

    pub fn validate(&self) -> Result<(), PipelineError> {
        validate_upscale_output(self.scale, self.output_size)?;
        if !(64..=2048).contains(&self.tile_size) {
            return Err(PipelineError::InvalidParams(
                "TSPAN tile_size must be between 64 and 2048",
            ));
        }
        if self.tile_overlap.saturating_mul(2) >= self.tile_size {
            return Err(PipelineError::InvalidParams(
                "TSPAN tile_overlap must be less than tile_size / 2",
            ));
        }
        if let Some(path) = &self.model_path {
            if path.as_os_str().is_empty() {
                return Err(PipelineError::InvalidParams(
                    "TSPAN model_path cannot be empty",
                ));
            }
        }
        Ok(())
    }

    pub fn to_ipc_params(&self) -> Result<Map<String, Value>, PipelineError> {
        self.validate()?;
        let mut params = Map::new();
        params.insert("scale".into(), scale_value(self.scale));
        if let Some(size) = self.output_size {
            params.insert("output_size".into(), json!(size));
        }
        params.insert("tile_size".into(), json!(self.tile_size));
        params.insert("tile_overlap".into(), json!(self.tile_overlap));
        if let Some(path) = &self.model_path {
            params.insert("model_path".into(), json!(path.to_string_lossy()));
        }
        params.insert("dry_run_upscale".into(), json!(self.dry_run_upscale));
        Ok(params)
    }
}

#[derive(Debug, Clone)]
pub struct UpscaleSeedVr2Params {
    pub scale: f64,
    pub output_size: Option<UpscaleSize>,
    pub precision: String,
    pub attention: String,
    pub color_correction: String,
    pub vae_encode_tile_size: u32,
    pub vae_decode_tile_size: u32,
    pub vae_overlap: u32,
    pub batch_size: u32,
    pub blocks_to_swap: u32,
    pub model_path: Option<PathBuf>,
    pub dry_run_upscale: bool,
}

impl UpscaleSeedVr2Params {
    pub fn for_tier(engine_id: &str, tier: HardwareTier) -> Self {
        let defaults = recommended_params(engine_id, tier);
        Self {
            scale: defaults.get("scale").and_then(Value::as_f64).unwrap_or(2.0),
            output_size: None,
            precision: defaults
                .get("precision")
                .and_then(Value::as_str)
                .unwrap_or("fp8")
                .to_owned(),
            attention: defaults
                .get("attention")
                .and_then(Value::as_str)
                .unwrap_or("sdpa")
                .to_owned(),
            color_correction: defaults
                .get("color_correction")
                .and_then(Value::as_str)
                .unwrap_or("lab")
                .to_owned(),
            vae_encode_tile_size: defaults
                .get("vae_encode_tile_size")
                .and_then(Value::as_u64)
                .unwrap_or(512) as u32,
            vae_decode_tile_size: defaults
                .get("vae_decode_tile_size")
                .and_then(Value::as_u64)
                .unwrap_or(512) as u32,
            vae_overlap: defaults
                .get("vae_overlap")
                .and_then(Value::as_u64)
                .unwrap_or(64) as u32,
            batch_size: defaults
                .get("batch_size")
                .and_then(Value::as_u64)
                .unwrap_or(if engine_id == UPSCALE_SEEDVR2_7B_ENGINE_ID {
                    1
                } else {
                    5
                }) as u32,
            blocks_to_swap: defaults
                .get("blocks_to_swap")
                .and_then(Value::as_u64)
                .unwrap_or(if engine_id == UPSCALE_SEEDVR2_7B_ENGINE_ID {
                    16
                } else {
                    0
                }) as u32,
            model_path: None,
            dry_run_upscale: false,
        }
    }

    pub fn for_3b_tier(tier: HardwareTier) -> Self {
        Self::for_tier(UPSCALE_SEEDVR2_3B_ENGINE_ID, tier)
    }

    pub fn for_7b_tier(tier: HardwareTier) -> Self {
        Self::for_tier(UPSCALE_SEEDVR2_7B_ENGINE_ID, tier)
    }

    pub fn validate(&self) -> Result<(), PipelineError> {
        validate_upscale_output(self.scale, self.output_size)?;
        if !matches!(self.precision.as_str(), "fp8" | "bf16" | "fp16") {
            return Err(PipelineError::InvalidParams(
                "SeedVR2 precision must be fp8, bf16 or fp16",
            ));
        }
        if !matches!(self.attention.as_str(), "sdpa" | "flash_attn") {
            return Err(PipelineError::InvalidParams(
                "SeedVR2 attention must be sdpa or flash_attn",
            ));
        }
        if !matches!(self.color_correction.as_str(), "lab" | "none") {
            return Err(PipelineError::InvalidParams(
                "SeedVR2 color_correction must be lab or none",
            ));
        }
        if self.vae_encode_tile_size < 128 || !(128..=512).contains(&self.vae_decode_tile_size) {
            return Err(PipelineError::InvalidParams(
                "SeedVR2 VAE tiles must be >= 128 and decode tile <= 512",
            ));
        }
        let min_tile = self.vae_encode_tile_size.min(self.vae_decode_tile_size);
        if self.vae_overlap.saturating_mul(2) >= min_tile {
            return Err(PipelineError::InvalidParams(
                "SeedVR2 vae_overlap must be less than min(encode_tile, decode_tile) / 2",
            ));
        }
        if self.batch_size < 1 || !(self.batch_size - 1).is_multiple_of(4) {
            return Err(PipelineError::InvalidParams(
                "SeedVR2 batch_size must satisfy 4n+1 (1, 5, 9, ...)",
            ));
        }
        if let Some(path) = &self.model_path {
            if path.as_os_str().is_empty() {
                return Err(PipelineError::InvalidParams(
                    "SeedVR2 model_path cannot be empty",
                ));
            }
        }
        Ok(())
    }

    pub fn to_ipc_params(&self) -> Result<Map<String, Value>, PipelineError> {
        self.validate()?;
        let mut params = Map::new();
        params.insert("scale".into(), scale_value(self.scale));
        if let Some(size) = self.output_size {
            params.insert("output_size".into(), json!(size));
        }
        params.insert("precision".into(), json!(self.precision));
        params.insert("attention".into(), json!(self.attention));
        params.insert("color_correction".into(), json!(self.color_correction));
        params.insert(
            "vae_encode_tile_size".into(),
            json!(self.vae_encode_tile_size),
        );
        params.insert(
            "vae_decode_tile_size".into(),
            json!(self.vae_decode_tile_size),
        );
        params.insert("vae_overlap".into(), json!(self.vae_overlap));
        params.insert("batch_size".into(), json!(self.batch_size));
        params.insert("blocks_to_swap".into(), json!(self.blocks_to_swap));
        params.insert("batch_constraint".into(), json!("4n+1"));
        if let Some(path) = &self.model_path {
            params.insert("model_path".into(), json!(path.to_string_lossy()));
        }
        params.insert("dry_run_upscale".into(), json!(self.dry_run_upscale));
        Ok(params)
    }
}

#[derive(Debug, Clone)]
pub struct VideoStageSpec {
    pub stage: Stage,
    pub engine_id: String,
    pub engine_command: EngineCommand,
    pub params: Map<String, Value>,
    pub stage_id: Option<String>,
    pub artifact_name: Option<PathBuf>,
    pub required_vram_mb: u64,
    pub validation: Option<ArtifactValidation>,
}

impl VideoStageSpec {
    pub fn watermark_lama(
        engine_command: EngineCommand,
        params: WatermarkLamaParams,
    ) -> Result<Self, PipelineError> {
        Ok(Self {
            stage: Stage::WatermarkRemoval,
            engine_id: WATERMARK_LAMA_ENGINE_ID.into(),
            engine_command,
            params: params.to_ipc_params()?,
            stage_id: None,
            artifact_name: Some(PathBuf::from("watermark-lama.mkv")),
            required_vram_mb: 0,
            validation: None,
        })
    }

    pub fn watermark_diffueraser(
        engine_command: EngineCommand,
        params: WatermarkDiffuEraserParams,
    ) -> Result<Self, PipelineError> {
        Ok(Self {
            stage: Stage::WatermarkRemoval,
            engine_id: WATERMARK_DIFFUERASER_ENGINE_ID.into(),
            engine_command,
            params: params.to_ipc_params()?,
            stage_id: None,
            artifact_name: Some(PathBuf::from("watermark-diffueraser.mkv")),
            required_vram_mb: 0,
            validation: None,
        })
    }

    pub fn mosaic_kukkiri_kiyo_v4(
        engine_command: EngineCommand,
        params: MosaicKukkiriParams,
    ) -> Result<Self, PipelineError> {
        Ok(Self {
            stage: Stage::MosaicRestoration,
            engine_id: MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID.into(),
            engine_command,
            params: params.to_ipc_params()?,
            stage_id: None,
            artifact_name: Some(PathBuf::from("mosaic-kukkiri-kiyo-v4.mkv")),
            required_vram_mb: 0,
            validation: None,
        })
    }

    pub fn mosaic_kukkiri_ltx(
        engine_command: EngineCommand,
        params: MosaicKukkiriLtxParams,
    ) -> Result<Self, PipelineError> {
        Ok(Self {
            stage: Stage::MosaicRestoration,
            engine_id: MOSAIC_KUKKIRI_LTX_ENGINE_ID.into(),
            engine_command,
            params: params.to_ipc_params()?,
            stage_id: None,
            artifact_name: Some(PathBuf::from("mosaic-kukkiri-kiyo-ltx-v12.mkv")),
            required_vram_mb: 0,
            validation: None,
        })
    }

    pub fn upscale_tspan(
        engine_command: EngineCommand,
        params: UpscaleTspanParams,
    ) -> Result<Self, PipelineError> {
        Ok(Self {
            stage: Stage::Upscaling,
            engine_id: UPSCALE_TSPAN_ENGINE_ID.into(),
            engine_command,
            params: params.to_ipc_params()?,
            stage_id: None,
            artifact_name: Some(PathBuf::from("upscale-tspan.mkv")),
            required_vram_mb: 0,
            validation: None,
        })
    }

    pub fn upscale_seedvr2_3b(
        engine_command: EngineCommand,
        params: UpscaleSeedVr2Params,
    ) -> Result<Self, PipelineError> {
        Ok(Self {
            stage: Stage::Upscaling,
            engine_id: UPSCALE_SEEDVR2_3B_ENGINE_ID.into(),
            engine_command,
            params: params.to_ipc_params()?,
            stage_id: None,
            artifact_name: Some(PathBuf::from("upscale-seedvr2-3b.mkv")),
            required_vram_mb: 0,
            validation: None,
        })
    }

    pub fn upscale_seedvr2_7b(
        engine_command: EngineCommand,
        params: UpscaleSeedVr2Params,
    ) -> Result<Self, PipelineError> {
        Ok(Self {
            stage: Stage::Upscaling,
            engine_id: UPSCALE_SEEDVR2_7B_ENGINE_ID.into(),
            engine_command,
            params: params.to_ipc_params()?,
            stage_id: None,
            artifact_name: Some(PathBuf::from("upscale-seedvr2-7b.mkv")),
            required_vram_mb: 0,
            validation: None,
        })
    }

    pub fn custom(
        stage: Stage,
        engine_id: impl Into<String>,
        engine_command: EngineCommand,
        params: Map<String, Value>,
    ) -> Self {
        Self {
            stage,
            engine_id: engine_id.into(),
            engine_command,
            params,
            stage_id: None,
            artifact_name: None,
            required_vram_mb: 0,
            validation: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct VideoPipelineJobSpec {
    pub job_id: String,
    pub source_media: SourceMedia,
    pub clip_range: Option<ClipRange>,
    pub stage_order: StageOrder,
    pub stages: Vec<VideoStageSpec>,
    pub output_directory: PathBuf,
    pub private_mode: PrivateMode,
    pub hardware_tier: Option<HardwareTier>,
    pub priority: i32,
}

pub(crate) fn canonical_stage_id(stage: Stage) -> &'static str {
    match stage {
        Stage::WatermarkRemoval => "watermark-removal",
        Stage::MosaicRestoration => "mosaic-restoration",
        Stage::Upscaling => "upscaling",
        Stage::SpeechRecognition => "speech-recognition",
        Stage::SubtitleTranslation => "subtitle-translation",
    }
}

pub fn resolve_video_params(
    catalog: &EngineCatalog,
    id: &str,
    tier: Option<HardwareTier>,
    options: &Map<String, Value>,
) -> Result<Map<String, Value>, PipelineError> {
    let mut params = catalog
        .get(id)
        .and_then(|e| serde_json::to_value(&e.default_params).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    if catalog.backend() == crate::catalog::ComputeBackend::AppleMps {
        // Saved CUDA presets cannot override the verified Apple GPU settings.
        if id == WATERMARK_DIFFUERASER_ENGINE_ID
            && options
                .iter()
                .any(|(key, value)| params.get(key).is_some_and(|default| value != default))
        {
            return Err(PipelineError::InvalidParams(
                "DiffuEraser on Apple Silicon requires the 22-frame PCM 2-step preset",
            ));
        }
        if id == MOSAIC_KUKKIRI_LTX_ENGINE_ID {
            for (key, value) in options {
                match key.as_str() {
                    "staged_mode" if value == "auto" => continue,
                    "sensitivity" if matches!(value.as_str(), Some("low" | "medium" | "high")) => {}
                    "allow_download" | "skip_check" if value.is_boolean() => {}
                    "device" if value == "auto" => {}
                    _ if params.get(key) == Some(value) => continue,
                    _ => return Err(PipelineError::InvalidParams(
                        "kiyo-ltx on Apple Silicon requires single-pass restoration with automatic device selection",
                    )),
                }
                params.insert(key.clone(), value.clone());
            }
            return Ok(params);
        }
        if matches!(
            id,
            UPSCALE_SEEDVR2_3B_ENGINE_ID
                | UPSCALE_SEEDVR2_7B_ENGINE_ID
                | UPSCALE_FLASHVSR_PLUS_ENGINE_ID
        ) && options.iter().any(|(key, value)| {
            // The desktop accepts fractional scales and sends 2 as 2.0.
            // The catalog and existing checkpoints store the same preset as 2.
            if key == "scale" {
                return value.as_f64() != params.get(key).and_then(Value::as_f64);
            }
            // Earlier Mac builds saved color_fix=false. Resuming those jobs
            // must reproduce their plan even when new jobs use correction.
            if id == UPSCALE_FLASHVSR_PLUS_ENGINE_ID && key == "color_fix" {
                return !value.is_boolean();
            }
            key == "output_size"
                || key != "dry_run_upscale"
                    && params.get(key).is_some_and(|default| value != default)
        }) {
            return Err(PipelineError::InvalidParams(
                if id == UPSCALE_FLASHVSR_PLUS_ENGINE_ID {
                    "FlashVSR+ on Apple Silicon requires the 2x Turbo SDPA preset with 128-pixel tiles"
                } else {
                    "SeedVR2 on Apple Silicon requires the 2x FP16 SDPA preset with batch size 1 and no swap"
                },
            ));
        }
    } else if let Some(tier) = tier {
        params.extend(recommended_params(id, tier));
    }
    params.extend(options.clone());
    if matches!(
        id,
        UPSCALE_TSPAN_ENGINE_ID
            | UPSCALE_SEEDVR2_3B_ENGINE_ID
            | UPSCALE_SEEDVR2_7B_ENGINE_ID
            | UPSCALE_FLASHVSR_PLUS_ENGINE_ID
    ) {
        let scale = params
            .get("scale")
            .and_then(Value::as_f64)
            .unwrap_or_default();
        validate_upscale_output(scale, UpscaleSize::from_params(&params)?)?;
        params.insert("scale".into(), scale_value(scale));
    }
    if id == UPSCALE_FLASHVSR_PLUS_ENGINE_ID {
        let tile = params.get("tile_size").and_then(Value::as_u64).unwrap_or(0);
        let overlap = params
            .get("tile_overlap")
            .and_then(Value::as_u64)
            .unwrap_or(u64::MAX);
        if tile < 128
            || overlap.saturating_mul(2) >= tile
            || !matches!(params["mode"].as_str(), Some("tiny" | "tiny-long" | "full"))
            || !matches!(params["attention"].as_str(), Some("sdpa" | "flash_attn"))
            || !params["sparse_ratio"]
                .as_f64()
                .is_some_and(|r| r.is_finite() && r > 0.0)
            || params["local_range"].as_u64().unwrap_or(0) == 0
            || !params["color_fix"].is_boolean()
        {
            return Err(PipelineError::InvalidParams("invalid FlashVSR+ parameters"));
        }
    }
    Ok(params)
}

pub(crate) fn video_artifact_validation(
    stage: Stage,
    params: &Map<String, Value>,
) -> Result<ArtifactValidation, PipelineError> {
    let dimensions = if stage == Stage::Upscaling {
        UpscaleSize::from_params(params)?.map(|size| (size.width, size.height))
    } else {
        None
    };
    Ok(ArtifactValidation::Media(ArtifactExpectation {
        dimensions,
        video_codec: Some("ffv1".into()),
        ..Default::default()
    }))
}

pub fn build_video_pipeline_job(spec: VideoPipelineJobSpec) -> Result<JobRequest, PipelineError> {
    let catalog = EngineCatalog::builtin()
        .map_err(|_| PipelineError::InvalidStagePlan("built-in Engine catalog unavailable"))?;
    build_video_pipeline_job_with_catalog(spec, &catalog)
}

/// Keep the same execution backend from validation through the final stage plan.
pub fn build_video_pipeline_job_with_catalog(
    spec: VideoPipelineJobSpec,
    catalog: &EngineCatalog,
) -> Result<JobRequest, PipelineError> {
    let order = spec.stage_order.stages();
    if order.is_empty() {
        return Err(PipelineError::InvalidStagePlan(
            "Stage Order must contain at least one video Stage",
        ));
    }
    if spec.stages.len() != order.len() {
        return Err(PipelineError::InvalidStagePlan(
            "stage specs must match Stage Order one-to-one",
        ));
    }

    let mut by_stage: HashMap<Stage, VideoStageSpec> = HashMap::with_capacity(spec.stages.len());
    for stage_spec in spec.stages {
        if !stage_spec.stage.is_video() {
            return Err(PipelineError::InvalidStagePlan(
                "video pipeline only accepts video Stages",
            ));
        }
        if stage_spec.engine_id.trim().is_empty() {
            return Err(PipelineError::InvalidStagePlan(
                "each Stage requires a non-empty Engine ID",
            ));
        }
        if let Some(entry) = catalog.get(&stage_spec.engine_id) {
            if entry.stage != stage_spec.stage {
                return Err(PipelineError::InvalidStagePlan(
                    "Engine does not match its Stage",
                ));
            }
        }
        if by_stage.insert(stage_spec.stage, stage_spec).is_some() {
            return Err(PipelineError::InvalidStagePlan(
                "duplicate Stage spec in pipeline",
            ));
        }
    }

    let mut ordered_stages = Vec::with_capacity(order.len());
    for &stage in order {
        let stage_spec = by_stage
            .remove(&stage)
            .ok_or(PipelineError::InvalidStagePlan(
                "missing Stage spec for Stage Order entry",
            ))?;
        let merged_params = resolve_video_params(
            catalog,
            &stage_spec.engine_id,
            spec.hardware_tier,
            &stage_spec.params,
        )?;

        let stage_id = stage_spec
            .stage_id
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| canonical_stage_id(stage).to_owned());
        let artifact_name = stage_spec
            .artifact_name
            .unwrap_or_else(|| PathBuf::from(format!("{}.mkv", stage_spec.engine_id)));
        let validation = match stage_spec.validation {
            Some(validation) => validation,
            None => video_artifact_validation(stage, &merged_params)?,
        };
        let backoff = OomBackoffPolicy::for_engine(&stage_spec.engine_id);

        ordered_stages.push(VideoStage {
            stage,
            stage_id,
            engine_id: stage_spec.engine_id,
            command: stage_spec.engine_command,
            artifact_name,
            params: merged_params,
            backoff,
            required_vram_mb: stage_spec.required_vram_mb,
            validation,
        });
    }

    let job = Job {
        id: spec.job_id,
        source_media: spec.source_media,
        clip_range: spec.clip_range,
        stage_order: spec.stage_order,
        output_directory: spec.output_directory,
        private_mode: spec.private_mode,
    };

    Ok(JobRequest {
        job,
        stages: ordered_stages,
        translation: None,
        stt: None,
        stt_translation: None,
        subtitle_output: None,
        priority: spec.priority,
    })
}

#[derive(Debug, Clone)]
pub struct SttEngineParams {
    pub engine_id: String,
    pub device: String,
    pub compute_type: String,
    pub language: String,
    pub model_id: String,
    pub vad_method: Option<String>,
    pub diarize: Option<bool>,
    pub dry_run_stt: bool,
    pub dry_run_delay_ms: Option<u64>,
}

impl SttEngineParams {
    pub fn kotoba_whisper() -> Self {
        Self {
            engine_id: STT_KOTOBA_WHISPER_ENGINE_ID.into(),
            device: "cuda".into(),
            compute_type: "float16".into(),
            language: "ja".into(),
            model_id: "kotoba-tech/kotoba-whisper-v2.0-faster".into(),
            vad_method: None,
            diarize: None,
            dry_run_stt: false,
            dry_run_delay_ms: None,
        }
    }

    pub fn kotoba_whisper_mps() -> Self {
        Self {
            device: "mps".into(),
            model_id: KOTOBA_MPS_MODEL_ID.into(),
            ..Self::kotoba_whisper()
        }
    }

    pub fn whisperx() -> Self {
        Self {
            engine_id: STT_WHISPERX_ENGINE_ID.into(),
            device: "auto".into(),
            compute_type: "float16".into(),
            language: "ja".into(),
            model_id: "large-v3".into(),
            vad_method: Some("silero".into()),
            diarize: Some(false),
            dry_run_stt: false,
            dry_run_delay_ms: None,
        }
    }

    pub fn whisperx_mps() -> Self {
        Self {
            device: "mps".into(),
            ..Self::whisperx()
        }
    }

    pub fn validate(&self) -> Result<(), PipelineError> {
        if !matches!(
            self.engine_id.as_str(),
            STT_KOTOBA_WHISPER_ENGINE_ID | STT_WHISPERX_ENGINE_ID
        ) {
            return Err(PipelineError::InvalidParams(
                "STT engine_id must be stt-kotoba-whisper or stt-whisperx",
            ));
        }
        if self.device == "mps" {
            let supported = match self.engine_id.as_str() {
                STT_KOTOBA_WHISPER_ENGINE_ID => {
                    self.model_id == KOTOBA_MPS_MODEL_ID
                        && self.language == "ja"
                        && self.vad_method.is_none()
                        && self.diarize.is_none()
                }
                STT_WHISPERX_ENGINE_ID => {
                    self.model_id == "large-v3"
                        && (self.language == "auto"
                            || ((2..=3).contains(&self.language.len())
                                && self.language.bytes().all(|b| b.is_ascii_lowercase())))
                        && self.vad_method.as_deref() == Some("silero")
                        && self.diarize == Some(false)
                }
                _ => false,
            };
            if !supported || self.compute_type != "float16" {
                return Err(PipelineError::InvalidParams(
                    "Apple MPS requires FP16 and either Japanese Kotoba-Whisper v2.0 or WhisperX large-v3 with a language code or auto, Silero and no diarization",
                ));
            }
        } else if !matches!(self.device.as_str(), "auto" | "cuda" | "cpu") {
            return Err(PipelineError::InvalidParams(
                "STT device must be auto, cuda or cpu",
            ));
        }
        if !matches!(
            self.compute_type.as_str(),
            "float16" | "int8" | "int8_float16" | "float32" | "default"
        ) {
            return Err(PipelineError::InvalidParams("STT compute_type is invalid"));
        }
        if self.language.trim().is_empty() {
            return Err(PipelineError::InvalidParams(
                "STT language must be non-empty",
            ));
        }
        if self.model_id.trim().is_empty() {
            return Err(PipelineError::InvalidParams(
                "STT model_id must be non-empty",
            ));
        }
        if self.engine_id == STT_WHISPERX_ENGINE_ID {
            if let Some(vad) = &self.vad_method {
                if !matches!(vad.as_str(), "silero" | "pyannote") {
                    return Err(PipelineError::InvalidParams(
                        "WhisperX vad_method must be silero or pyannote",
                    ));
                }
            }
        }
        if let Some(delay) = self.dry_run_delay_ms {
            if delay > 5000 {
                return Err(PipelineError::InvalidParams(
                    "STT dry_run_delay_ms must be <= 5000",
                ));
            }
        }
        Ok(())
    }

    pub fn to_ipc_params(&self) -> Result<Map<String, Value>, PipelineError> {
        self.validate()?;
        let mut params = Map::new();
        params.insert("device".into(), json!(self.device));
        params.insert("compute_type".into(), json!(self.compute_type));
        params.insert("language".into(), json!(self.language));
        params.insert("model_id".into(), json!(self.model_id));
        if let Some(vad) = &self.vad_method {
            params.insert("vad_method".into(), json!(vad));
        }
        if let Some(diarize) = self.diarize {
            params.insert("diarize".into(), json!(diarize));
        }
        params.insert("dry_run_stt".into(), json!(self.dry_run_stt));
        if let Some(delay) = self.dry_run_delay_ms {
            params.insert("dry_run_delay_ms".into(), json!(delay));
        }
        Ok(params)
    }
}

#[derive(Debug, Clone)]
pub struct SubtitleJobSpec {
    pub stt_command: EngineCommand,
    pub stt_params: SttEngineParams,
    pub translation: Option<SubtitleTranslationConfig>,
    pub output_options: SubtitleOutputOptions,
    pub required_vram_mb: u64,
}

impl SubtitleJobSpec {
    pub fn into_stt_stage(&self) -> Result<SttStageSpec, PipelineError> {
        let params = self.stt_params.to_ipc_params()?;
        Ok(SttStageSpec {
            stage_id: canonical_stage_id(Stage::SpeechRecognition).to_owned(),
            engine_id: self.stt_params.engine_id.clone(),
            command: self.stt_command.clone(),
            artifact_name: PathBuf::from(format!("{}.json", self.stt_params.engine_id)),
            params,
            required_vram_mb: self.required_vram_mb,
        })
    }
}

pub fn attach_subtitle_pipeline(
    mut request: JobRequest,
    subtitle_spec: SubtitleJobSpec,
) -> Result<JobRequest, PipelineError> {
    if request.translation.is_some() {
        return Err(PipelineError::InvalidStagePlan(
            "cannot attach STT pipeline to a Job that already has a fixed TranslationPlan",
        ));
    }
    let stt_stage = subtitle_spec.into_stt_stage()?;
    request.stt = Some(stt_stage);
    request.stt_translation = subtitle_spec.translation;
    request.subtitle_output = Some(subtitle_spec.output_options);
    Ok(request)
}

pub fn build_video_and_subtitle_pipeline_job(
    video_spec: VideoPipelineJobSpec,
    subtitle_spec: SubtitleJobSpec,
) -> Result<JobRequest, PipelineError> {
    let request = build_video_pipeline_job(video_spec)?;
    attach_subtitle_pipeline(request, subtitle_spec)
}

pub fn build_subtitle_only_job(
    job_id: String,
    source_media: SourceMedia,
    clip_range: Option<ClipRange>,
    output_directory: PathBuf,
    private_mode: PrivateMode,
    priority: i32,
    subtitle_spec: SubtitleJobSpec,
) -> Result<JobRequest, PipelineError> {
    let stt_stage = subtitle_spec.into_stt_stage()?;
    Ok(JobRequest {
        job: Job {
            id: job_id,
            source_media,
            clip_range,
            stage_order: StageOrder::new(Vec::new())?,
            output_directory,
            private_mode,
        },
        stages: Vec::new(),
        translation: None,
        stt: Some(stt_stage),
        stt_translation: subtitle_spec.translation,
        subtitle_output: Some(subtitle_spec.output_options),
        priority,
    })
}

#[derive(Debug, Clone)]
pub struct PreviewSampleRequest {
    pub source_media: SourceMedia,
    pub sample: PreviewSample,
    pub engine_command: EngineCommand,
    pub params: WatermarkLamaParams,
    pub private_mode: PrivateMode,
    pub frame_samples: usize,
}

#[derive(Debug, Clone)]
pub struct PreviewFramePair {
    pub timestamp_ms: u64,
    pub before_png: Vec<u8>,
    pub after_png: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct PreviewSampleResult {
    pub start_ms: u64,
    pub end_ms: u64,
    pub width: u32,
    pub height: u32,
    pub frames: Vec<PreviewFramePair>,
}

#[derive(Debug, Clone)]
pub struct WatermarkLamaJobSpec {
    pub job_id: String,
    pub source_media: SourceMedia,
    pub clip_range: Option<ClipRange>,
    pub output_directory: PathBuf,
    pub private_mode: PrivateMode,
    pub engine_command: EngineCommand,
    pub params: WatermarkLamaParams,
    pub priority: i32,
}

pub fn build_watermark_lama_job(spec: WatermarkLamaJobSpec) -> Result<JobRequest, PipelineError> {
    let ipc_params = spec.params.to_ipc_params()?;
    let job = Job {
        id: spec.job_id,
        source_media: spec.source_media,
        clip_range: spec.clip_range,
        stage_order: StageOrder::new(vec![Stage::WatermarkRemoval])?,
        output_directory: spec.output_directory,
        private_mode: spec.private_mode,
    };
    let stage = VideoStage {
        stage: Stage::WatermarkRemoval,
        stage_id: "watermark-removal".into(),
        engine_id: WATERMARK_LAMA_ENGINE_ID.into(),
        command: spec.engine_command,
        artifact_name: PathBuf::from("watermark-lama.mkv"),
        params: ipc_params,
        backoff: OomBackoffPolicy::default(),
        required_vram_mb: 0,
        validation: ArtifactValidation::Media(ArtifactExpectation {
            video_codec: Some("ffv1".into()),
            ..Default::default()
        }),
    };
    Ok(JobRequest {
        job,
        stages: vec![stage],
        translation: None,
        stt: None,
        stt_translation: None,
        subtitle_output: None,
        priority: spec.priority,
    })
}

#[allow(dead_code)]
pub(crate) async fn run_preview_sample(
    supervisor: &Supervisor,
    private_workspaces: &PrivateWorkspaces,
    media_tools: &MediaTools,
    request: PreviewSampleRequest,
    cancel: CancellationToken,
) -> Result<PreviewSampleResult, PipelineError> {
    let ipc_params = request.params.to_ipc_params()?;
    let range = request.sample.range();
    let mut workspace = private_workspaces.create()?;
    let preview_id = format!("preview-{}", Uuid::new_v4());
    let attempt = AttemptRequest {
        command: request.engine_command,
        job_id: preview_id,
        stage_id: "preview-watermark-lama".into(),
        spec: RunSpec {
            engine_id: WATERMARK_LAMA_ENGINE_ID.into(),
            attempt: NonZeroU32::MIN,
            source_media: request.source_media.clone(),
            output_path: PathBuf::from("preview.mkv"),
            clip_range: Some(range),
            private_mode: request.private_mode,
            params: ipc_params,
        },
        work_root: workspace.path().to_path_buf(),
        required_vram_mb: 0,
        validation: ArtifactValidation::Media(ArtifactExpectation {
            video_codec: Some("ffv1".into()),
            ..Default::default()
        }),
    };
    let report = supervisor.execute(attempt, cancel).await?;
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

    let source_path = request.source_media.path().to_path_buf();
    let after_path = artifact.path().to_path_buf();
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

fn preview_probe(tools: &MediaTools, after_path: &Path) -> MediaCommand {
    // Only inspect packets in the short FFV1 preview, never the whole source.
    let mut probe = tools.probe_command(after_path);
    probe.args.splice(
        0..0,
        ["-select_streams", "v:0", "-show_entries", "packet=pts_time"].map(Into::into),
    );
    probe
}

#[derive(Debug, PartialEq)]
struct PreviewPoint {
    timestamp_ms: u64,
    offset_ms: u64,
    skip_frames: usize,
}

fn preview_plan(
    probe: &[u8],
    range: ClipRange,
    frame_count: usize,
) -> Result<(MediaInfo, Vec<PreviewPoint>), MediaError> {
    let info = hinomo_media::parse_ffprobe(probe)?;
    let probe: Value = serde_json::from_slice(probe)?;
    let mut pts = Vec::new();
    if let Some(packets) = probe["packets"].as_array() {
        for packet in packets {
            let seconds = packet["pts_time"]
                .as_str()
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|s| s.is_finite() && *s >= 0.0)
                .ok_or(MediaError::InvalidTiming)?;
            let ms = (seconds * 1000.0).round() as u64;
            if ms < range.duration_ms() {
                pts.push(ms);
            }
        }
    }
    let points = frame_offsets(&info, range, frame_count, &pts)?;
    Ok((info, points))
}

fn frame_offsets(
    info: &MediaInfo,
    range: ClipRange,
    frame_count: usize,
    pts: &[u64],
) -> Result<Vec<PreviewPoint>, MediaError> {
    let rate = info.frame_rate;
    let numerator = u128::from(rate.numerator);
    let period = 1000 * u128::from(rate.denominator);
    let first_at = |ms: u64| (u128::from(ms) * numerator).div_ceil(period);
    let timestamp = |frame: u128| (frame * period / numerator) as u64;
    let first = first_at(range.start_ms());
    let in_range = first_at(range.end_ms()) - first;
    let available = if pts.is_empty() {
        // Some probes return only stream metadata.
        let encoded = (info.duration_seconds * f64::from(rate.numerator)
            / f64::from(rate.denominator))
        .round() as u128;
        encoded.min(in_range) as usize
    } else {
        pts.len()
    };
    if available == 0 {
        return Err(MediaError::InvalidTiming);
    }
    // Matroska rounds fractional frame times to milliseconds. For irregular
    // timestamps, match by ordinal starting at the clip's first decoded frame.
    let irregular = (available as u128) > in_range
        || pts
            .iter()
            .enumerate()
            .any(|(i, &ms)| ms.abs_diff(timestamp(i as u128)) > 1);
    let samples = frame_count.clamp(1, available);
    Ok((0..samples)
        .map(|index| {
            let offset = if samples == 1 {
                available / 2
            } else {
                ((available - 1) * index + (samples - 1) / 2) / (samples - 1)
            };
            let offset_ms = pts
                .get(offset)
                .copied()
                .unwrap_or_else(|| timestamp(offset as u128));
            PreviewPoint {
                timestamp_ms: if irregular {
                    range.start_ms() + offset_ms
                } else {
                    timestamp(first + offset as u128)
                },
                offset_ms,
                skip_frames: if irregular { offset } else { 0 },
            }
        })
        .collect())
}

impl PreviewPoint {
    fn before_command(
        &self,
        tools: &MediaTools,
        path: &Path,
        range: ClipRange,
    ) -> Result<MediaCommand, MediaError> {
        let seek = if self.skip_frames == 0 {
            self.timestamp_ms
        } else {
            range.start_ms()
        };
        tools.preview_frame_png_command(path, seek, self.skip_frames)
    }
}

async fn preview_bytes(
    command: MediaCommand,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, PipelineError> {
    let output = crate::supervisor::preview_output(command, cancel)
        .await?
        .ok_or(PipelineError::Cancelled)?;
    if !output.status.success() {
        return Err(MediaError::ToolFailed(output.status.code()).into());
    }
    Ok(output.stdout)
}

async fn preview_png(
    command: MediaCommand,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, PipelineError> {
    let bytes = preview_bytes(command, cancel).await?;
    Ok(MediaTools::validate_frame_png(bytes)?)
}

pub(crate) async fn extract_preview_pairs_cancellable(
    tools: &MediaTools,
    source_path: &Path,
    after_path: &Path,
    range: ClipRange,
    frame_count: usize,
    cancel: &CancellationToken,
) -> Result<PreviewSampleResult, PipelineError> {
    let probe = preview_bytes(preview_probe(tools, after_path), cancel).await?;
    let (info, points) = preview_plan(&probe, range, frame_count)?;
    let mut frames = Vec::with_capacity(points.len());
    for point in points {
        let before_png =
            preview_png(point.before_command(tools, source_path, range)?, cancel).await?;
        let after_png = preview_png(
            tools.frame_png_command(after_path, point.offset_ms)?,
            cancel,
        )
        .await?;
        frames.push(PreviewFramePair {
            timestamp_ms: point.timestamp_ms,
            before_png,
            after_png,
        });
    }
    if cancel.is_cancelled() {
        return Err(PipelineError::Cancelled);
    }
    Ok(PreviewSampleResult {
        start_ms: range.start_ms(),
        end_ms: range.end_ms(),
        width: info.width,
        height: info.height,
        frames,
    })
}

pub(crate) fn extract_preview_pairs(
    tools: &MediaTools,
    source_path: &Path,
    after_path: &Path,
    range: ClipRange,
    frame_count: usize,
) -> Result<PreviewSampleResult, PipelineError> {
    let probe = preview_probe(tools, after_path).output()?;
    let (after_info, points) = preview_plan(&probe.stdout, range, frame_count)?;
    let mut frames = Vec::with_capacity(points.len());
    // Standalone thumbnails can fall back to frame zero. A comparison must
    // fail if either seek misses, or it could silently compare unrelated frames.
    let png = |cmd: MediaCommand| MediaTools::validate_frame_png(cmd.output()?.stdout);
    for point in points {
        let before_png = png(point.before_command(tools, source_path, range)?)?;
        let after_png = png(tools.frame_png_command(after_path, point.offset_ms)?)?;
        frames.push(PreviewFramePair {
            timestamp_ms: point.timestamp_ms,
            before_png,
            after_png,
        });
    }
    Ok(PreviewSampleResult {
        start_ms: range.start_ms(),
        end_ms: range.end_ms(),
        width: after_info.width,
        height: after_info.height,
        frames,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upscale_output_survives_defaults_and_constrains_the_checkpoint() {
        let catalog = EngineCatalog::builtin().unwrap();
        let resolve = |value: Value| {
            resolve_video_params(
                &catalog,
                UPSCALE_TSPAN_ENGINE_ID,
                Some(HardwareTier::Gb8),
                value.as_object().unwrap(),
            )
        };
        assert_eq!(resolve(json!({})).unwrap()["scale"], 2);
        assert_eq!(resolve(json!({"scale":1.5})).unwrap()["scale"], 1.5);
        let params = resolve(json!({"output_size":{"width":1920,"height":1080}})).unwrap();
        let ArtifactValidation::Media(expected) =
            video_artifact_validation(Stage::Upscaling, &params).unwrap()
        else {
            panic!("expected a media checkpoint");
        };
        assert_eq!(expected.dimensions, Some((1920, 1080)));
        for invalid in [
            json!({"scale":2.5}),
            json!({"scale":"3"}),
            json!({"output_size":{"width":1920}}),
            json!({"output_size":{"width":0,"height":1080}}),
            json!({"output_size":{"width":1920,"height":1079}}),
        ] {
            assert!(matches!(
                resolve(invalid),
                Err(PipelineError::InvalidParams(_))
            ));
        }
    }

    #[test]
    fn preview_uses_packet_times_and_source_order_for_irregular_frames() {
        let probe = br#"{
            "streams":[{"codec_type":"video","codec_name":"ffv1","width":16,"height":16,"avg_frame_rate":"10/1"}],
            "format":{"duration":"1.055"},
            "packets":[{"pts_time":"0.000"},{"pts_time":"0.290"},{"pts_time":"0.430"},{"pts_time":"1.022"}]
        }"#;
        let range = ClipRange::new(1500, 2555).unwrap();
        let (_, points) = preview_plan(probe, range, 3).unwrap();
        assert_eq!(points.len(), 3);
        assert_eq!(points[1].offset_ms, 430);
        let last = &points[2];
        assert_eq!(last.timestamp_ms, 2522);
        assert_eq!(last.offset_ms, 1022);
        let cmd = last
            .before_command(&MediaTools::default(), Path::new("source.mkv"), range)
            .unwrap();
        let args: Vec<_> = cmd.args.iter().map(|arg| arg.to_str().unwrap()).collect();
        assert!(args.windows(2).any(|pair| pair == ["-ss", "1.500"]));
        assert!(args
            .windows(2)
            .any(|pair| pair == ["-vf", "trim=start_frame=3"]));
    }

    #[test]
    fn preview_offsets_follow_actual_frame_intervals() {
        let mut info = hinomo_media::MediaInfo {
            width: 16,
            height: 16,
            frame_rate: hinomo_media::FrameRate {
                numerator: 1,
                denominator: 1,
            },
            duration_seconds: 1.0,
            video_codec: "ffv1".into(),
            audio_codecs: vec![],
            subtitle_codecs: vec![],
        };
        let offsets = |info: &MediaInfo, range, count| {
            frame_offsets(info, range, count, &[])
                .unwrap()
                .into_iter()
                .map(|p| (p.timestamp_ms, p.offset_ms))
                .collect::<Vec<_>>()
        };
        let range = ClipRange::new(1000, 2000).unwrap();
        for (fps, last_ms) in [(1, 0), (2, 500), (3, 666), (4, 750)] {
            info.frame_rate.numerator = fps;
            let offsets = offsets(&info, range, 5);
            assert_eq!(offsets.len(), fps as usize);
            assert_eq!(offsets[0], (1000, 0));
            assert_eq!(offsets.last(), Some(&(1000 + last_ms, last_ms)));
        }
        assert_eq!(offsets(&info, range, 1), [(1500, 500)]);
        info.frame_rate = hinomo_media::FrameRate {
            numerator: 30000,
            denominator: 1001,
        };
        info.duration_seconds = 1.001;
        let range = ClipRange::new(1001, 2002).unwrap();
        assert_eq!(offsets(&info, range, 2), [(1001, 0), (1968, 967)]);
    }

    #[tokio::test]
    async fn preview_pairs_match_last_frame_of_nonzero_low_fps_clip() {
        let tools = MediaTools::default();
        if tools.probe_version().is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.y4m");
        let after = dir.path().join("after.y4m");
        // Uncompressed, distinct frames. The first PTS at or after 1.1s is 1.25s.
        let write_frames = |path: &Path, indices: std::ops::Range<u8>| {
            let mut video = b"YUV4MPEG2 W16 H16 F4:1 Ip A1:1 C420jpeg\n".to_vec();
            for i in indices {
                video.extend_from_slice(b"FRAME\n");
                video.extend_from_slice(&[20 + 10 * i; 256]);
                video.extend_from_slice(&[128; 128]);
            }
            std::fs::write(path, video).unwrap();
        };
        write_frames(&source, 0..12);
        write_frames(&after, 5..9);
        let range = ClipRange::new(1100, 2100).unwrap();
        let sync = extract_preview_pairs(&tools, &source, &after, range, 2).unwrap();
        let cancel = CancellationToken::new();
        let cancellable =
            extract_preview_pairs_cancellable(&tools, &source, &after, range, 2, &cancel)
                .await
                .unwrap();
        for result in [sync, cancellable] {
            let frames = result.frames;
            assert_eq!(frames.len(), 2);
            assert_eq!(frames[0].timestamp_ms, 1250);
            assert_eq!(frames[1].timestamp_ms, 2000);
            assert_ne!(frames[0].after_png, frames[1].after_png);
            for frame in frames {
                assert_eq!(frame.before_png, frame.after_png);
            }
        }
        // A truncated source must not replace the missing last frame with frame zero.
        write_frames(&source, 0..8);
        assert!(extract_preview_pairs(&tools, &source, &after, range, 2).is_err());
        assert!(
            extract_preview_pairs_cancellable(&tools, &source, &after, range, 2, &cancel)
                .await
                .is_err()
        );
    }

    #[test]
    fn apple_diffueraser_uses_its_temporal_preset_with_external_weights() {
        let catalog = EngineCatalog::for_backend(crate::catalog::ComputeBackend::AppleMps).unwrap();
        let resolve = |opts: Value| {
            resolve_video_params(
                &catalog,
                WATERMARK_DIFFUERASER_ENGINE_ID,
                Some(HardwareTier::Below8Gb),
                opts.as_object().unwrap(),
            )
        };
        let params = resolve(json!({
            "mask_regions":[[0.25, 0.3, 0.2, 0.1]], "model_path":"/models/video", "allow_download":false
        })).unwrap();
        assert_eq!(params["device"], "mps");
        assert_eq!(params["crop_padding"], 0);
        assert_eq!(params["chunk_frames"], 22);
        assert_eq!(params["max_img_size"], 512);
        assert_eq!(params["num_inference_steps"], 2);
        assert_eq!(params["model_path"], "/models/video");
        assert_eq!(params["allow_download"], false);
        assert_eq!(resolve(Value::Object(params.clone())).unwrap(), params);
        for invalid in [
            json!({"chunk_frames":16}),
            json!({"max_img_size":960}),
            json!({"device":"cpu"}),
            json!({"num_inference_steps":4}),
            json!({"crop_padding":64}),
            json!({"dry_run_inpaint":true}),
        ] {
            assert!(resolve(invalid).is_err());
        }
    }

    #[test]
    fn apple_ltx_keeps_single_pass_and_rejects_cuda_or_checkpoint_options() {
        let catalog = EngineCatalog::for_backend(crate::catalog::ComputeBackend::AppleMps).unwrap();
        let resolve = |options: Value| {
            resolve_video_params(
                &catalog,
                MOSAIC_KUKKIRI_LTX_ENGINE_ID,
                Some(HardwareTier::Below8Gb),
                options.as_object().unwrap(),
            )
        };
        let params =
            resolve(json!({"staged_mode":"auto", "allow_download":false, "sensitivity":"medium"}))
                .unwrap();
        assert_eq!(params["staged_mode"], "single");
        assert_eq!(params["staged_passes"], 1);
        assert_eq!(params["allow_download"], false);
        assert_eq!(params["sensitivity"], "medium");
        assert_eq!(
            resolve(json!({"skip_check":true})).unwrap()["skip_check"],
            true
        );
        assert!(!params.contains_key("min_free_vram_mb"));
        assert_eq!(resolve(Value::Object(params.clone())).unwrap(), params);
        for invalid in [
            json!({"staged_mode":"staged"}),
            json!({"staged_passes":3}),
            json!({"min_free_vram_mb":7680}),
            json!({"device":"cuda"}),
            json!({"dry_run_restore":true}),
            json!({"skip_check":"true"}),
            json!({"model":"kiyo-v4"}),
            json!({"resume_job_dir":"old"}),
            json!({"allow_download":"false"}),
            json!({"sensitivity":"invalid"}),
        ] {
            assert!(resolve(invalid).is_err());
        }
    }

    #[test]
    fn apple_custom_output_is_limited_to_tspan() {
        let catalog = EngineCatalog::for_backend(crate::catalog::ComputeBackend::AppleMps).unwrap();
        for options in [
            json!({"output_size":{"width":1920,"height":1080}}),
            json!({"scale":1.5}),
            json!({"scale":3}),
            json!({"scale":4}),
        ] {
            let resolve =
                |id| resolve_video_params(&catalog, id, None, options.as_object().unwrap());
            let params = resolve(UPSCALE_TSPAN_ENGINE_ID).unwrap();
            for (key, value) in options.as_object().unwrap() {
                assert_eq!(&params[key], value);
            }
            assert!(resolve(UPSCALE_FLASHVSR_PLUS_ENGINE_ID).is_err());
            assert!(resolve(UPSCALE_SEEDVR2_3B_ENGINE_ID).is_err());
        }
    }

    #[test]
    fn apple_seedvr2_keeps_verified_limits_even_with_a_saved_cuda_tier() {
        let catalog = EngineCatalog::for_backend(crate::catalog::ComputeBackend::AppleMps).unwrap();
        for id in [UPSCALE_SEEDVR2_3B_ENGINE_ID, UPSCALE_SEEDVR2_7B_ENGINE_ID] {
            let resolve = |options: &Map<String, Value>| {
                resolve_video_params(&catalog, id, Some(HardwareTier::Below8Gb), options)
            };
            let params = resolve(&Map::new()).unwrap();
            for (key, expected) in [
                ("precision", json!("fp16")),
                ("attention", json!("sdpa")),
                ("device", json!("mps")),
                ("color_correction", json!("none")),
                ("batch_size", json!(1)),
                ("blocks_to_swap", json!(0)),
                ("vae_encode_tile_size", json!(128)),
                ("vae_decode_tile_size", json!(128)),
                ("vae_overlap", json!(32)),
                ("scale", json!(2)),
            ] {
                assert_eq!(params[key], expected, "{key}");
            }
            assert!(!params.contains_key("hardware_tier_gb"));
            assert_eq!(resolve(&params).unwrap(), params);
            for (key, value) in [
                ("precision", json!("fp8")),
                ("attention", json!("flash_attn")),
                ("device", json!("cpu")),
                ("scale", json!(4)),
                ("batch_size", json!(5)),
                ("blocks_to_swap", json!(8)),
                ("vae_decode_tile_size", json!(512)),
            ] {
                let mut options = Map::new();
                options.insert(key.into(), value);
                assert!(resolve(&options).is_err(), "{key}");
            }
        }
    }

    #[test]
    fn apple_flashvsr_accepts_only_the_verified_turbo_settings() {
        let catalog = EngineCatalog::for_backend(crate::catalog::ComputeBackend::AppleMps).unwrap();
        let resolve = |options: Value| {
            resolve_video_params(
                &catalog,
                UPSCALE_FLASHVSR_PLUS_ENGINE_ID,
                None,
                options.as_object().unwrap(),
            )
        };
        let submitted = json!({
            "mode":"tiny", "attention":"sdpa", "scale":2, "tile_size":128, "tile_overlap":8,
            "sparse_ratio":2.0, "local_range":11, "color_fix":true, "dry_run_upscale":false
        });
        assert_eq!(resolve(submitted).unwrap(), resolve(json!({})).unwrap());
        let mut saved = resolve(json!({})).unwrap();
        saved.insert("color_fix".into(), json!(false));
        assert_eq!(resolve(Value::Object(saved.clone())).unwrap(), saved);
        for invalid in [
            json!({"mode":"full"}),
            json!({"mode":"tiny-long"}),
            json!({"scale":4}),
            json!({"attention":"flash_attn"}),
            json!({"color_fix":"false"}),
            json!({"color_fix":0}),
            json!({"tile_size":512}),
            json!({"sparse_ratio":0.5}),
            json!({"device":"cpu"}),
        ] {
            assert!(resolve(invalid).is_err());
        }
    }

    #[test]
    fn apple_speech_supports_multilingual_whisperx_and_japanese_kotoba() {
        for mut params in [
            SttEngineParams::kotoba_whisper_mps(),
            SttEngineParams::whisperx_mps(),
        ] {
            let ipc = params.to_ipc_params().unwrap();
            assert_eq!(ipc["device"], "mps");
            assert_eq!(ipc["language"], "ja");
            assert_eq!(ipc["compute_type"], "float16");
            for lang in ["en", "ko", "zh", "de", "yue", "auto"] {
                params.language = lang.into();
                if params.engine_id == STT_WHISPERX_ENGINE_ID {
                    assert_eq!(params.to_ipc_params().unwrap()["language"], lang);
                } else {
                    assert!(params.validate().is_err());
                }
            }
            for invalid in ["", "EN!", "../ja", "auto ", "unknown"] {
                params.language = invalid.into();
                assert!(params.validate().is_err());
            }
            params.language = "ja".into();
            params.compute_type = "float32".into();
            assert!(params.validate().is_err());
        }
        let mut whisperx = SttEngineParams::whisperx_mps();
        whisperx.vad_method = Some("pyannote".into());
        assert!(whisperx.validate().is_err());
        whisperx.vad_method = Some("silero".into());
        whisperx.diarize = Some(true);
        assert!(whisperx.validate().is_err());
        whisperx.diarize = Some(false);
        whisperx.model_id = "unverified".into();
        assert!(whisperx.validate().is_err());
    }

    #[test]
    fn minor_2_mask_regions_enforce_normalized_fit_bounds() {
        let valid = WatermarkLamaParams {
            mask_regions: vec![[0.7, 0.7, 0.3, 0.3], [0.0, 0.0, 1.0, 1.0]],
            crop_padding: 64,
            dry_run_inpaint: false,
        };
        assert!(valid.validate().is_ok());

        for bad in [
            [0.8, 0.1, 0.3, 0.2],
            [0.1, 0.8, 0.2, 0.3],
            [1.0, 0.0, 0.01, 0.1],
            [0.0, 1.0, 0.1, 0.01],
        ] {
            let params = WatermarkLamaParams {
                mask_regions: vec![bad],
                crop_padding: 64,
                dry_run_inpaint: false,
            };
            assert!(
                matches!(params.validate(), Err(PipelineError::InvalidMaskRegions)),
                "{bad:?} should be rejected"
            );
        }
    }
}
