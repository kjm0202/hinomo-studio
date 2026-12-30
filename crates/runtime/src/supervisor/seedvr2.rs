//! Admission for the SeedVR2 7B FP8 sidecar. Keep the catalog (card class)
//! separate from the free-memory budget for a particular invocation.
use super::{GpuDeviceInfo, GpuVendor};
use crate::pipeline::UPSCALE_SEEDVR2_7B_ENGINE_ID;
use serde_json::{Map, Value};

// Conservative admission budgets, not an estimate of exact allocation. Eight
// more FP8 blocks move ~1.69 GiB of weights to RAM. Leave room for activations,
// staging and the display. At the lowest budget also bound VAE scratch space.
const SWAP_24_MIN_MB: u64 = 13_824;
const TILE_512_MIN_MB: u64 = 12_288;
const MIN_FREE_MB: u64 = 11_264;
const MAX_PIXELS: u64 = 2560 * 1440;

#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct SeedVr2OffloadLimits {
    pub min_free_mb: u64,
    pub max_output_pixels: u64,
}

pub fn seedvr2_offload_limits(
    engine: &str,
    gpu: Option<&GpuDeviceInfo>,
) -> Option<SeedVr2OffloadLimits> {
    let gpu = gpu?;
    (engine == UPSCALE_SEEDVR2_7B_ENGINE_ID
        && matches!(gpu.vendor, GpuVendor::Amd | GpuVendor::Nvidia)
        && gpu.total_vram_mb >= 12 * 1024 - 256)
        .then_some(SeedVr2OffloadLimits {
            min_free_mb: MIN_FREE_MB,
            max_output_pixels: MAX_PIXELS,
        })
}

pub(super) fn candidate_scale(params: &Map<String, Value>) -> Option<u64> {
    if params.get("precision")?.as_str()? != "fp8"
        || params.get("batch_size")?.as_u64()? != 1
        || params
            .get("dry_run_upscale")
            .is_some_and(|v| v.as_bool() != Some(false))
        || params
            .get("device")
            .is_some_and(|v| !matches!(v.as_str(), Some("auto" | "cuda" | "rocm")))
    {
        return None;
    }
    // The model runs at 2x or 4x before the final Lanczos resize.
    match params.get("scale")?.as_f64()? {
        1.5 | 2.0 => Some(2),
        3.0 | 4.0 => Some(4),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeedVr2Offload {
    pub blocks_to_swap: u64,
    pub tile_limit: u64,
}

impl SeedVr2Offload {
    pub(super) fn for_free_mb(free: u64) -> Self {
        Self {
            blocks_to_swap: if free >= SWAP_24_MIN_MB { 24 } else { 32 },
            tile_limit: if free >= TILE_512_MIN_MB { 512 } else { 256 },
        }
    }

    pub(crate) fn apply(mut self, params: &mut Map<String, Value>) -> Self {
        // Keep manual settings that already save more memory. Do not mask
        // invalid types: those should still be rejected by the adapter.
        let blocks = params.entry("blocks_to_swap").or_insert(16.into());
        if let Some(n) = blocks.as_u64() {
            self.blocks_to_swap = n.max(self.blocks_to_swap);
            *blocks = self.blocks_to_swap.into();
        }
        let mut smallest = self.tile_limit;
        for key in ["vae_encode_tile_size", "vae_decode_tile_size"] {
            let tile = params.entry(key).or_insert(512.into());
            if let Some(n) = tile.as_u64() {
                smallest = smallest.min(n);
                *tile = n.min(self.tile_limit).into();
            }
        }
        let overlap = params.entry("vae_overlap").or_insert(64.into());
        if let Some(n) = overlap.as_u64() {
            *overlap = n.min((smallest / 2).saturating_sub(1)).into();
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_real_fp8_single_frame_gpu_requests_are_eligible() {
        let base = json!({"precision":"fp8", "batch_size":1, "scale":2});
        assert_eq!(candidate_scale(base.as_object().unwrap()), Some(2));
        for (key, value) in [
            ("precision", json!("fp16")),
            ("batch_size", json!(5)),
            ("batch_size", json!("1")),
            ("scale", json!(8)),
            ("scale", Value::Null),
            ("dry_run_upscale", json!(true)),
            ("device", json!("cpu")),
        ] {
            let mut params = base.clone();
            params[key] = value;
            assert_eq!(candidate_scale(params.as_object().unwrap()), None);
        }
    }

    #[test]
    fn offload_never_undoes_tighter_settings_and_clamps_overlap() {
        let mut params = json!({
            "blocks_to_swap":32, "vae_encode_tile_size":256, "vae_decode_tile_size":512,
            "vae_overlap":96, "scale":2, "precision":"fp8"
        });
        let original = params.clone();
        SeedVr2Offload::for_free_mb(14908).apply(params.as_object_mut().unwrap());
        assert_eq!(params, original);
        params["vae_encode_tile_size"] = json!(512);
        params["vae_overlap"] = json!(192);
        SeedVr2Offload::for_free_mb(11400).apply(params.as_object_mut().unwrap());
        assert_eq!(params["vae_encode_tile_size"], 256);
        assert_eq!(params["vae_decode_tile_size"], 256);
        assert_eq!(params["vae_overlap"], 127);
        assert_eq!(params["scale"], 2);
        assert_eq!(params["precision"], "fp8");
    }
}
