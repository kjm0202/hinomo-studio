use hinomo_core::domain::{Engine, Stage};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use thiserror::Error;

pub const BUILTIN_CATALOG: &str = include_str!("../../../catalog/engines.toml");
// kukkiri v0.19.9 cli.py MAC_LTX_MIN_GB uses physical bytes divided by 2**30.
pub const APPLE_LTX_MIN_GIB: u64 = 36;
// Experimental app limit, not a measured peak. The FP16 weights alone take
// 15.8 GiB before conversion and inference buffers.
pub const APPLE_SEEDVR2_7B_MIN_GIB: u64 = 32;

#[derive(Debug, Error)]
#[error("{engine} requires at least {minimum_gib} GiB of unified memory on Apple Silicon")]
pub struct UnifiedMemoryError {
    engine: &'static str,
    minimum_gib: u64,
}

/// Selected by the runtime, never by a saved job or an untrusted engine manifest.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ComputeBackend {
    #[default]
    Cuda,
    AppleMps,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    Gpu,
    Io,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogEntry {
    pub id: String,
    pub stage: Stage,
    pub display_name: String,
    pub license: String,
    pub non_commercial: bool,
    pub byob: bool,
    pub resource_kind: ResourceKind,
    pub min_vram_mb: u64,
    pub pytorch_index: String,
    #[serde(default)]
    pub entrypoint: Option<String>,
    pub default_params: BTreeMap<String, toml::Value>,
}

impl CatalogEntry {
    /// The Mac catalog and installer use the same list of verified adapters.
    pub(crate) fn apple_module(&self) -> Option<&'static str> {
        match self.id.as_str() {
            "mosaic-kukkiri-kiyo-v4" => Some("kukkiri"),
            crate::pipeline::MOSAIC_KUKKIRI_LTX_ENGINE_ID => {
                Some("kukkiri.ltx, ltx_core.model.transformer, ltx_pipelines, safetensors")
            }
            "mosaic-lada-basicvsrpp" => Some("lada, torchvision, cv2, av"),
            "watermark-lama" => Some("simple_lama_inpainting"),
            crate::pipeline::WATERMARK_DIFFUERASER_ENGINE_ID => Some(
                "diffusers, transformers, peft, einops, safetensors, scipy, cv2, av, torchvision",
            ),
            "watermark-propainterx" => {
                Some("torchvision, scipy.ndimage, einops, imageio, requests, tqdm")
            }
            "upscale-tspan" => Some("spandrel"),
            "upscale-flashvsr-plus" => Some("flashvsr_plus, einops, safetensors, cv2, av"),
            "upscale-seedvr2-3b" | "upscale-seedvr2-7b" => {
                Some("diffusers, einops, rotary_embedding_torch, omegaconf, psutil, av")
            }
            "stt-kotoba-whisper" => Some("transformers, safetensors, av"),
            "stt-whisperx" => Some("whisperx, ctranslate2, silero_vad, nltk, transformers, av"),
            _ => None,
        }
    }

    pub fn engine(&self) -> Engine {
        Engine {
            id: self.id.clone(),
            stage: self.stage,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EngineCatalog {
    #[serde(skip)]
    backend: ComputeBackend,
    #[serde(skip)]
    unified_memory_bytes: Option<u64>,
    engines: Vec<CatalogEntry>,
}

#[derive(Debug, Error)]
pub enum CatalogError {
    #[error(transparent)]
    InsufficientUnifiedMemory(#[from] UnifiedMemoryError),
    #[error("invalid Engine catalog: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("Engine catalog is empty")]
    Empty,
    #[error("duplicate Engine ID: {0}")]
    Duplicate(String),
    #[error("invalid Engine {id}: {reason}")]
    Invalid { id: String, reason: &'static str },
}

impl EngineCatalog {
    pub fn parse(toml_text: &str) -> Result<Self, CatalogError> {
        let catalog: Self = toml::from_str(toml_text)?;
        if catalog.engines.is_empty() {
            return Err(CatalogError::Empty);
        }
        let mut ids = HashSet::new();
        for entry in &catalog.engines {
            let invalid = |reason| CatalogError::Invalid {
                id: entry.id.clone(),
                reason,
            };
            if !ids.insert(entry.id.as_str()) {
                return Err(CatalogError::Duplicate(entry.id.clone()));
            }
            let prefix = match entry.stage {
                Stage::WatermarkRemoval => "watermark-",
                Stage::MosaicRestoration => "mosaic-",
                Stage::Upscaling => "upscale-",
                Stage::SpeechRecognition => "stt-",
                Stage::SubtitleTranslation => "translate-",
            };
            if !entry.id.starts_with(prefix)
                || entry.id.len() == prefix.len()
                || !entry
                    .id
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
            {
                return Err(invalid(
                    "ID must match its Stage and use lowercase slug syntax",
                ));
            }
            if entry.display_name.trim().is_empty() || entry.license.trim().is_empty() {
                return Err(invalid("display name and license are required"));
            }
            if (entry.resource_kind == ResourceKind::Gpu) != (entry.min_vram_mb > 0) {
                return Err(invalid(
                    "GPU Engines require a positive VRAM limit; I/O Engines require zero",
                ));
            }
            if !entry.pytorch_index.is_empty()
                && !entry
                    .pytorch_index
                    .starts_with("https://download.pytorch.org/whl/")
            {
                return Err(invalid(
                    "PyTorch index must be an official HTTPS wheel index",
                ));
            }
            if entry.byob && !entry.pytorch_index.is_empty() {
                return Err(invalid(
                    "BYOB Engines are not provisioned through a PyTorch index",
                ));
            }
            if entry.entrypoint.as_ref().is_some_and(|path| {
                entry.byob || path != &format!("engines/{}/entrypoint.py", entry.id)
            }) {
                return Err(invalid("invalid Engine entrypoint"));
            }
        }
        Ok(catalog)
    }

    pub fn builtin() -> Result<Self, CatalogError> {
        Self::parse(BUILTIN_CATALOG)
    }

    pub fn for_backend(backend: ComputeBackend) -> Result<Self, CatalogError> {
        let mut catalog = Self::builtin()?;
        catalog.backend = backend;
        if backend == ComputeBackend::AppleMps {
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            {
                catalog.unified_memory_bytes = crate::supervisor::apple::unified_memory_bytes();
            }
            catalog
                .engines
                .retain(|entry| entry.apple_module().is_some());
            for entry in &mut catalog.engines {
                entry.pytorch_index.clear();
                entry.min_vram_mb = 0;
                if entry.id == crate::pipeline::MOSAIC_KUKKIRI_LTX_ENGINE_ID {
                    let params = &mut entry.default_params;
                    params.remove("min_free_vram_mb");
                    params.insert("staged_mode".into(), "single".into());
                    params.insert("staged_passes".into(), 1.into());
                    params.insert("skip_check".into(), false.into());
                    params.insert(
                        "recommended_ram_gb".into(),
                        (APPLE_LTX_MIN_GIB as i64).into(),
                    );
                    params.insert("weights_download_gb".into(), 16.5.into());
                }
                if entry.id == crate::pipeline::WATERMARK_DIFFUERASER_ENGINE_ID {
                    entry.license = "DiffuEraser (Apache-2.0) · ProPainter (S-Lab License 1.0, non-commercial) · SD 1.5 (CreativeML OpenRAIL-M) · PCM 2-Step".into();
                    entry.non_commercial = true;
                    let params = &mut entry.default_params;
                    params.insert("device".into(), "mps".into());
                    params.insert("crop_padding".into(), 0.into());
                    params.insert("chunk_frames".into(), 22.into());
                    params.insert("max_img_size".into(), 512.into());
                    params.insert("num_inference_steps".into(), 2.into());
                }
                if entry.id == crate::pipeline::WATERMARK_PROPAINTERX_ENGINE_ID {
                    // FP16 flow completion can produce NaNs on MPS.
                    entry.default_params.insert("fp16".into(), false.into());
                }
                if entry.id == crate::pipeline::UPSCALE_FLASHVSR_PLUS_ENGINE_ID {
                    entry.display_name = "FlashVSR+ Turbo".into();
                    entry.license =
                        "FlashVSR+ (OpenImagingLab) · Turbo weights (Ruchang Yao) · Apache-2.0"
                            .into();
                    let params = &mut entry.default_params;
                    params.insert("device".into(), "mps".into());
                    params.insert("mode".into(), "tiny".into());
                    params.insert("scale".into(), 2.into());
                    params.insert("attention".into(), "sdpa".into());
                    params.insert("tile_size".into(), 128.into());
                    params.insert("tile_overlap".into(), 8.into());
                }
                if matches!(
                    entry.id.as_str(),
                    crate::pipeline::UPSCALE_SEEDVR2_3B_ENGINE_ID
                        | crate::pipeline::UPSCALE_SEEDVR2_7B_ENGINE_ID
                ) {
                    entry.display_name =
                        if entry.id == crate::pipeline::UPSCALE_SEEDVR2_7B_ENGINE_ID {
                            "SeedVR2 7B FP16"
                        } else {
                            "SeedVR2 3B FP16"
                        }
                        .into();
                    let params = &mut entry.default_params;
                    params.remove("hardware_tier_gb");
                    params.insert("device".into(), "mps".into());
                    params.insert("precision".into(), "fp16".into());
                    params.insert("attention".into(), "sdpa".into());
                    params.insert("color_correction".into(), "none".into());
                    params.insert("scale".into(), 2.into());
                    params.insert("batch_size".into(), 1.into());
                    params.insert("blocks_to_swap".into(), 0.into());
                    params.insert("vae_encode_tile_size".into(), 128.into());
                    params.insert("vae_decode_tile_size".into(), 128.into());
                    params.insert("vae_overlap".into(), 32.into());
                }
                if entry.id == crate::pipeline::MOSAIC_LADA_ENGINE_ID {
                    entry.entrypoint = Some("engines/mosaic-lada-basicvsrpp/entrypoint.py".into());
                    entry
                        .default_params
                        .insert("model".into(), "basicvsrpp-v1.2".into());
                }
                if entry.id == crate::pipeline::STT_KOTOBA_WHISPER_ENGINE_ID {
                    entry.display_name = "Kotoba-Whisper v2.0".into();
                    entry.license = "Apache-2.0 (Kotoba-Whisper v2.0, Transformers)".into();
                    entry.default_params.insert("device".into(), "mps".into());
                    entry.default_params.insert(
                        "model_id".into(),
                        crate::pipeline::KOTOBA_MPS_MODEL_ID.into(),
                    );
                }
                if entry.id == crate::pipeline::STT_WHISPERX_ENGINE_ID {
                    entry.display_name = "WhisperX large-v3".into();
                    entry.license = "WhisperX BSD-2-Clause / SYSTRAN large-v3 & Silero VAD MIT / Japanese Wav2Vec2 Apache-2.0".into();
                    entry.default_params.insert("device".into(), "mps".into());
                    entry
                        .default_params
                        .insert("compute_type".into(), "float16".into());
                }
            }
        }
        Ok(catalog)
    }

    pub fn backend(&self) -> ComputeBackend {
        self.backend
    }

    /// Keep the engine visible for discovery and cleanup even when the Mac
    /// cannot run it. Unknown physical memory must not trigger a large install.
    pub fn meets_memory_requirement(&self, id: &str) -> bool {
        self.check_memory_requirement(id).is_ok()
    }

    pub fn check_memory_requirement(&self, id: &str) -> Result<(), UnifiedMemoryError> {
        if self.backend != ComputeBackend::AppleMps {
            return Ok(());
        }
        let (engine, minimum_gib) = match id {
            crate::pipeline::MOSAIC_KUKKIRI_LTX_ENGINE_ID => ("kiyo-ltx", APPLE_LTX_MIN_GIB),
            crate::pipeline::UPSCALE_SEEDVR2_7B_ENGINE_ID => {
                ("SeedVR2 7B", APPLE_SEEDVR2_7B_MIN_GIB)
            }
            _ => return Ok(()),
        };
        if self
            .unified_memory_bytes
            .is_some_and(|bytes| bytes >= minimum_gib << 30)
        {
            Ok(())
        } else {
            Err(UnifiedMemoryError {
                engine,
                minimum_gib,
            })
        }
    }

    #[cfg(test)]
    pub(crate) fn with_unified_memory(mut self, bytes: Option<u64>) -> Self {
        self.unified_memory_bytes = bytes;
        self
    }

    pub fn entries(&self) -> &[CatalogEntry] {
        &self.engines
    }

    pub fn get(&self, id: &str) -> Option<&CatalogEntry> {
        self.engines.iter().find(|entry| entry.id == id)
    }

    pub fn gpu_requirement(
        &self,
        id: &str,
        stage: Option<Stage>,
        requested_mb: u64,
    ) -> Result<u64, CatalogError> {
        let invalid = |reason| CatalogError::Invalid {
            id: id.into(),
            reason,
        };
        if id.trim().is_empty() {
            return Err(invalid("Engine ID is required"));
        }
        let required = if let Some(entry) = self.get(id) {
            if stage.is_some_and(|expected| expected != entry.stage) {
                return Err(invalid("Engine does not match the requested Stage"));
            }
            if entry.resource_kind != ResourceKind::Gpu {
                return Err(invalid("GPU execution requires a GPU Engine"));
            }
            if self.backend == ComputeBackend::AppleMps {
                self.check_memory_requirement(id)?;
                return Ok(0);
            }
            entry.min_vram_mb.max(requested_mb)
        } else if self.backend == ComputeBackend::AppleMps {
            return Err(invalid("Engine is not available on Apple Silicon"));
        } else {
            requested_mb
        };
        if required == 0 {
            return Err(invalid("GPU execution requires positive VRAM"));
        }
        Ok(required)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_catalog_allows_only_supported_stages_and_ignores_cuda_limits() {
        let catalog = EngineCatalog::for_backend(ComputeBackend::AppleMps).unwrap();
        assert_eq!(catalog.entries().len(), 12);
        let diffusion = catalog.get("watermark-diffueraser").unwrap();
        assert!(diffusion.non_commercial && diffusion.license.contains("OpenRAIL-M"));
        assert_eq!(
            diffusion.default_params["chunk_frames"].as_integer(),
            Some(22)
        );
        assert_eq!(
            diffusion.default_params["max_img_size"].as_integer(),
            Some(512)
        );
        let flash = catalog.get("upscale-flashvsr-plus").unwrap();
        assert_eq!(flash.default_params["mode"].as_str(), Some("tiny"));
        assert_eq!(flash.default_params["tile_size"].as_integer(), Some(128));
        assert_eq!(flash.default_params["color_fix"].as_bool(), Some(true));
        let seed = catalog.get("upscale-seedvr2-3b").unwrap();
        assert_eq!(seed.default_params["precision"].as_str(), Some("fp16"));
        assert_eq!(seed.default_params["batch_size"].as_integer(), Some(1));
        let seven = catalog.get("upscale-seedvr2-7b").unwrap();
        assert_eq!(seven.display_name, "SeedVR2 7B FP16");
        assert_eq!(seven.default_params, seed.default_params);
        assert!(catalog.get("upscale-rtx-byob").is_none());
        let lada = catalog.get(crate::pipeline::MOSAIC_LADA_ENGINE_ID).unwrap();
        assert!(lada.entrypoint.is_some());
        assert!(EngineCatalog::builtin()
            .unwrap()
            .get(&lada.id)
            .unwrap()
            .entrypoint
            .is_none());
        let speech = catalog.get("stt-kotoba-whisper").unwrap();
        assert_eq!(speech.default_params["device"].as_str(), Some("mps"));
        assert_eq!(
            speech.default_params["model_id"].as_str(),
            Some(crate::pipeline::KOTOBA_MPS_MODEL_ID)
        );
        let whisperx = catalog.get("stt-whisperx").unwrap();
        assert_eq!(whisperx.default_params["device"].as_str(), Some("mps"));
        assert_eq!(whisperx.default_params["diarize"].as_bool(), Some(false));
        let painter = catalog.get("watermark-propainterx").unwrap();
        assert!(painter.non_commercial);
        assert_eq!(painter.default_params["fp16"].as_bool(), Some(false));
        assert!(catalog
            .entries()
            .iter()
            .all(|e| e.min_vram_mb == 0 && e.pytorch_index.is_empty()));
        let v4 = "mosaic-kukkiri-kiyo-v4";
        assert!(catalog.get(v4).unwrap().pytorch_index.is_empty());
        assert_eq!(
            catalog
                .gpu_requirement(v4, Some(Stage::MosaicRestoration), 6000)
                .unwrap(),
            0
        );
        assert!(catalog
            .gpu_requirement(v4, Some(Stage::Upscaling), 6000)
            .is_err());
        assert_eq!(
            catalog
                .gpu_requirement("watermark-lama", Some(Stage::WatermarkRemoval), 1)
                .unwrap(),
            0
        );
        assert_eq!(
            catalog
                .gpu_requirement("upscale-tspan", Some(Stage::Upscaling), 1)
                .unwrap(),
            0
        );
        assert!(catalog.gpu_requirement("unknown", None, 6000).is_err());
    }

    #[test]
    fn apple_seedvr2_7b_checks_memory_independently_of_3b_and_ltx() {
        use crate::pipeline::{
            UPSCALE_SEEDVR2_3B_ENGINE_ID as SMALL, UPSCALE_SEEDVR2_7B_ENGINE_ID as LARGE,
        };
        let catalog = EngineCatalog::for_backend(ComputeBackend::AppleMps).unwrap();
        for (bytes, enabled) in [
            (None, false),
            (Some(24 << 30), false),
            (Some((32 << 30) - 1), false),
            (Some(32 << 30), true),
            (Some(36 << 30), true),
            (Some(64 << 30), true),
        ] {
            let mac = catalog.clone().with_unified_memory(bytes);
            assert!(mac.meets_memory_requirement(SMALL));
            let result = mac.gpu_requirement(LARGE, Some(Stage::Upscaling), 16_384);
            if enabled {
                assert_eq!(result.unwrap(), 0);
            } else {
                assert!(result
                    .unwrap_err()
                    .to_string()
                    .contains("SeedVR2 7B requires at least 32 GiB"));
            }
        }
        let cuda = EngineCatalog::builtin().unwrap();
        assert_eq!(cuda.gpu_requirement(LARGE, None, 0).unwrap(), 16_384);
        assert_eq!(
            cuda.get(LARGE).unwrap().default_params["precision"].as_str(),
            Some("fp8")
        );
    }

    #[test]
    fn apple_ltx_requires_36_gib_of_physical_memory_even_for_saved_jobs() {
        use crate::pipeline::MOSAIC_KUKKIRI_LTX_ENGINE_ID as LTX;
        for bytes in [
            None,
            Some(24 << 30),
            Some((36 << 30) - 1),
            Some(36 << 30),
            Some(64 << 30),
        ] {
            let apple = EngineCatalog::for_backend(ComputeBackend::AppleMps)
                .unwrap()
                .with_unified_memory(bytes);
            let entry = apple.get(LTX).unwrap();
            assert!(entry.entrypoint.is_some());
            assert!(entry.license.contains("LTX-2.x Community License"));
            assert_eq!(
                entry.default_params["recommended_ram_gb"].as_integer(),
                Some(36)
            );
            let supported = bytes >= Some(36 << 30);
            assert_eq!(apple.meets_memory_requirement(LTX), supported);
            assert_eq!(
                apple.gpu_requirement(LTX, None, 7680).ok(),
                supported.then_some(0)
            );
        }
        let cuda = EngineCatalog::builtin().unwrap();
        assert!(cuda.meets_memory_requirement(LTX));
        assert_eq!(cuda.gpu_requirement(LTX, None, 0).unwrap(), 7680);
    }

    #[test]
    fn apple_propainter_preserves_explicit_fp16_in_saved_plans() {
        use crate::pipeline::{resolve_video_params, WATERMARK_PROPAINTERX_ENGINE_ID};

        let catalog = EngineCatalog::for_backend(ComputeBackend::AppleMps).unwrap();
        let mut saved = resolve_video_params(
            &catalog,
            WATERMARK_PROPAINTERX_ENGINE_ID,
            None,
            &Default::default(),
        )
        .unwrap();
        // The original plan is compared on resume. The adapter enforces FP32 at execution.
        saved.insert("fp16".into(), true.into());
        let restored =
            resolve_video_params(&catalog, WATERMARK_PROPAINTERX_ENGINE_ID, None, &saved).unwrap();
        assert_eq!(
            serde_json::to_string(&restored).unwrap(),
            serde_json::to_string(&saved).unwrap()
        );
    }

    #[test]
    fn builtin_catalog_contains_all_thirteen_v1_engines() {
        let catalog = EngineCatalog::builtin().unwrap();
        let expected = [
            "watermark-lama",
            "watermark-propainterx",
            "watermark-diffueraser",
            "mosaic-kukkiri-kiyo-v4",
            "mosaic-kukkiri-kiyo-ltx-v12",
            "mosaic-lada-basicvsrpp",
            "upscale-tspan",
            "upscale-flashvsr-plus",
            "upscale-seedvr2-3b",
            "upscale-seedvr2-7b",
            "upscale-rtx-byob",
            "stt-kotoba-whisper",
            "stt-whisperx",
        ];
        assert_eq!(catalog.entries().len(), expected.len());
        for id in expected {
            assert!(catalog.get(id).is_some(), "missing {id}");
        }
        assert!(catalog.get("watermark-propainterx").unwrap().non_commercial);
        assert!(catalog.get("upscale-rtx-byob").unwrap().byob);
        let entry = catalog.get("watermark-propainterx").unwrap();
        assert_eq!(
            entry.entrypoint.as_deref(),
            Some("engines/watermark-propainterx/entrypoint.py")
        );
        assert_eq!(
            entry.default_params["neighbor_length"],
            toml::Value::from(10)
        );
        assert_eq!(entry.default_params["ref_stride"], toml::Value::from(10));
        assert_eq!(
            entry.default_params["subvideo_length"],
            toml::Value::from(80)
        );
        assert_eq!(entry.default_params["raft_iter"], toml::Value::from(20));
        assert_eq!(entry.default_params["mask_dilation"], toml::Value::from(4));
        assert_eq!(entry.default_params["fp16"], toml::Value::from(true));
        assert_eq!(entry.default_params["crop_padding"], toml::Value::from(64));
        assert_eq!(
            entry.default_params["dry_run_inpaint"],
            toml::Value::from(false)
        );
        let entry = catalog.get("upscale-flashvsr-plus").unwrap();
        assert_eq!(
            entry.entrypoint.as_deref(),
            Some("engines/upscale-flashvsr-plus/entrypoint.py")
        );
        assert_eq!(entry.default_params["scale"], toml::Value::from(2));
        assert_eq!(entry.default_params["attention"], toml::Value::from("sdpa"));
        assert_eq!(entry.default_params["mode"], toml::Value::from("tiny"));
        assert_eq!(entry.default_params["tile_size"], toml::Value::from(512));
        assert_eq!(entry.default_params["tile_overlap"], toml::Value::from(64));
        assert_eq!(entry.default_params["sparse_ratio"], toml::Value::from(2.0));
        assert_eq!(entry.default_params["local_range"], toml::Value::from(11));
        assert_eq!(entry.default_params["color_fix"], toml::Value::from(true));
        assert_eq!(
            entry.default_params["dry_run_upscale"],
            toml::Value::from(false)
        );
        let seed = catalog.get("upscale-seedvr2-3b").unwrap();
        assert_eq!(
            seed.entrypoint.as_deref(),
            Some("engines/upscale-seedvr2-3b/entrypoint.py")
        );
        for (key, expected) in [
            ("vae_encode_tile_size", 512),
            ("vae_decode_tile_size", 512),
            ("vae_overlap", 64),
            ("batch_size", 5),
            ("blocks_to_swap", 0),
            ("scale", 2),
        ] {
            assert_eq!(seed.default_params[key].as_integer(), Some(expected));
        }
        assert_eq!(
            seed.default_params["color_correction"].as_str(),
            Some("lab")
        );
        assert_eq!(
            seed.default_params["dry_run_upscale"].as_bool(),
            Some(false)
        );

        let seed7 = catalog.get("upscale-seedvr2-7b").unwrap();
        assert_eq!(
            seed7.entrypoint.as_deref(),
            Some("engines/upscale-seedvr2-7b/entrypoint.py")
        );
        for (key, expected) in [
            ("vae_encode_tile_size", 512),
            ("vae_decode_tile_size", 512),
            ("vae_overlap", 64),
            ("batch_size", 1),
            ("blocks_to_swap", 16),
            ("scale", 2),
        ] {
            assert_eq!(seed7.default_params[key].as_integer(), Some(expected));
        }
        assert_eq!(
            seed7.default_params["color_correction"].as_str(),
            Some("lab")
        );
        assert_eq!(
            seed7.default_params["dry_run_upscale"].as_bool(),
            Some(false)
        );

        let diffu = catalog.get("watermark-diffueraser").unwrap();
        assert_eq!(
            diffu.entrypoint.as_deref(),
            Some("engines/watermark-diffueraser/entrypoint.py")
        );
        assert_eq!(diffu.default_params["crop_padding"].as_integer(), Some(64));
        assert_eq!(diffu.default_params["chunk_frames"].as_integer(), Some(16));
        assert_eq!(diffu.default_params["max_img_size"].as_integer(), Some(960));
        assert_eq!(
            diffu.default_params["num_inference_steps"].as_integer(),
            Some(2)
        );
        assert_eq!(
            diffu.default_params["dry_run_inpaint"].as_bool(),
            Some(false)
        );

        let ltx = catalog.get("mosaic-kukkiri-kiyo-ltx-v12").unwrap();
        assert_eq!(
            ltx.entrypoint.as_deref(),
            Some("engines/mosaic-kukkiri-kiyo-ltx-v12/entrypoint.py")
        );
        assert_eq!(
            ltx.default_params["weights_download_gb"].as_integer(),
            Some(17)
        );
        assert_eq!(ltx.default_params["staged_passes"].as_integer(), Some(3));
        assert_eq!(ltx.default_params["sensitivity"].as_str(), Some("high"));
        assert_eq!(ltx.default_params["staged_mode"].as_str(), Some("auto"));
        assert_eq!(ltx.default_params["dry_run_restore"].as_bool(), Some(false));

        let kukkiri = catalog.get("mosaic-kukkiri-kiyo-v4").unwrap();
        assert_eq!(
            kukkiri.entrypoint.as_deref(),
            Some("engines/mosaic-kukkiri-kiyo-v4/entrypoint.py")
        );
        assert_eq!(kukkiri.default_params["model"].as_str(), Some("kiyo-v4"));
        assert_eq!(kukkiri.default_params["sensitivity"].as_str(), Some("high"));
        assert_eq!(
            kukkiri.default_params["dry_run_restore"].as_bool(),
            Some(false)
        );

        let tspan = catalog.get("upscale-tspan").unwrap();
        assert_eq!(
            tspan.entrypoint.as_deref(),
            Some("engines/upscale-tspan/entrypoint.py")
        );
        assert_eq!(tspan.default_params["scale"].as_integer(), Some(2));
        assert_eq!(tspan.default_params["tile_size"].as_integer(), Some(512));
        assert_eq!(tspan.default_params["tile_overlap"].as_integer(), Some(32));
        assert_eq!(
            tspan.default_params["dry_run_upscale"].as_bool(),
            Some(false)
        );

        let kotoba = catalog.get("stt-kotoba-whisper").unwrap();
        assert_eq!(
            kotoba.entrypoint.as_deref(),
            Some("engines/stt-kotoba-whisper/entrypoint.py")
        );
        assert_eq!(kotoba.default_params["device"].as_str(), Some("cuda"));
        assert_eq!(
            kotoba.default_params["compute_type"].as_str(),
            Some("float16")
        );
        assert_eq!(kotoba.default_params["language"].as_str(), Some("ja"));
        assert_eq!(
            kotoba.default_params["model_id"].as_str(),
            Some("kotoba-tech/kotoba-whisper-v2.0-faster")
        );
        assert_eq!(kotoba.default_params["dry_run_stt"].as_bool(), Some(false));

        let whisperx = catalog.get("stt-whisperx").unwrap();
        assert_eq!(
            whisperx.entrypoint.as_deref(),
            Some("engines/stt-whisperx/entrypoint.py")
        );
        assert_eq!(
            whisperx.default_params["vad_method"].as_str(),
            Some("silero")
        );
        assert_eq!(whisperx.default_params["diarize"].as_bool(), Some(false));
        assert_eq!(whisperx.default_params["language"].as_str(), Some("ja"));
        assert_eq!(
            whisperx.default_params["model_id"].as_str(),
            Some("large-v3")
        );
        assert_eq!(
            whisperx.default_params["dry_run_stt"].as_bool(),
            Some(false)
        );
    }

    #[test]
    fn rejects_duplicate_invalid_and_incomplete_entries() {
        let duplicate = BUILTIN_CATALOG.replace("watermark-diffueraser", "watermark-lama");
        assert!(matches!(
            EngineCatalog::parse(&duplicate),
            Err(CatalogError::Duplicate(_))
        ));
        let invalid = BUILTIN_CATALOG.replacen("min_vram_mb = 4096", "min_vram_mb = 0", 1);
        assert!(matches!(
            EngineCatalog::parse(&invalid),
            Err(CatalogError::Invalid { .. })
        ));
        assert!(EngineCatalog::parse("[[engines]]\nid = 'watermark-lama'").is_err());
    }

    #[test]
    fn rejects_blank_engine_id_before_gpu_execution() {
        let catalog = EngineCatalog::builtin().unwrap();
        for id in ["", " \t\n"] {
            assert!(matches!(
                catalog.gpu_requirement(id, None, 1024),
                Err(CatalogError::Invalid { .. })
            ));
        }
        assert_eq!(catalog.gpu_requirement("mock", None, 1024).unwrap(), 1024);
    }

    #[test]
    fn gpu_requirement_validates_resource_kind_and_positive_minimum() {
        let catalog = EngineCatalog::builtin().unwrap();
        assert_eq!(
            catalog
                .gpu_requirement("upscale-seedvr2-3b", Some(Stage::Upscaling), 0)
                .unwrap(),
            8192
        );
        assert_eq!(
            catalog
                .gpu_requirement("upscale-seedvr2-3b", Some(Stage::Upscaling), 12000)
                .unwrap(),
            12000
        );
        assert!(catalog
            .gpu_requirement("upscale-seedvr2-3b", Some(Stage::WatermarkRemoval), 8192)
            .is_err());
        assert!(catalog.gpu_requirement("mock", None, 0).is_err());
        let io_catalog = EngineCatalog::parse(
            r#"
[[engines]]
id = "upscale-io"
stage = "upscaling"
display_name = "IO fixture"
license = "Apache-2.0"
non_commercial = false
byob = false
resource_kind = "io"
min_vram_mb = 0
pytorch_index = ""
default_params = {}
"#,
        )
        .unwrap();
        assert!(io_catalog
            .gpu_requirement("upscale-io", Some(Stage::Upscaling), 1)
            .is_err());
    }
}
