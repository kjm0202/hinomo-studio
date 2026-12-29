use hinomo_core::domain::{Engine, Stage};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use thiserror::Error;

pub const BUILTIN_CATALOG: &str = include_str!("../../../catalog/engines.toml");

fn is_allowed_pytorch_index(url: &str) -> bool {
    url.starts_with("https://download.pytorch.org/whl/")
        || url.starts_with("https://nightly.repo.amd.com/rocm/")
        || url.starts_with("https://stable.repo.amd.com/rocm/")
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
    engines: Vec<CatalogEntry>,
}

#[derive(Debug, Error)]
pub enum CatalogError {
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
            if !entry.pytorch_index.is_empty() && !is_allowed_pytorch_index(&entry.pytorch_index) {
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
            entry.min_vram_mb.max(requested_mb)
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

    #[test]
    fn allows_official_rocm_https_indexes_and_rejects_untrusted_urls() {
        for url in [
            "https://nightly.repo.amd.com/rocm/whl-next/",
            "https://stable.repo.amd.com/rocm/whl-next/",
            "https://download.pytorch.org/whl/cu128",
        ] {
            let text = format!(
                r#"
[[engines]]
id = "watermark-rocm"
stage = "watermark_removal"
display_name = "ROCm test"
license = "Apache-2.0"
non_commercial = false
byob = false
resource_kind = "gpu"
min_vram_mb = 4096
pytorch_index = "{url}"
default_params = {{}}
"#
            );
            assert!(EngineCatalog::parse(&text).is_ok(), "expected ok for {url}");
        }
        for bad in [
            "http://nightly.repo.amd.com/rocm/whl-next/",
            "https://evil.example.com/rocm/",
        ] {
            let text = format!(
                r#"
[[engines]]
id = "watermark-bad"
stage = "watermark_removal"
display_name = "Bad test"
license = "Apache-2.0"
non_commercial = false
byob = false
resource_kind = "gpu"
min_vram_mb = 4096
pytorch_index = "{bad}"
default_params = {{}}
"#
            );
            assert!(matches!(
                EngineCatalog::parse(&text),
                Err(CatalogError::Invalid { .. })
            ));
        }
    }
}
