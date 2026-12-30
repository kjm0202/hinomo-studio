use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DomainError {
    #[error("Clip Range must have an end after its start")]
    InvalidClipRange,
    #[error("Stage Order may contain each video Stage at most once")]
    InvalidStageOrder,
    #[error("Preview Sample must be between 1 and 5 seconds")]
    InvalidPreviewSample,
    #[error("Source Media and output paths must be distinct and nonempty")]
    InvalidMediaPaths,
    #[error("Mask Region must have positive dimensions and fit within pixel coordinates")]
    InvalidMaskRegion,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "PathBuf")]
pub struct SourceMedia(PathBuf);

impl SourceMedia {
    pub fn new(path: impl Into<PathBuf>) -> Result<Self, DomainError> {
        let path = path.into();
        if path.as_os_str().is_empty() {
            return Err(DomainError::InvalidMediaPaths);
        }
        Ok(Self(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl TryFrom<PathBuf> for SourceMedia {
    type Error = DomainError;

    fn try_from(path: PathBuf) -> Result<Self, Self::Error> {
        Self::new(path)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "ClipRangeFields")]
pub struct ClipRange {
    start_ms: u64,
    end_ms: u64,
}

#[derive(Deserialize)]
struct ClipRangeFields {
    start_ms: u64,
    end_ms: u64,
}

impl TryFrom<ClipRangeFields> for ClipRange {
    type Error = DomainError;

    fn try_from(fields: ClipRangeFields) -> Result<Self, Self::Error> {
        Self::new(fields.start_ms, fields.end_ms)
    }
}

impl ClipRange {
    pub fn new(start_ms: u64, end_ms: u64) -> Result<Self, DomainError> {
        if end_ms <= start_ms {
            return Err(DomainError::InvalidClipRange);
        }
        Ok(Self { start_ms, end_ms })
    }

    pub fn start_ms(self) -> u64 {
        self.start_ms
    }

    pub fn end_ms(self) -> u64 {
        self.end_ms
    }

    pub fn duration_ms(self) -> u64 {
        self.end_ms - self.start_ms
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    WatermarkRemoval,
    MosaicRestoration,
    Upscaling,
    SpeechRecognition,
    SubtitleTranslation,
}

impl Stage {
    pub fn is_video(self) -> bool {
        matches!(
            self,
            Self::WatermarkRemoval | Self::MosaicRestoration | Self::Upscaling
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<Stage>", into = "Vec<Stage>")]
pub struct StageOrder(Vec<Stage>);

impl Default for StageOrder {
    fn default() -> Self {
        Self(vec![
            Stage::WatermarkRemoval,
            Stage::MosaicRestoration,
            Stage::Upscaling,
        ])
    }
}

impl StageOrder {
    pub fn new(stages: Vec<Stage>) -> Result<Self, DomainError> {
        for (index, stage) in stages.iter().enumerate() {
            if !stage.is_video() || stages[..index].contains(stage) {
                return Err(DomainError::InvalidStageOrder);
            }
        }
        Ok(Self(stages))
    }

    pub fn stages(&self) -> &[Stage] {
        &self.0
    }
}

impl TryFrom<Vec<Stage>> for StageOrder {
    type Error = DomainError;

    fn try_from(stages: Vec<Stage>) -> Result<Self, Self::Error> {
        Self::new(stages)
    }
}

impl From<StageOrder> for Vec<Stage> {
    fn from(order: StageOrder) -> Self {
        order.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Engine {
    pub id: String,
    pub stage: Stage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub source_media: SourceMedia,
    pub clip_range: Option<ClipRange>,
    pub stage_order: StageOrder,
    pub output_directory: PathBuf,
    pub private_mode: PrivateMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkpoint {
    pub stage: Stage,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputArtifactKind {
    Video,
    SubtitleTrack,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputArtifact {
    pub kind: OutputArtifactKind,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "MaskRegionFields")]
pub struct MaskRegion {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

#[derive(Deserialize)]
struct MaskRegionFields {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

impl TryFrom<MaskRegionFields> for MaskRegion {
    type Error = DomainError;

    fn try_from(fields: MaskRegionFields) -> Result<Self, Self::Error> {
        Self::new(fields.x, fields.y, fields.width, fields.height)
    }
}

impl MaskRegion {
    pub fn new(x: u32, y: u32, width: u32, height: u32) -> Result<Self, DomainError> {
        if width == 0
            || height == 0
            || x.checked_add(width).is_none()
            || y.checked_add(height).is_none()
        {
            return Err(DomainError::InvalidMaskRegion);
        }
        Ok(Self {
            x,
            y,
            width,
            height,
        })
    }

    pub fn fits(self, width: u32, height: u32) -> bool {
        self.x + self.width <= width && self.y + self.height <= height
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaskPreset {
    pub name: String,
    pub regions: Vec<MaskRegion>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "ClipRange", into = "ClipRange")]
pub struct PreviewSample(ClipRange);

impl PreviewSample {
    pub fn new(range: ClipRange) -> Result<Self, DomainError> {
        if !(1000..=5000).contains(&range.duration_ms()) {
            return Err(DomainError::InvalidPreviewSample);
        }
        Ok(Self(range))
    }

    pub fn range(self) -> ClipRange {
        self.0
    }
}

impl TryFrom<ClipRange> for PreviewSample {
    type Error = DomainError;

    fn try_from(range: ClipRange) -> Result<Self, Self::Error> {
        Self::new(range)
    }
}

impl From<PreviewSample> for ClipRange {
    fn from(sample: PreviewSample) -> Self {
        sample.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleCue {
    pub range: ClipRange,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleTrack {
    pub language: String,
    pub cues: Vec<SubtitleCue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleOutputOptions {
    pub write_srt: bool,
    pub dual_subtitles: bool,
    pub soft_mux: bool,
    pub target_language: String,
}

impl Default for SubtitleOutputOptions {
    fn default() -> Self {
        Self {
            write_srt: true,
            dual_subtitles: false,
            soft_mux: false,
            target_language: "ko".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslationLocation {
    Local,
    Remote,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslationProfile {
    pub name: String,
    pub provider: String,
    pub location: TranslationLocation,
    pub fallback_priority: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermEntry {
    pub source: String,
    pub target: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermDictionary {
    pub entries: Vec<TermEntry>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PrivateMode(pub bool);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckpointMode {
    #[default]
    LosslessFfv1,
    NearLosslessNvenc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HardwareTier {
    Below8Gb,
    Gb8,
    Gb12,
    Gb16,
    Gb24Plus,
}

impl HardwareTier {
    pub fn from_vram_mb(available_mb: u64) -> Self {
        match available_mb {
            0..=7999 => Self::Below8Gb,
            8000..=11999 => Self::Gb8,
            12000..=15999 => Self::Gb12,
            16000..=23999 => Self::Gb16,
            _ => Self::Gb24Plus,
        }
    }

    pub fn recommended_params(self, engine_id: &str) -> serde_json::Map<String, serde_json::Value> {
        recommended_params(engine_id, self)
    }
}

pub fn recommended_params(
    engine_id: &str,
    tier: HardwareTier,
) -> serde_json::Map<String, serde_json::Value> {
    let mut params = serde_json::Map::new();
    match engine_id {
        "watermark-lama" => {
            let crop_padding = match tier {
                HardwareTier::Below8Gb | HardwareTier::Gb8 => 32,
                HardwareTier::Gb12 | HardwareTier::Gb16 | HardwareTier::Gb24Plus => 64,
            };
            params.insert("crop_padding".into(), serde_json::json!(crop_padding));
        }
        "watermark-propainterx" => {
            let (neighbor, length, padding) = match tier {
                HardwareTier::Below8Gb | HardwareTier::Gb8 => (6, 40, 32),
                HardwareTier::Gb12 => (8, 60, 64),
                _ => (10, 80, 64),
            };
            params.extend(serde_json::json!({"neighbor_length":neighbor,"ref_stride":10,"subvideo_length":length,"raft_iter":20,"mask_dilation":4,"fp16":true,"crop_padding":padding}).as_object().unwrap().clone());
        }
        "upscale-flashvsr-plus" => {
            let tile = match tier {
                HardwareTier::Below8Gb | HardwareTier::Gb8 => 256,
                HardwareTier::Gb12 => 384,
                _ => 512,
            };
            params.extend(serde_json::json!({"scale":2,"attention":"sdpa","mode":"tiny","tile_size":tile,"tile_overlap":64,"sparse_ratio":2.0,"local_range":11,"color_fix":true}).as_object().unwrap().clone());
        }
        "watermark-diffueraser" => {
            let (crop_padding, chunk_frames, max_img_size) = match tier {
                HardwareTier::Below8Gb | HardwareTier::Gb8 => (32u32, 8u32, 720u32),
                HardwareTier::Gb12 => (64, 12, 840),
                HardwareTier::Gb16 => (64, 16, 960),
                HardwareTier::Gb24Plus => (64, 24, 1280),
            };
            params.insert("crop_padding".into(), serde_json::json!(crop_padding));
            params.insert("chunk_frames".into(), serde_json::json!(chunk_frames));
            params.insert("max_img_size".into(), serde_json::json!(max_img_size));
            params.insert("num_inference_steps".into(), serde_json::json!(2));
        }
        "mosaic-kukkiri-kiyo-v4" => {
            params.insert("model".into(), serde_json::json!("kiyo-v4"));
            params.insert("sensitivity".into(), serde_json::json!("high"));
        }
        "mosaic-kukkiri-kiyo-ltx-v12" => {
            let staged_mode = match tier {
                HardwareTier::Below8Gb
                | HardwareTier::Gb8
                | HardwareTier::Gb12
                | HardwareTier::Gb16 => "auto",
                HardwareTier::Gb24Plus => "single",
            };
            params.insert("model".into(), serde_json::json!("kiyo-ltx-v1.2"));
            params.insert("sensitivity".into(), serde_json::json!("high"));
            params.insert("staged_passes".into(), serde_json::json!(3));
            params.insert("staged_mode".into(), serde_json::json!(staged_mode));
        }
        "upscale-tspan" => {
            let tile_size = match tier {
                HardwareTier::Below8Gb | HardwareTier::Gb8 => 256,
                HardwareTier::Gb12 => 384,
                HardwareTier::Gb16 => 512,
                HardwareTier::Gb24Plus => 768,
            };
            params.insert("scale".into(), serde_json::json!(2));
            params.insert("tile_size".into(), serde_json::json!(tile_size));
            params.insert("tile_overlap".into(), serde_json::json!(32));
        }
        "upscale-seedvr2-3b" => {
            let (tile, overlap, batch, swap) = match tier {
                HardwareTier::Below8Gb | HardwareTier::Gb8 => (256u32, 32u32, 1u32, 16u32),
                HardwareTier::Gb12 => (384, 48, 1, 8),
                HardwareTier::Gb16 => (512, 64, 5, 0),
                HardwareTier::Gb24Plus => (768, 64, 9, 0),
            };
            params.insert("precision".into(), serde_json::json!("fp8"));
            params.insert("attention".into(), serde_json::json!("sdpa"));
            params.insert("color_correction".into(), serde_json::json!("lab"));
            params.insert("scale".into(), serde_json::json!(2));
            params.insert("vae_encode_tile_size".into(), serde_json::json!(tile));
            params.insert(
                "vae_decode_tile_size".into(),
                serde_json::json!(tile.min(512)),
            );
            params.insert("vae_overlap".into(), serde_json::json!(overlap));
            params.insert("batch_size".into(), serde_json::json!(batch));
            params.insert("blocks_to_swap".into(), serde_json::json!(swap));
            params.insert("batch_constraint".into(), serde_json::json!("4n+1"));
        }
        "upscale-seedvr2-7b" => {
            let (tile, overlap, batch, swap) = match tier {
                HardwareTier::Below8Gb | HardwareTier::Gb8 | HardwareTier::Gb12 => {
                    (256u32, 32u32, 1u32, 24u32)
                }
                HardwareTier::Gb16 => (512, 64, 1, 16),
                HardwareTier::Gb24Plus => (512, 64, 5, 0),
            };
            params.insert("precision".into(), serde_json::json!("fp8"));
            params.insert("attention".into(), serde_json::json!("sdpa"));
            params.insert("color_correction".into(), serde_json::json!("lab"));
            params.insert("scale".into(), serde_json::json!(2));
            params.insert("vae_encode_tile_size".into(), serde_json::json!(tile));
            params.insert("vae_decode_tile_size".into(), serde_json::json!(tile));
            params.insert("vae_overlap".into(), serde_json::json!(overlap));
            params.insert("batch_size".into(), serde_json::json!(batch));
            params.insert("blocks_to_swap".into(), serde_json::json!(swap));
            params.insert("batch_constraint".into(), serde_json::json!("4n+1"));
        }
        _ => {}
    }
    params
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OomParameters {
    pub tile_size: Option<u32>,
    pub vae_encode_tile_size: Option<u32>,
    pub vae_decode_tile_size: Option<u32>,
    pub batch_size: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocks_to_swap: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunk_frames: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_img_size: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged_mode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OomBackoffDelta {
    pub before: OomParameters,
    pub after: OomParameters,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BatchConstraint {
    #[default]
    Any,
    FourNPlusOne,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OomDecision {
    Retry(OomBackoffDelta),
    Fail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OomBackoffPolicy {
    pub batch_constraint: BatchConstraint,
    pub min_tile_size: u32,
    pub swap_step: u32,
    pub max_blocks_to_swap: u32,
    pub swap_before_tiling: bool,
    pub min_chunk_frames: Option<u32>,
    pub min_img_size: Option<u32>,
    pub enable_staged_backoff: bool,
}

impl Default for OomBackoffPolicy {
    fn default() -> Self {
        Self {
            batch_constraint: BatchConstraint::Any,
            min_tile_size: 1,
            swap_step: 0,
            max_blocks_to_swap: 0,
            swap_before_tiling: false,
            min_chunk_frames: None,
            min_img_size: None,
            enable_staged_backoff: false,
        }
    }
}

impl OomBackoffPolicy {
    pub fn for_engine(engine_id: &str) -> Self {
        match engine_id {
            "upscale-tspan" => Self {
                batch_constraint: BatchConstraint::Any,
                min_tile_size: 64,
                ..Self::default()
            },
            "upscale-seedvr2-3b" | "upscale-seedvr2-7b" => Self {
                batch_constraint: BatchConstraint::FourNPlusOne,
                min_tile_size: 256,
                swap_step: 8,
                max_blocks_to_swap: 32,
                swap_before_tiling: engine_id == "upscale-seedvr2-7b",
                ..Self::default()
            },
            "watermark-diffueraser" => Self {
                min_chunk_frames: Some(4),
                min_img_size: Some(512),
                ..Self::default()
            },
            "mosaic-kukkiri-kiyo-ltx-v12" => Self {
                enable_staged_backoff: true,
                ..Self::default()
            },
            _ => Self::default(),
        }
    }

    pub fn with_engine_floor(mut self, engine_id: &str) -> Self {
        let floor = Self::for_engine(engine_id);
        self.min_tile_size = self.min_tile_size.max(floor.min_tile_size);
        if floor.batch_constraint == BatchConstraint::FourNPlusOne {
            self.batch_constraint = BatchConstraint::FourNPlusOne;
        }
        self.swap_step = self.swap_step.max(floor.swap_step);
        self.max_blocks_to_swap = self.max_blocks_to_swap.max(floor.max_blocks_to_swap);
        self.swap_before_tiling |= floor.swap_before_tiling;
        if let Some(min_chunk) = floor.min_chunk_frames {
            self.min_chunk_frames = Some(
                self.min_chunk_frames
                    .map_or(min_chunk, |v| v.max(min_chunk)),
            );
        }
        if let Some(min_img) = floor.min_img_size {
            self.min_img_size = Some(self.min_img_size.map_or(min_img, |v| v.max(min_img)));
        }
        if floor.enable_staged_backoff {
            self.enable_staged_backoff = true;
        }
        self
    }

    pub fn with_min_tile_size(mut self, min_tile_size: u32) -> Self {
        self.min_tile_size = min_tile_size.max(1);
        self
    }

    pub fn effective_params(
        defaults: &serde_json::Map<String, serde_json::Value>,
        specified: &serde_json::Map<String, serde_json::Value>,
    ) -> serde_json::Map<String, serde_json::Value> {
        let mut effective = defaults.clone();
        effective.extend(specified.clone());
        effective
    }

    pub fn with_effective_constraint(
        mut self,
        params: &serde_json::Map<String, serde_json::Value>,
    ) -> Self {
        if params
            .get("batch_constraint")
            .and_then(serde_json::Value::as_str)
            == Some("4n+1")
        {
            self.batch_constraint = BatchConstraint::FourNPlusOne;
        }
        self
    }

    /// Prefer moving weights to RAM over shrinking VAE tiles. The last
    /// fallback bounds tile scratch space once the swap budget is exhausted.
    fn after_seed7b_oom(self, attempt: u32, params: OomParameters) -> OomDecision {
        if !(1..=4).contains(&attempt) {
            return OomDecision::Fail;
        }
        let mut after = params.clone();
        let blocks = params.blocks_to_swap.unwrap_or(16);
        let next = [16, 24, 32]
            .into_iter()
            .find(|&n| n > blocks && n <= self.max_blocks_to_swap);
        if params.batch_size.unwrap_or(1) > 1 {
            after.batch_size = Some(1);
        }
        if let Some(n) = next {
            after.blocks_to_swap = Some(n);
        } else {
            let shrink = |tile: u32| tile.min(self.min_tile_size.max(256));
            after.vae_encode_tile_size = params.vae_encode_tile_size.map(shrink);
            after.vae_decode_tile_size = params.vae_decode_tile_size.map(shrink);
        }
        if after == params {
            return OomDecision::Fail;
        }
        OomDecision::Retry(OomBackoffDelta {
            before: params,
            after,
        })
    }

    pub fn after_oom(self, attempt: u32, params: OomParameters) -> OomDecision {
        if self.swap_before_tiling {
            return self.after_seed7b_oom(attempt, params);
        }
        if attempt != 1 {
            return OomDecision::Fail;
        }
        let min_tile = self.min_tile_size.max(1);
        let halve_tile = |value: u32| {
            if value > min_tile {
                (value / 2).max(min_tile)
            } else {
                value
            }
        };
        let batch_size = params.batch_size.map(|value| match self.batch_constraint {
            BatchConstraint::Any => {
                if value > 1 {
                    value / 2
                } else {
                    value
                }
            }
            BatchConstraint::FourNPlusOne => {
                if value > 1 {
                    1 + ((value - 2) / 4) * 4
                } else {
                    value
                }
            }
        });
        let blocks_to_swap = params.blocks_to_swap.map(|value| {
            if self.swap_step > 0 && value < self.max_blocks_to_swap {
                value
                    .saturating_add(self.swap_step)
                    .min(self.max_blocks_to_swap)
            } else {
                value
            }
        });
        let chunk_frames = params
            .chunk_frames
            .map(|value| match self.min_chunk_frames {
                Some(min_chunk) if value > min_chunk => (value / 2).max(min_chunk),
                _ => value,
            });
        let max_img_size = params.max_img_size.map(|value| match self.min_img_size {
            Some(min_img) if value > min_img => (value.saturating_mul(3) / 4).max(min_img),
            _ => value,
        });
        let staged_mode = params.staged_mode.clone().map(|mode| {
            if self.enable_staged_backoff && matches!(mode.as_str(), "single" | "auto") {
                "staged".to_owned()
            } else {
                mode
            }
        });
        let after = OomParameters {
            tile_size: params.tile_size.map(halve_tile),
            vae_encode_tile_size: params.vae_encode_tile_size.map(halve_tile),
            vae_decode_tile_size: params.vae_decode_tile_size.map(halve_tile),
            batch_size,
            blocks_to_swap,
            chunk_frames,
            max_img_size,
            staged_mode,
        };
        if after == params {
            OomDecision::Fail
        } else {
            OomDecision::Retry(OomBackoffDelta {
                before: params,
                after,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_stage_order_and_user_reordering() {
        assert_eq!(
            StageOrder::default().stages(),
            &[
                Stage::WatermarkRemoval,
                Stage::MosaicRestoration,
                Stage::Upscaling
            ]
        );
        let stages = vec![Stage::Upscaling, Stage::WatermarkRemoval];
        assert_eq!(StageOrder::new(stages.clone()).unwrap().stages(), stages);
        assert!(StageOrder::new(vec![Stage::Upscaling; 2]).is_err());
        assert!(StageOrder::new(vec![Stage::SpeechRecognition]).is_err());
        assert!(serde_json::from_str::<StageOrder>(r#"["upscaling","upscaling"]"#).is_err());
    }

    #[test]
    fn clip_and_preview_ranges_are_validated_even_when_deserialized() {
        assert!(ClipRange::new(200, 200).is_err());
        assert!(serde_json::from_str::<ClipRange>(r#"{"start_ms":200,"end_ms":100}"#).is_err());
        assert!(PreviewSample::new(ClipRange::new(0, 999).unwrap()).is_err());
        assert!(PreviewSample::new(ClipRange::new(0, 5001).unwrap()).is_err());
        assert_eq!(
            PreviewSample::new(ClipRange::new(500, 5500).unwrap())
                .unwrap()
                .range()
                .duration_ms(),
            5000
        );
    }

    #[test]
    fn hardware_tier_uses_available_memory() {
        for (mb, tier) in [
            (7999, HardwareTier::Below8Gb),
            (8000, HardwareTier::Gb8),
            (12000, HardwareTier::Gb12),
            (16000, HardwareTier::Gb16),
            (16303, HardwareTier::Gb16),
            (24000, HardwareTier::Gb24Plus),
        ] {
            assert_eq!(HardwareTier::from_vram_mb(mb), tier);
        }
    }

    #[test]
    fn oom_retries_once_and_preserves_seedvr2_batch_constraint() {
        let params = OomParameters {
            tile_size: Some(512),
            vae_encode_tile_size: Some(512),
            vae_decode_tile_size: Some(512),
            batch_size: Some(5),
            ..Default::default()
        };
        let policy = OomBackoffPolicy {
            batch_constraint: BatchConstraint::FourNPlusOne,
            ..Default::default()
        };
        assert_eq!(
            policy.after_oom(1, params.clone()),
            OomDecision::Retry(OomBackoffDelta {
                before: params.clone(),
                after: OomParameters {
                    tile_size: Some(256),
                    vae_encode_tile_size: Some(256),
                    vae_decode_tile_size: Some(256),
                    batch_size: Some(1),
                    ..Default::default()
                }
            })
        );
        assert_eq!(policy.after_oom(2, params), OomDecision::Fail);
    }

    #[test]
    fn oom_cannot_retry_without_a_real_reduction() {
        for params in [
            OomParameters::default(),
            OomParameters {
                tile_size: Some(0),
                vae_encode_tile_size: Some(1),
                vae_decode_tile_size: None,
                batch_size: Some(1),
                ..Default::default()
            },
        ] {
            assert_eq!(
                OomBackoffPolicy::default().after_oom(1, params),
                OomDecision::Fail
            );
        }
    }

    #[test]
    fn mask_regions_cannot_overflow() {
        assert!(MaskRegion::new(u32::MAX, 0, 1, 1).is_err());
        assert!(MaskRegion::new(10, 10, 0, 10).is_err());
        assert!(MaskRegion::new(10, 10, 20, 20).unwrap().fits(30, 30));
    }

    #[test]
    fn checkpoint_modes_round_trip() {
        assert_eq!(CheckpointMode::default(), CheckpointMode::LosslessFfv1);
        for (mode, name) in [
            (CheckpointMode::LosslessFfv1, "lossless_ffv1"),
            (CheckpointMode::NearLosslessNvenc, "near_lossless_nvenc"),
        ] {
            assert_eq!(serde_json::to_value(mode).unwrap(), name);
            assert_eq!(
                serde_json::from_value::<CheckpointMode>(serde_json::json!(name)).unwrap(),
                mode
            );
        }
    }
    #[test]
    fn hardware_tier_recommended_params_cover_v1_engines() {
        assert_eq!(
            HardwareTier::Gb8.recommended_params("watermark-propainterx")["subvideo_length"],
            40
        );
        assert_eq!(
            HardwareTier::Gb16.recommended_params("upscale-flashvsr-plus")["tile_size"],
            512
        );
        assert_eq!(
            recommended_params("watermark-lama", HardwareTier::Gb8)["crop_padding"],
            32
        );
        assert_eq!(
            recommended_params("watermark-lama", HardwareTier::Gb12)["crop_padding"],
            64
        );
        let kukkiri = recommended_params("mosaic-kukkiri-kiyo-v4", HardwareTier::Gb16);
        assert_eq!(kukkiri["model"], "kiyo-v4");
        assert_eq!(kukkiri["sensitivity"], "high");

        for (tier, expected_tile) in [
            (HardwareTier::Below8Gb, 256),
            (HardwareTier::Gb8, 256),
            (HardwareTier::Gb12, 384),
            (HardwareTier::Gb16, 512),
            (HardwareTier::Gb24Plus, 768),
        ] {
            let tspan = tier.recommended_params("upscale-tspan");
            assert_eq!(tspan["scale"], 2);
            assert_eq!(tspan["tile_size"], expected_tile);
            assert_eq!(tspan["tile_overlap"], 32);
        }

        let seed16 = recommended_params("upscale-seedvr2-3b", HardwareTier::Gb16);
        assert_eq!(seed16["vae_encode_tile_size"], 512);
        assert_eq!(seed16["vae_decode_tile_size"], 512);
        assert_eq!(seed16["vae_overlap"], 64);
        assert_eq!(seed16["batch_size"], 5);
        assert_eq!(seed16["blocks_to_swap"], 0);

        let seed8 = recommended_params("upscale-seedvr2-3b", HardwareTier::Gb8);
        assert_eq!(seed8["vae_encode_tile_size"], 256);
        assert_eq!(seed8["batch_size"], 1);
        assert_eq!(seed8["blocks_to_swap"], 16);
        assert_eq!(seed8["scale"], 2);
        assert_eq!(seed8["color_correction"], "lab");

        let seed12 = recommended_params("upscale-seedvr2-3b", HardwareTier::Gb12);
        assert_eq!(seed12["vae_encode_tile_size"], 384);
        assert_eq!(seed12["vae_overlap"], 48);
        assert_eq!(seed12["batch_size"], 1);
        assert_eq!(seed12["blocks_to_swap"], 8);

        let seed24 = recommended_params("upscale-seedvr2-3b", HardwareTier::Gb24Plus);
        assert_eq!(seed24["vae_encode_tile_size"], 768);
        assert_eq!(seed24["vae_decode_tile_size"], 512);
        assert_eq!(seed24["batch_size"], 9);
        assert_eq!(seed24["blocks_to_swap"], 0);

        let seed7_12 = recommended_params("upscale-seedvr2-7b", HardwareTier::Gb12);
        assert_eq!(seed7_12["vae_encode_tile_size"], 256);
        assert_eq!(seed7_12["batch_size"], 1);
        assert_eq!(seed7_12["blocks_to_swap"], 24);

        let seed7_16 = recommended_params("upscale-seedvr2-7b", HardwareTier::Gb16);
        assert_eq!(seed7_16["vae_encode_tile_size"], 512);
        assert_eq!(seed7_16["batch_size"], 1);
        assert_eq!(seed7_16["blocks_to_swap"], 16);

        let seed7_24 = recommended_params("upscale-seedvr2-7b", HardwareTier::Gb24Plus);
        assert_eq!(seed7_24["vae_encode_tile_size"], 512);
        assert_eq!(seed7_24["batch_size"], 5);
        assert_eq!(seed7_24["blocks_to_swap"], 0);

        let diffu8 = recommended_params("watermark-diffueraser", HardwareTier::Gb8);
        assert_eq!(diffu8["crop_padding"], 32);
        assert_eq!(diffu8["chunk_frames"], 8);
        assert_eq!(diffu8["max_img_size"], 720);
        assert_eq!(diffu8["num_inference_steps"], 2);

        let diffu16 = recommended_params("watermark-diffueraser", HardwareTier::Gb16);
        assert_eq!(diffu16["crop_padding"], 64);
        assert_eq!(diffu16["chunk_frames"], 16);
        assert_eq!(diffu16["max_img_size"], 960);
        assert_eq!(diffu16["num_inference_steps"], 2);

        let diffu24 = recommended_params("watermark-diffueraser", HardwareTier::Gb24Plus);
        assert_eq!(diffu24["chunk_frames"], 24);
        assert_eq!(diffu24["max_img_size"], 1280);

        let ltx16 = recommended_params("mosaic-kukkiri-kiyo-ltx-v12", HardwareTier::Gb16);
        assert_eq!(ltx16["model"], "kiyo-ltx-v1.2");
        assert_eq!(ltx16["sensitivity"], "high");
        assert_eq!(ltx16["staged_passes"], 3);
        assert_eq!(ltx16["staged_mode"], "auto");

        let ltx24 = recommended_params("mosaic-kukkiri-kiyo-ltx-v12", HardwareTier::Gb24Plus);
        assert_eq!(ltx24["staged_mode"], "single");

        assert!(recommended_params("unknown-engine", HardwareTier::Gb16).is_empty());
    }

    #[test]
    fn seed7b_oom_swaps_before_reducing_tiles_and_stops_at_the_floor() {
        let policy = OomBackoffPolicy::default().with_engine_floor("upscale-seedvr2-7b");
        let mut params = OomParameters {
            batch_size: Some(5),
            blocks_to_swap: Some(0),
            vae_encode_tile_size: Some(512),
            vae_decode_tile_size: Some(384),
            ..Default::default()
        };
        assert_eq!(policy.after_oom(5, params.clone()), OomDecision::Fail);
        for (attempt, swap, encode, decode) in [
            (1, 16, 512, 384),
            (2, 24, 512, 384),
            (3, 32, 512, 384),
            (4, 32, 256, 256),
        ] {
            let OomDecision::Retry(delta) = policy.after_oom(attempt, params.clone()) else {
                panic!("expected a smaller memory footprint on retry {attempt}");
            };
            assert_eq!(delta.before, params);
            params = delta.after;
            assert_eq!(params.batch_size, Some(1));
            assert_eq!(params.blocks_to_swap, Some(swap));
            assert_eq!(params.vae_encode_tile_size, Some(encode));
            assert_eq!(params.vae_decode_tile_size, Some(decode));
        }
        assert_eq!(policy.after_oom(1, params), OomDecision::Fail);
    }

    #[test]
    fn diffusion_oom_backoff_policies_reduce_and_stop_at_floor() {
        // SeedVR2: 9 -> 5 -> 1, tile halved to 256 floor, blocks_to_swap +8 capped at 32.
        let seed_policy = OomBackoffPolicy::for_engine("upscale-seedvr2-3b");
        let seed_24 = OomParameters {
            vae_encode_tile_size: Some(768),
            vae_decode_tile_size: Some(768),
            batch_size: Some(9),
            blocks_to_swap: Some(0),
            ..Default::default()
        };
        let OomDecision::Retry(delta) = seed_policy.after_oom(1, seed_24) else {
            panic!("expected SeedVR2 backoff retry");
        };
        assert_eq!(delta.after.vae_encode_tile_size, Some(384));
        assert_eq!(delta.after.vae_decode_tile_size, Some(384));
        assert_eq!(delta.after.batch_size, Some(5));
        assert_eq!(delta.after.blocks_to_swap, Some(8));

        let OomDecision::Retry(delta2) = seed_policy.after_oom(1, delta.after.clone()) else {
            panic!("expected second step reduction from batch=5 to 1");
        };
        assert_eq!(delta2.after.vae_encode_tile_size, Some(256));
        assert_eq!(delta2.after.vae_decode_tile_size, Some(256));
        assert_eq!(delta2.after.batch_size, Some(1));
        assert_eq!(delta2.after.blocks_to_swap, Some(16));

        let seed_floor = OomParameters {
            vae_encode_tile_size: Some(256),
            vae_decode_tile_size: Some(256),
            batch_size: Some(1),
            blocks_to_swap: Some(32),
            ..Default::default()
        };
        assert_eq!(seed_policy.after_oom(1, seed_floor), OomDecision::Fail);

        // DiffuEraser: chunk_frames halved (floor 4), max_img_size * 3 / 4 (floor 512).
        let diffu_policy = OomBackoffPolicy::for_engine("watermark-diffueraser");
        let diffu_initial = OomParameters {
            chunk_frames: Some(16),
            max_img_size: Some(960),
            ..Default::default()
        };
        let OomDecision::Retry(diffu_delta) = diffu_policy.after_oom(1, diffu_initial) else {
            panic!("expected DiffuEraser backoff retry");
        };
        assert_eq!(diffu_delta.after.chunk_frames, Some(8));
        assert_eq!(diffu_delta.after.max_img_size, Some(720));

        let diffu_floor = OomParameters {
            chunk_frames: Some(4),
            max_img_size: Some(512),
            ..Default::default()
        };
        assert_eq!(diffu_policy.after_oom(1, diffu_floor), OomDecision::Fail);

        // LTX-2.5: single / auto -> staged; staged -> Fail.
        let ltx_policy = OomBackoffPolicy::for_engine("mosaic-kukkiri-kiyo-ltx-v12");
        for mode in ["single", "auto"] {
            let initial = OomParameters {
                staged_mode: Some(mode.to_owned()),
                ..Default::default()
            };
            let OomDecision::Retry(ltx_delta) = ltx_policy.after_oom(1, initial) else {
                panic!("expected LTX backoff retry from {mode}");
            };
            assert_eq!(ltx_delta.after.staged_mode.as_deref(), Some("staged"));
        }
        assert_eq!(
            ltx_policy.after_oom(
                1,
                OomParameters {
                    staged_mode: Some("staged".to_owned()),
                    ..Default::default()
                }
            ),
            OomDecision::Fail
        );
    }

    #[test]
    fn tspan_oom_backoff_halves_tile_size_with_minimum_floor() {
        let policy = OomBackoffPolicy::for_engine("upscale-tspan");
        assert_eq!(policy.min_tile_size, 64);
        let initial = OomParameters {
            tile_size: Some(512),
            ..Default::default()
        };
        assert_eq!(
            policy.after_oom(1, initial.clone()),
            OomDecision::Retry(OomBackoffDelta {
                before: initial,
                after: OomParameters {
                    tile_size: Some(256),
                    ..Default::default()
                },
            })
        );
        let near_floor = OomParameters {
            tile_size: Some(96),
            ..Default::default()
        };
        assert_eq!(
            policy.after_oom(1, near_floor.clone()),
            OomDecision::Retry(OomBackoffDelta {
                before: near_floor,
                after: OomParameters {
                    tile_size: Some(64),
                    ..Default::default()
                },
            })
        );
        let at_floor = OomParameters {
            tile_size: Some(64),
            ..Default::default()
        };
        assert_eq!(policy.after_oom(1, at_floor), OomDecision::Fail);
    }
}
