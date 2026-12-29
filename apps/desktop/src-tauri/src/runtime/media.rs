use super::{
    AppRuntime, FrameResponse, HardwareTierResponse, PreviewFramePairDto, PreviewProgressEvent,
    PreviewSampleInput, PreviewSampleResponse, ProbeMediaResponse,
};
use crate::operations::{OperationKind, OperationState};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use hinomo_core::domain::{
    recommended_params, ClipRange, HardwareTier, PreviewSample, PrivateMode, SourceMedia,
};
use hinomo_media::NvencCodec;
use hinomo_runtime::pipeline::{
    PipelineError, PreviewStagesRequest, VideoStageSpec, WatermarkLamaParams,
    MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID, MOSAIC_KUKKIRI_LTX_ENGINE_ID,
    UPSCALE_FLASHVSR_PLUS_ENGINE_ID, UPSCALE_SEEDVR2_3B_ENGINE_ID, UPSCALE_SEEDVR2_7B_ENGINE_ID,
    UPSCALE_TSPAN_ENGINE_ID, WATERMARK_DIFFUERASER_ENGINE_ID, WATERMARK_LAMA_ENGINE_ID,
    WATERMARK_PROPAINTERX_ENGINE_ID,
};
use hinomo_runtime::supervisor::detect_hardware_tier as runtime_detect_hardware_tier;
use hinomo_runtime::supervisor::{DetectedHardwareTier, GpuVendor};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn hardware_tier_key(tier: HardwareTier) -> &'static str {
    match tier {
        HardwareTier::Below8Gb => "tier_below_8gb",
        HardwareTier::Gb8 => "tier_8gb",
        HardwareTier::Gb12 => "tier_12gb",
        HardwareTier::Gb16 => "tier_16gb",
        HardwareTier::Gb24Plus => "tier_24gb_plus",
    }
}

fn hardware_tier_label(tier: HardwareTier) -> &'static str {
    match tier {
        HardwareTier::Below8Gb => "<8 GB",
        HardwareTier::Gb8 => "8 GB",
        HardwareTier::Gb12 => "12 GB",
        HardwareTier::Gb16 => "16 GB",
        HardwareTier::Gb24Plus => "24 GB+",
    }
}

fn preset_map_for_tier(
    tier: HardwareTier,
) -> BTreeMap<String, serde_json::Map<String, serde_json::Value>> {
    let mut map = BTreeMap::new();
    for engine_id in [
        WATERMARK_PROPAINTERX_ENGINE_ID,
        UPSCALE_FLASHVSR_PLUS_ENGINE_ID,
        WATERMARK_LAMA_ENGINE_ID,
        WATERMARK_DIFFUERASER_ENGINE_ID,
        MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID,
        MOSAIC_KUKKIRI_LTX_ENGINE_ID,
        UPSCALE_TSPAN_ENGINE_ID,
        UPSCALE_SEEDVR2_3B_ENGINE_ID,
        UPSCALE_SEEDVR2_7B_ENGINE_ID,
    ] {
        map.insert(engine_id.to_owned(), recommended_params(engine_id, tier));
    }
    map
}

fn png_data_url(bytes: &[u8]) -> String {
    format!("data:image/png;base64,{}", BASE64.encode(bytes))
}

impl AppRuntime {
    pub async fn detect_hardware_tier(&self) -> HardwareTierResponse {
        let info = self.gpu_monitor.device_info().await;
        if let Some(ref dev) = info {
            if let Ok(mut guard) = self.cached_gpu_info.lock() {
                *guard = Some(dev.clone());
            }
        }
        let supported_codecs = {
            let cached = self.supported_codecs.lock().ok().and_then(|g| g.clone());
            if let Some(codecs) = cached {
                codecs
            } else {
                let tools = self.current_media_tools();
                let backend = self.encoder_backend;
                let detected_codecs =
                    tokio::task::spawn_blocking(move || tools.detect_supported_codecs(backend))
                        .await
                        .unwrap_or_else(|_| {
                            vec![NvencCodec::Hevc, NvencCodec::Av1, NvencCodec::H264]
                        });
                if let Ok(mut guard) = self.supported_codecs.lock() {
                    *guard = Some(detected_codecs.clone());
                }
                detected_codecs
            }
        };
        let gpu_vendor = info.as_ref().map_or(GpuVendor::Unknown, |d| d.vendor);
        let gpu_name = info.as_ref().map(|d| d.name.clone());
        let gpu_arch = info.as_ref().and_then(|d| d.arch.clone());
        let compute_backend = self.compute_backend.label().to_owned();
        let detection = match info {
            Some(gpu) => Ok(DetectedHardwareTier {
                tier: HardwareTier::from_vram_mb(gpu.total_vram_mb),
                total_vram_mb: gpu.total_vram_mb,
                available_vram_mb: gpu.available_vram_mb,
            }),
            None => runtime_detect_hardware_tier(self.gpu_monitor.as_ref()).await,
        };
        match detection {
            Ok(detected) => HardwareTierResponse {
                detected: true,
                tier: detected.tier,
                tier_key: hardware_tier_key(detected.tier).to_owned(),
                tier_label: hardware_tier_label(detected.tier).to_owned(),
                total_vram_mb: detected.total_vram_mb,
                available_vram_mb: detected.available_vram_mb,
                recommended_params: preset_map_for_tier(detected.tier),
                gpu_vendor,
                gpu_name,
                gpu_arch,
                encoder_backend: self.encoder_backend,
                compute_backend,
                supported_codecs,
            },
            Err(_) => {
                let fallback = HardwareTier::Below8Gb;
                HardwareTierResponse {
                    detected: false,
                    tier: fallback,
                    tier_key: hardware_tier_key(fallback).to_owned(),
                    tier_label: hardware_tier_label(fallback).to_owned(),
                    total_vram_mb: 0,
                    available_vram_mb: 0,
                    recommended_params: preset_map_for_tier(fallback),
                    gpu_vendor,
                    gpu_name,
                    gpu_arch,
                    encoder_backend: self.encoder_backend,
                    compute_backend,
                    supported_codecs,
                }
            }
        }
    }

    pub async fn probe_media(&self, path: PathBuf) -> Result<ProbeMediaResponse, String> {
        let work = self.begin_protected_work()?;
        let tools = self.current_media_tools();
        tokio::task::spawn_blocking(move || {
            let _work = work;
            let media_info = tools.probe(&path).map_err(|error| error.to_string())?;
            let duration_ms = (media_info.duration_seconds * 1000.0).floor() as u64;
            let preview_timestamp_ms = (duration_ms / 2).min(1000);
            let png = tools
                .extract_frame_png(&path, preview_timestamp_ms)
                .map_err(|error| error.to_string())?;
            Ok(ProbeMediaResponse {
                path,
                media_info,
                preview_frame_data_url: png_data_url(&png),
                preview_timestamp_ms,
            })
        })
        .await
        .map_err(|_| "media probe task failed".to_string())?
    }

    pub async fn extract_preview_frame(
        &self,
        path: PathBuf,
        timestamp_ms: u64,
    ) -> Result<FrameResponse, String> {
        let work = self.begin_protected_work()?;
        let tools = self.current_media_tools();
        tokio::task::spawn_blocking(move || {
            let _work = work;
            let png = tools
                .extract_frame_png(&path, timestamp_ms)
                .map_err(|error| error.to_string())?;
            Ok(FrameResponse {
                timestamp_ms,
                data_url: png_data_url(&png),
            })
        })
        .await
        .map_err(|_| "frame extraction task failed".to_string())?
    }

    pub fn cancel_preview_sample(&self) -> Result<(), String> {
        self.request_cancel_preview().map(drop)
    }

    pub(crate) fn request_cancel_preview(&self) -> Result<PreviewProgressEvent, String> {
        self.operations.request_cancel_preview().map(Into::into)
    }

    pub async fn run_preview_sample(
        &self,
        input: PreviewSampleInput,
    ) -> Result<PreviewSampleResponse, String> {
        self.run_preview_sample_with_progress(input, |_| {}).await
    }

    pub async fn run_preview_sample_with_progress(
        &self,
        input: PreviewSampleInput,
        mut on_progress: impl FnMut(PreviewProgressEvent) + Send,
    ) -> Result<PreviewSampleResponse, String> {
        let source_media = SourceMedia::new(input.source_path).map_err(|e| e.to_string())?;
        let range = ClipRange::new(input.start_ms, input.end_ms).map_err(|e| e.to_string())?;
        let sample = PreviewSample::new(range).map_err(|e| e.to_string())?;
        let legacy = input.stages.is_empty();
        let stages = if legacy {
            vec![VideoStageSpec::watermark_lama(
                self.resolve_lama_command()?,
                WatermarkLamaParams {
                    mask_regions: input.mask_regions,
                    crop_padding: input.crop_padding,
                    dry_run_inpaint: input.dry_run_inpaint,
                },
            )
            .map_err(|e| e.to_string())?]
        } else {
            self.video_specs(input.stages, input.hardware_tier)?.1
        };
        let order: Vec<_> = stages.iter().map(|s| s.stage).collect();
        let mut overall = 0.0_f64;
        let engines = stages.iter().map(|stage| stage.engine_id.clone()).collect();
        let (handle, cancel) = self.operations.start_many(
            OperationKind::Preview,
            engines,
            "preparing",
            "Preparing preview",
            None,
            true,
        )?;
        let _work = self.begin_protected_work()?;
        let id = &handle.initial.operation_id;
        on_progress(handle.initial.clone().into());
        let result = self
            .scheduler
            .run_preview_sample_with_control(
                &self.current_media_tools(),
                PreviewStagesRequest {
                    hardware_tier: if legacy { None } else { input.hardware_tier },
                    source_media,
                    sample,
                    stages,
                    private_mode: PrivateMode(input.private_mode),
                    frame_samples: input.frame_samples,
                },
                cancel,
                |engine, stage, report| {
                    if let Some(snapshot) = self.operations.update(id, |s| {
                        s.engine_id = engine.into();
                        s.current_item = Some(serde_json::json!(stage).as_str().unwrap().into());
                        s.message = report.message().unwrap_or("Processing preview").into();
                        if s.message.starts_with("downloading") {
                            s.phase = "downloading".into();
                            s.percent = None;
                            s.progress_scope =
                                hinomo_runtime::installer::ProgressScope::Indeterminate;
                        } else {
                            s.phase = "processing".into();
                            let index = order
                                .iter()
                                .position(|&item| item == stage)
                                .expect("scheduled preview stage");
                            let fraction = report.completed() as f64 / report.total().get() as f64;
                            overall =
                                overall.max(100.0 * (index as f64 + fraction) / order.len() as f64);
                            s.percent = Some(overall);
                            s.progress_scope = hinomo_runtime::installer::ProgressScope::Overall;
                        }
                    }) {
                        on_progress(snapshot.into());
                    }
                },
            )
            .await;
        let (state, message) = match &result {
            Ok(_) => (OperationState::Completed, "Preview completed"),
            Err(PipelineError::Cancelled) => (OperationState::Cancelled, "Preview cancelled"),
            Err(_) => (OperationState::Failed, "Preview failed"),
        };
        if let Some(snapshot) = self.operations.finish(id, state, message) {
            on_progress(snapshot.into());
        }
        let result = result.map_err(|e| e.to_string())?;
        Ok(PreviewSampleResponse {
            start_ms: result.start_ms,
            end_ms: result.end_ms,
            width: result.width,
            height: result.height,
            frames: result
                .frames
                .into_iter()
                .map(|pair| PreviewFramePairDto {
                    timestamp_ms: pair.timestamp_ms,
                    before_data_url: png_data_url(&pair.before_png),
                    after_data_url: png_data_url(&pair.after_png),
                })
                .collect(),
        })
    }
}
