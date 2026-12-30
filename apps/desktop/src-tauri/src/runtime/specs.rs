use super::dto::non_null_params;
use super::{AppRuntime, SubmitJobInput, VideoStageInput};
use hinomo_core::domain::{recommended_params, HardwareTier, Stage, StageOrder};
use hinomo_runtime::pipeline::{
    validate_mask_regions, MosaicKukkiriLtxParams, MosaicKukkiriParams, UpscaleSeedVr2Params,
    UpscaleTspanParams, VideoStageSpec, WatermarkDiffuEraserParams,
    MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID, MOSAIC_KUKKIRI_LTX_ENGINE_ID, MOSAIC_LADA_ENGINE_ID,
    UPSCALE_FLASHVSR_PLUS_ENGINE_ID, UPSCALE_SEEDVR2_3B_ENGINE_ID, UPSCALE_SEEDVR2_7B_ENGINE_ID,
    UPSCALE_TSPAN_ENGINE_ID, WATERMARK_DIFFUERASER_ENGINE_ID, WATERMARK_LAMA_ENGINE_ID,
    WATERMARK_PROPAINTERX_ENGINE_ID,
};
use std::path::PathBuf;

impl AppRuntime {
    /// Validate before resolving any engine paths. Only kukkiri needs an internal H.264 pass.
    pub(super) fn validate_video_stages(&self, stages: &[VideoStageInput]) -> Result<bool, String> {
        if !self.apple_mps() {
            return Ok(false);
        }
        if stages.is_empty() {
            return Err("Select at least one video stage on Apple Silicon".into());
        }
        let mut order = Vec::with_capacity(stages.len());
        for input in stages {
            let (stage, engine) = match input {
                VideoStageInput::WatermarkRemoval {
                    engine_id,
                    auto_detect,
                    ..
                } => {
                    if auto_detect
                        .as_ref()
                        .is_some_and(|cfg| cfg["enabled"] == true)
                    {
                        return Err("Apple Silicon requires manual watermark masks".into());
                    }
                    (Stage::WatermarkRemoval, engine_id)
                }
                VideoStageInput::MosaicRestoration {
                    engine_id, model, ..
                } => {
                    let expected = match engine_id.as_str() {
                        MOSAIC_LADA_ENGINE_ID => "basicvsrpp-v1.2",
                        MOSAIC_KUKKIRI_LTX_ENGINE_ID => "kiyo-ltx-v1.2",
                        _ => "kiyo-v4",
                    };
                    if model.as_deref().is_some_and(|name| name != expected) {
                        return Err("Unsupported mosaic model on Apple Silicon".into());
                    }
                    (Stage::MosaicRestoration, engine_id)
                }
                VideoStageInput::Upscaling { engine_id, .. } => (Stage::Upscaling, engine_id),
            };
            self.catalog
                .gpu_requirement(engine, Some(stage), 0)
                .map_err(|err| err.to_string())?;
            order.push(stage);
        }
        StageOrder::new(order).map_err(|error| error.to_string())?;
        Ok(stages.iter().any(|stage| matches!(stage,
            VideoStageInput::MosaicRestoration { engine_id, .. } if matches!(engine_id.as_str(), MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID | MOSAIC_KUKKIRI_LTX_ENGINE_ID))))
    }

    pub(super) fn build_stage_specs(
        &self,
        input: &SubmitJobInput,
    ) -> Result<(StageOrder, Vec<VideoStageSpec>), String> {
        let stage_inputs = if input.stages.is_empty() {
            vec![VideoStageInput::WatermarkRemoval {
                allow_download: true,
                keep_zones: Default::default(),
                auto_detect: Default::default(),
                neighbor_length: Default::default(),
                ref_stride: Default::default(),
                subvideo_length: Default::default(),
                raft_iter: Default::default(),
                mask_dilation: Default::default(),
                fp16: Default::default(),
                engine_id: WATERMARK_LAMA_ENGINE_ID.to_owned(),
                mask_regions: input.mask_regions.clone(),
                crop_padding: Some(input.crop_padding),
                chunk_frames: None,
                max_img_size: None,
                num_inference_steps: None,
                model_path: None,
                dry_run_inpaint: input.dry_run_inpaint,
            }]
        } else {
            input.stages.clone()
        };

        self.video_specs(stage_inputs, input.hardware_tier)
    }
    pub(super) fn video_specs(
        &self,
        stage_inputs: Vec<VideoStageInput>,
        hardware_tier: Option<HardwareTier>,
    ) -> Result<(StageOrder, Vec<VideoStageSpec>), String> {
        let mut order = Vec::with_capacity(stage_inputs.len());
        let mut specs = Vec::with_capacity(stage_inputs.len());
        for stage_input in stage_inputs {
            match stage_input {
                VideoStageInput::WatermarkRemoval {
                    keep_zones,
                    allow_download,
                    auto_detect,
                    neighbor_length,
                    ref_stride,
                    subvideo_length,
                    raft_iter,
                    mask_dilation,
                    fp16,
                    engine_id,
                    mask_regions,
                    crop_padding,
                    chunk_frames,
                    max_img_size,
                    num_inference_steps,
                    model_path,
                    dry_run_inpaint,
                } => {
                    let model_path = match engine_id.as_str() {
                        WATERMARK_DIFFUERASER_ENGINE_ID | WATERMARK_PROPAINTERX_ENGINE_ID
                            if model_path
                                .as_ref()
                                .is_none_or(|p| p.to_string_lossy().trim().is_empty()) =>
                        {
                            self.installer
                                .saved_model(&engine_id)
                                .map_err(|e| e.to_string())?
                        }
                        _ => model_path,
                    };
                    if !keep_zones.is_empty() {
                        validate_mask_regions(&keep_zones).map_err(|e| e.to_string())?;
                    }
                    let auto_enabled = match &auto_detect {
                        None => false,
                        Some(cfg) => cfg
                            .get("enabled")
                            .and_then(|v| v.as_bool())
                            .ok_or("auto_detect.enabled must be a boolean")?,
                    };
                    if let Some(cfg) = &auto_detect {
                        let valid = |key: &str| {
                            cfg[key].as_array().is_some_and(|values| {
                                !values.is_empty()
                                    && values.iter().all(|v| {
                                        v.as_str().is_some_and(|s| {
                                            !s.trim().is_empty() && s.trim() != "re:"
                                        })
                                    })
                            })
                        };
                        match cfg["backend"].as_str().unwrap_or("auto") {
                            "ocr" if !valid("target_texts") => {
                                return Err("INVALID_INPUT: OCR requires explicit target_texts; visual prompts are unsupported".into());
                            }
                            "auto" | "florence2"
                                if auto_enabled
                                    && mask_regions.is_empty()
                                    && !valid("target_texts")
                                    && !valid("prompts") =>
                            {
                                return Err("INVALID_INPUT: auto_detect requires target_texts or prompts without a manual mask".into());
                            }
                            _ => {}
                        }
                    }
                    if engine_id != WATERMARK_PROPAINTERX_ENGINE_ID
                        && (auto_enabled || !keep_zones.is_empty())
                    {
                        return Err("auto_detect and keep_zones require ProPainterX".into());
                    }
                    if !mask_regions.is_empty() || !auto_enabled {
                        validate_mask_regions(&mask_regions).map_err(|e| e.to_string())?;
                    }
                    let mut mask_params = non_null_params(
                        serde_json::json!({"mask_regions":mask_regions,"auto_detect":auto_detect}),
                    );
                    if !keep_zones.is_empty() {
                        mask_params.insert("keep_zones".into(), serde_json::json!(keep_zones));
                    }
                    match engine_id.as_str() {
                        WATERMARK_PROPAINTERX_ENGINE_ID => {
                            if [
                                (neighbor_length, 2),
                                (ref_stride, 1),
                                (subvideo_length, 2),
                                (raft_iter, 1),
                                (mask_dilation, 0),
                                (crop_padding, 0),
                            ]
                            .into_iter()
                            .any(|(value, min)| value.is_some_and(|n| !(min..=4096).contains(&n)))
                                || model_path
                                    .as_ref()
                                    .is_some_and(|p| p.to_string_lossy().trim().is_empty())
                            {
                                return Err("invalid ProPainterX frame parameters".into());
                            }
                            let command = self.resolve_engine_command(&engine_id)?;
                            let mut params = mask_params;
                            let options = serde_json::json!({
                                "allow_download":allow_download,
                                "neighbor_length": neighbor_length,
                                "ref_stride": ref_stride,
                                "subvideo_length": subvideo_length,
                                "raft_iter": raft_iter,
                                "mask_dilation": mask_dilation,
                                "fp16": if self.apple_mps() { Some(false) } else { fp16 },
                                "crop_padding": crop_padding,
                                "dry_run_inpaint": dry_run_inpaint,
                                "model_path": model_path,
                            });
                            params.extend(non_null_params(options));
                            order.push(Stage::WatermarkRemoval);
                            specs.push(VideoStageSpec::custom(
                                Stage::WatermarkRemoval,
                                engine_id,
                                command,
                                params,
                            ));
                        }
                        WATERMARK_LAMA_ENGINE_ID => {
                            let command = self.resolve_engine_command(&engine_id)?;
                            let mut params = mask_params;
                            if self.apple_mps() {
                                params.insert(
                                    "allow_download".into(),
                                    serde_json::json!(allow_download),
                                );
                            }
                            if let Some(padding) = crop_padding {
                                params.insert("crop_padding".into(), serde_json::json!(padding));
                            }
                            params.insert(
                                "dry_run_inpaint".into(),
                                serde_json::json!(dry_run_inpaint),
                            );
                            let mut spec = VideoStageSpec::custom(
                                Stage::WatermarkRemoval,
                                engine_id,
                                command,
                                params,
                            );
                            spec.artifact_name = Some(PathBuf::from("watermark-lama.mkv"));
                            order.push(Stage::WatermarkRemoval);
                            specs.push(spec);
                        }
                        WATERMARK_DIFFUERASER_ENGINE_ID => {
                            let command = self.resolve_engine_command(&engine_id)?;
                            let (crop_padding, chunk_frames, max_img_size, num_inference_steps) =
                                if self.apple_mps() {
                                    (Some(0), Some(22), Some(512), Some(2))
                                } else {
                                    (
                                        crop_padding,
                                        chunk_frames,
                                        max_img_size,
                                        num_inference_steps,
                                    )
                                };
                            let defaults = hardware_tier
                                .map(|tier| {
                                    recommended_params(WATERMARK_DIFFUERASER_ENGINE_ID, tier)
                                })
                                .unwrap_or_default();
                            let effective_padding = crop_padding.unwrap_or_else(|| {
                                defaults
                                    .get("crop_padding")
                                    .and_then(serde_json::Value::as_u64)
                                    .unwrap_or(64) as u32
                            });
                            let effective_chunk = chunk_frames.unwrap_or_else(|| {
                                defaults
                                    .get("chunk_frames")
                                    .and_then(serde_json::Value::as_u64)
                                    .unwrap_or(16) as u32
                            });
                            let effective_max_img = max_img_size.unwrap_or_else(|| {
                                defaults
                                    .get("max_img_size")
                                    .and_then(serde_json::Value::as_u64)
                                    .unwrap_or(960) as u32
                            });
                            let effective_steps = num_inference_steps.unwrap_or_else(|| {
                                defaults
                                    .get("num_inference_steps")
                                    .and_then(serde_json::Value::as_u64)
                                    .unwrap_or(2) as u32
                            });
                            if let Some(path) = &model_path {
                                if path.as_os_str().is_empty() {
                                    return Err("DiffuEraser model_path cannot be empty".to_owned());
                                }
                            }
                            WatermarkDiffuEraserParams {
                                mask_regions,
                                crop_padding: effective_padding,
                                chunk_frames: effective_chunk,
                                max_img_size: effective_max_img,
                                num_inference_steps: effective_steps,
                                dry_run_inpaint,
                            }
                            .validate_settings()
                            .map_err(|error| error.to_string())?;
                            let mut params = mask_params;
                            if self.apple_mps() {
                                params.insert(
                                    "allow_download".into(),
                                    serde_json::json!(allow_download),
                                );
                            }
                            if let Some(padding) = crop_padding {
                                params.insert("crop_padding".into(), serde_json::json!(padding));
                            }
                            if let Some(frames) = chunk_frames {
                                params.insert("chunk_frames".into(), serde_json::json!(frames));
                            }
                            if let Some(size) = max_img_size {
                                params.insert("max_img_size".into(), serde_json::json!(size));
                            }
                            if let Some(steps) = num_inference_steps {
                                params
                                    .insert("num_inference_steps".into(), serde_json::json!(steps));
                            }
                            if let Some(path) = model_path {
                                params.insert(
                                    "model_path".into(),
                                    serde_json::json!(path.to_string_lossy()),
                                );
                            }
                            params.insert(
                                "dry_run_inpaint".into(),
                                serde_json::json!(dry_run_inpaint),
                            );
                            let mut spec = VideoStageSpec::custom(
                                Stage::WatermarkRemoval,
                                engine_id,
                                command,
                                params,
                            );
                            spec.artifact_name = Some(PathBuf::from("watermark-diffueraser.mkv"));
                            order.push(Stage::WatermarkRemoval);
                            specs.push(spec);
                        }
                        other => return Err(format!("unsupported watermark Engine: {other}")),
                    }
                }
                VideoStageInput::MosaicRestoration {
                    engine_id,
                    model,
                    sensitivity,
                    staged_mode,
                    staged_passes,
                    min_free_vram_mb,
                    skip_check,
                    allow_download,
                    dry_run_restore,
                } => match engine_id.as_str() {
                    MOSAIC_LADA_ENGINE_ID if self.apple_mps() => {
                        if sensitivity.is_some()
                            || staged_mode.is_some()
                            || staged_passes.is_some()
                            || min_free_vram_mb.is_some()
                            || skip_check
                            || dry_run_restore
                        {
                            return Err("kukkiri settings are unavailable with lada".into());
                        }
                        let command = self.resolve_engine_command(&engine_id)?;
                        let mut spec = VideoStageSpec::custom(
                            Stage::MosaicRestoration,
                            engine_id,
                            command,
                            serde_json::Map::new(),
                        );
                        spec.artifact_name = Some(PathBuf::from("mosaic-lada-basicvsrpp.mkv"));
                        order.push(Stage::MosaicRestoration);
                        specs.push(spec);
                    }
                    MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID => {
                        let command = self.resolve_engine_command(&engine_id)?;
                        let defaults = hardware_tier
                            .map(|tier| recommended_params(MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID, tier))
                            .unwrap_or_default();
                        let effective_model = model.clone().unwrap_or_else(|| {
                            defaults
                                .get("model")
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or("kiyo-v4")
                                .to_owned()
                        });
                        let effective_sensitivity = sensitivity.clone().unwrap_or_else(|| {
                            defaults
                                .get("sensitivity")
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or("high")
                                .to_owned()
                        });
                        MosaicKukkiriParams {
                            model: effective_model,
                            sensitivity: effective_sensitivity,
                            skip_check,
                            dry_run_restore,
                        }
                        .validate()
                        .map_err(|error| error.to_string())?;
                        let mut params = serde_json::Map::new();
                        if let Some(model) = model {
                            params.insert("model".into(), serde_json::json!(model));
                        }
                        if let Some(sensitivity) = sensitivity {
                            params.insert("sensitivity".into(), serde_json::json!(sensitivity));
                        }
                        if self.apple_mps() && !allow_download {
                            params.insert("allow_download".into(), serde_json::json!(false));
                        }
                        params.insert("skip_check".into(), serde_json::json!(skip_check));
                        params.insert("dry_run_restore".into(), serde_json::json!(dry_run_restore));
                        let mut spec = VideoStageSpec::custom(
                            Stage::MosaicRestoration,
                            engine_id,
                            command,
                            params,
                        );
                        spec.artifact_name = Some(PathBuf::from("mosaic-kukkiri-kiyo-v4.mkv"));
                        order.push(Stage::MosaicRestoration);
                        specs.push(spec);
                    }
                    MOSAIC_KUKKIRI_LTX_ENGINE_ID => {
                        let command = self.resolve_engine_command(&engine_id)?;
                        let defaults = hardware_tier
                            .map(|tier| recommended_params(MOSAIC_KUKKIRI_LTX_ENGINE_ID, tier))
                            .unwrap_or_default();
                        let effective_model = model.clone().unwrap_or_else(|| {
                            defaults
                                .get("model")
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or("kiyo-ltx-v1.2")
                                .to_owned()
                        });
                        let effective_sensitivity = sensitivity.clone().unwrap_or_else(|| {
                            defaults
                                .get("sensitivity")
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or("high")
                                .to_owned()
                        });
                        let effective_staged_mode = staged_mode.clone().unwrap_or_else(|| {
                            defaults
                                .get("staged_mode")
                                .and_then(serde_json::Value::as_str)
                                .unwrap_or("auto")
                                .to_owned()
                        });
                        let effective_staged_passes = staged_passes.unwrap_or_else(|| {
                            defaults
                                .get("staged_passes")
                                .and_then(serde_json::Value::as_u64)
                                .unwrap_or(3) as u32
                        });
                        let effective_min_free_vram_mb = min_free_vram_mb.unwrap_or(7680);
                        MosaicKukkiriLtxParams {
                            model: effective_model,
                            sensitivity: effective_sensitivity,
                            staged_mode: effective_staged_mode,
                            staged_passes: effective_staged_passes,
                            min_free_vram_mb: effective_min_free_vram_mb,
                            skip_check,
                            dry_run_restore,
                        }
                        .validate()
                        .map_err(|error| error.to_string())?;
                        let mut params = serde_json::Map::new();
                        params.insert(
                            "model".into(),
                            serde_json::json!(model.unwrap_or_else(|| "kiyo-ltx-v1.2".to_owned())),
                        );
                        if let Some(sensitivity) = sensitivity {
                            params.insert("sensitivity".into(), serde_json::json!(sensitivity));
                        }
                        if let Some(mode) = staged_mode {
                            params.insert("staged_mode".into(), serde_json::json!(mode));
                        }
                        if let Some(passes) = staged_passes {
                            params.insert("staged_passes".into(), serde_json::json!(passes));
                        }
                        if let Some(min_vram) = min_free_vram_mb {
                            params.insert("min_free_vram_mb".into(), serde_json::json!(min_vram));
                        }
                        if self.apple_mps() && !allow_download {
                            params.insert("allow_download".into(), serde_json::json!(false));
                        }
                        params.insert("skip_check".into(), serde_json::json!(skip_check));
                        params.insert("dry_run_restore".into(), serde_json::json!(dry_run_restore));
                        let mut spec = VideoStageSpec::custom(
                            Stage::MosaicRestoration,
                            engine_id,
                            command,
                            params,
                        );
                        spec.artifact_name = Some(PathBuf::from("mosaic-kukkiri-kiyo-ltx-v12.mkv"));
                        order.push(Stage::MosaicRestoration);
                        specs.push(spec);
                    }
                    other => return Err(format!("unsupported mosaic Engine: {other}")),
                },
                VideoStageInput::Upscaling {
                    mode,
                    sparse_ratio,
                    local_range,
                    color_fix,
                    engine_id,
                    scale,
                    output_size,
                    tile_size,
                    tile_overlap,
                    precision,
                    attention,
                    color_correction,
                    vae_encode_tile_size,
                    vae_decode_tile_size,
                    vae_overlap,
                    batch_size,
                    blocks_to_swap,
                    model_path,
                    dry_run_upscale,
                } => match engine_id.as_str() {
                    UPSCALE_FLASHVSR_PLUS_ENGINE_ID => {
                        let command = self.resolve_engine_command(&engine_id)?;
                        let params = non_null_params(serde_json::json!({
                            "scale": scale,
                            "output_size": output_size,
                            "tile_size": tile_size,
                            "tile_overlap": tile_overlap,
                            "attention": attention,
                            "mode": mode,
                            "sparse_ratio": sparse_ratio,
                            "local_range": local_range,
                            "color_fix": color_fix,
                            "model_path": model_path,
                            "dry_run_upscale": dry_run_upscale,
                        }));
                        order.push(Stage::Upscaling);
                        specs.push(VideoStageSpec::custom(
                            Stage::Upscaling,
                            engine_id,
                            command,
                            params,
                        ));
                    }
                    UPSCALE_TSPAN_ENGINE_ID => {
                        let command = self.resolve_engine_command(&engine_id)?;
                        let defaults = hardware_tier
                            .map(|tier| recommended_params(UPSCALE_TSPAN_ENGINE_ID, tier))
                            .unwrap_or_default();
                        let effective_scale = scale.unwrap_or_else(|| {
                            defaults
                                .get("scale")
                                .and_then(serde_json::Value::as_f64)
                                .unwrap_or(2.0)
                        });
                        let effective_tile_size = tile_size.unwrap_or_else(|| {
                            defaults
                                .get("tile_size")
                                .and_then(serde_json::Value::as_u64)
                                .unwrap_or(512) as u32
                        });
                        let effective_tile_overlap = tile_overlap.unwrap_or_else(|| {
                            defaults
                                .get("tile_overlap")
                                .and_then(serde_json::Value::as_u64)
                                .unwrap_or(32) as u32
                        });
                        UpscaleTspanParams {
                            scale: effective_scale,
                            output_size,
                            tile_size: effective_tile_size,
                            tile_overlap: effective_tile_overlap,
                            model_path: model_path.clone(),
                            dry_run_upscale,
                        }
                        .validate()
                        .map_err(|error| error.to_string())?;
                        let mut params = non_null_params(serde_json::json!({
                            "scale": scale,
                            "output_size": output_size,
                        }));
                        if let Some(tile_size) = tile_size {
                            params.insert("tile_size".into(), serde_json::json!(tile_size));
                        }
                        if let Some(tile_overlap) = tile_overlap {
                            params.insert("tile_overlap".into(), serde_json::json!(tile_overlap));
                        }
                        if let Some(path) = model_path {
                            params.insert(
                                "model_path".into(),
                                serde_json::json!(path.to_string_lossy()),
                            );
                        }
                        params.insert("dry_run_upscale".into(), serde_json::json!(dry_run_upscale));
                        let mut spec =
                            VideoStageSpec::custom(Stage::Upscaling, engine_id, command, params);
                        spec.artifact_name = Some(PathBuf::from("upscale-tspan.mkv"));
                        order.push(Stage::Upscaling);
                        specs.push(spec);
                    }
                    UPSCALE_SEEDVR2_3B_ENGINE_ID | UPSCALE_SEEDVR2_7B_ENGINE_ID => {
                        let command = self.resolve_engine_command(&engine_id)?;
                        let model_path = match model_path {
                            Some(p) if !p.as_os_str().is_empty() => Some(p),
                            _ => self
                                .installer
                                .saved_model(&engine_id)
                                .map_err(|e| e.to_string())?,
                        };
                        let is_7b = engine_id == UPSCALE_SEEDVR2_7B_ENGINE_ID;
                        let defaults = hardware_tier
                            .map(|tier| recommended_params(&engine_id, tier))
                            .unwrap_or_default();
                        let effective = UpscaleSeedVr2Params {
                            scale: scale.unwrap_or_else(|| {
                                defaults
                                    .get("scale")
                                    .and_then(serde_json::Value::as_f64)
                                    .unwrap_or(2.0)
                            }),
                            output_size,
                            precision: precision.clone().unwrap_or_else(|| {
                                defaults
                                    .get("precision")
                                    .and_then(serde_json::Value::as_str)
                                    .unwrap_or("fp8")
                                    .to_owned()
                            }),
                            attention: attention.clone().unwrap_or_else(|| {
                                defaults
                                    .get("attention")
                                    .and_then(serde_json::Value::as_str)
                                    .unwrap_or("sdpa")
                                    .to_owned()
                            }),
                            color_correction: color_correction.clone().unwrap_or_else(|| {
                                defaults
                                    .get("color_correction")
                                    .and_then(serde_json::Value::as_str)
                                    .unwrap_or("lab")
                                    .to_owned()
                            }),
                            vae_encode_tile_size: vae_encode_tile_size.unwrap_or_else(|| {
                                defaults
                                    .get("vae_encode_tile_size")
                                    .and_then(serde_json::Value::as_u64)
                                    .unwrap_or(512) as u32
                            }),
                            vae_decode_tile_size: vae_decode_tile_size.unwrap_or_else(|| {
                                defaults
                                    .get("vae_decode_tile_size")
                                    .and_then(serde_json::Value::as_u64)
                                    .unwrap_or(512) as u32
                            }),
                            vae_overlap: vae_overlap.unwrap_or_else(|| {
                                defaults
                                    .get("vae_overlap")
                                    .and_then(serde_json::Value::as_u64)
                                    .unwrap_or(64) as u32
                            }),
                            batch_size: batch_size.unwrap_or_else(|| {
                                defaults
                                    .get("batch_size")
                                    .and_then(serde_json::Value::as_u64)
                                    .unwrap_or(if is_7b { 1 } else { 5 })
                                    as u32
                            }),
                            blocks_to_swap: blocks_to_swap.unwrap_or_else(|| {
                                defaults
                                    .get("blocks_to_swap")
                                    .and_then(serde_json::Value::as_u64)
                                    .unwrap_or(if is_7b { 16 } else { 0 })
                                    as u32
                            }),
                            model_path: model_path.clone(),
                            dry_run_upscale,
                        };
                        effective.validate().map_err(|error| error.to_string())?;
                        let mut params = non_null_params(serde_json::json!({
                            "scale": scale,
                            "output_size": output_size,
                            "batch_constraint": "4n+1",
                        }));
                        if let Some(precision) = precision {
                            params.insert("precision".into(), serde_json::json!(precision));
                        }
                        if let Some(attention) = attention {
                            params.insert("attention".into(), serde_json::json!(attention));
                        }
                        if let Some(color_correction) = color_correction {
                            params.insert(
                                "color_correction".into(),
                                serde_json::json!(color_correction),
                            );
                        }
                        if let Some(tile) = vae_encode_tile_size {
                            params.insert("vae_encode_tile_size".into(), serde_json::json!(tile));
                        }
                        if let Some(tile) = vae_decode_tile_size {
                            params.insert("vae_decode_tile_size".into(), serde_json::json!(tile));
                        }
                        if let Some(overlap) = vae_overlap {
                            params.insert("vae_overlap".into(), serde_json::json!(overlap));
                        }
                        if let Some(batch) = batch_size {
                            params.insert("batch_size".into(), serde_json::json!(batch));
                        }
                        if let Some(swap) = blocks_to_swap {
                            params.insert("blocks_to_swap".into(), serde_json::json!(swap));
                        }
                        if let Some(path) = model_path {
                            params.insert(
                                "model_path".into(),
                                serde_json::json!(path.to_string_lossy()),
                            );
                        }
                        params.insert("dry_run_upscale".into(), serde_json::json!(dry_run_upscale));
                        let artifact_name = if is_7b {
                            "upscale-seedvr2-7b.mkv"
                        } else {
                            "upscale-seedvr2-3b.mkv"
                        };
                        let mut spec =
                            VideoStageSpec::custom(Stage::Upscaling, engine_id, command, params);
                        spec.artifact_name = Some(PathBuf::from(artifact_name));
                        order.push(Stage::Upscaling);
                        specs.push(spec);
                    }
                    other => return Err(format!("unsupported upscaling Engine: {other}")),
                },
            }
        }
        let stage_order = StageOrder::new(order).map_err(|error| error.to_string())?;
        for spec in &mut specs {
            spec.params = hinomo_runtime::pipeline::resolve_video_params(
                &self.catalog,
                &spec.engine_id,
                hardware_tier,
                &spec.params,
            )
            .map_err(|e| e.to_string())?;
        }
        Ok((stage_order, specs))
    }
}
