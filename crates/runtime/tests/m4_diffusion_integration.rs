use async_trait::async_trait;
use hinomo_core::{
    domain::{ClipRange, HardwareTier, PreviewSample, PrivateMode, SourceMedia, Stage, StageOrder},
    job::JobState,
};
use hinomo_media::{ArtifactExpectation, MediaTools, NvencCodec};
use hinomo_runtime::{
    persistence::SqliteStore,
    pipeline::{
        build_video_pipeline_job, MosaicKukkiriLtxParams, PreviewStagesRequest,
        UpscaleSeedVr2Params, VideoPipelineJobSpec, VideoStageSpec, WatermarkDiffuEraserParams,
        MOSAIC_KUKKIRI_LTX_ENGINE_ID, UPSCALE_SEEDVR2_3B_ENGINE_ID, UPSCALE_SEEDVR2_7B_ENGINE_ID,
        WATERMARK_DIFFUERASER_ENGINE_ID,
    },
    scheduler::{FinalEncodeConfig, NoCompletionHook, Scheduler, SubmitOptions, VideoStage},
    supervisor::{
        ArtifactValidation, EngineCommand, GpuDeviceInfo, GpuMonitor, GpuVendor, RecoveryError,
        Supervisor, SupervisorConfig,
    },
    translate::{
        TranslateError, TranslationRequest, TranslationResponse, TranslationService,
        TranslationTransport,
    },
};
use serde_json::{json, Map, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::sync::mpsc;

struct FixedGpu {
    total_mb: u64,
    free_mb: u64,
}
#[async_trait]
impl GpuMonitor for FixedGpu {
    async fn available_vram_mb(&self) -> Result<u64, RecoveryError> {
        Ok(self.free_mb)
    }
    async fn total_vram_mb(&self) -> Result<u64, RecoveryError> {
        Ok(self.total_mb)
    }
}

struct UnusedTransport;
#[async_trait]
impl TranslationTransport for UnusedTransport {
    async fn complete(
        &self,
        _request: TranslationRequest<'_>,
    ) -> Result<TranslationResponse, TranslateError> {
        Err(TranslateError::Transport)
    }
}

mod video_dependencies;
use video_dependencies::python;

fn repository_path(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative)
        .canonicalize()
        .unwrap()
}

fn engine_cmd(relative: &str) -> EngineCommand {
    EngineCommand {
        env: Default::default(),
        program: python(),
        args: vec![repository_path(relative).into_os_string()],
    }
}

fn mock_cmd() -> EngineCommand {
    EngineCommand {
        env: Default::default(),
        program: python(),
        args: vec![
            repository_path("tests/fixtures/mock_engine.py").into_os_string(),
            "--serve".into(),
        ],
    }
}

fn dependencies_available() -> bool {
    video_dependencies::available(true)
}

fn make_watermarked_av_source(dir: &Path, name: &str) -> PathBuf {
    let source = dir.join(name);
    let output = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-n",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=660:sample_rate=48000",
            "-vf",
            "drawbox=x=192:y=168:w=80:h=36:color=white:t=fill",
            "-t",
            "3",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
        ])
        .arg(&source)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    source
}

fn make_scheduler_with_vram(
    root: &Path,
    free_mb: u64,
    total_mb: u64,
) -> (Scheduler, Arc<SqliteStore>, PathBuf) {
    make_scheduler_with_gpu(root, Arc::new(FixedGpu { total_mb, free_mb }))
}

fn make_scheduler_with_gpu(
    root: &Path,
    gpu: Arc<dyn GpuMonitor>,
) -> (Scheduler, Arc<SqliteStore>, PathBuf) {
    fs::create_dir_all(root).unwrap();
    let work_root = root.join("work");
    let private_root = root.join("private");
    let sqlite = Arc::new(SqliteStore::open(&root.join("state.sqlite")).unwrap());
    let supervisor = Supervisor::new(
        gpu,
        SupervisorConfig {
            cancel_grace: Duration::from_secs(5),
            io_timeout: Duration::from_secs(10),
            recovery_timeout: Duration::from_millis(200),
            recovery_interval: Duration::from_millis(20),
            attempt_timeout: Some(Duration::from_secs(120)),
            stderr_capacity: 16 * 1024,
        },
    );
    let translation = TranslationService::new(Arc::new(UnusedTransport), Duration::from_secs(30));
    let scheduler = Scheduler::new(
        supervisor,
        translation,
        sqlite.clone(),
        &work_root,
        &private_root,
        Arc::new(NoCompletionHook),
    )
    .unwrap();
    (scheduler, sqlite, work_root)
}

fn count_subdirs(root: &Path) -> usize {
    fs::read_dir(root)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .count()
}

fn mock_stage(stage: Stage, engine_id: &str, stage_id: &str, params: Value) -> VideoStage {
    let map: Map<String, Value> = params.as_object().unwrap().clone();
    VideoStage {
        stage,
        stage_id: stage_id.into(),
        engine_id: engine_id.into(),
        command: mock_cmd(),
        artifact_name: PathBuf::from(format!("{stage_id}.bin")),
        params: map,
        backoff: hinomo_core::domain::OomBackoffPolicy::for_engine(engine_id),
        required_vram_mb: 0,
        validation: ArtifactValidation::NonEmptyFile,
    }
}

#[tokio::test]
async fn oom_backoff_relaxes_all_three_diffusion_engines_and_blocks_floor_retry() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source.bin");
    fs::write(&source, b"synthetic").unwrap();
    let (scheduler, _, _) = make_scheduler_with_vram(root.path(), 24576, 24576);

    // 1) SeedVR2 3B (16GB default): 5->1, tile 512->256, blocks_to_swap 0->8.
    let seed_stage = mock_stage(
        Stage::Upscaling,
        UPSCALE_SEEDVR2_3B_ENGINE_ID,
        "seedvr2-oom",
        json!({
            "mode": "oom_once",
            "expected_backoff": {
                "batch_size": 1,
                "vae_encode_tile_size": 256,
                "vae_decode_tile_size": 256,
                "blocks_to_swap": 8
            }
        }),
    );
    let seed_res = scheduler
        .submit(hinomo_runtime::scheduler::JobRequest {
            job: hinomo_core::domain::Job {
                id: "job-oom-seedvr2".into(),
                source_media: SourceMedia::new(&source).unwrap(),
                clip_range: None,
                stage_order: StageOrder::new(vec![Stage::Upscaling]).unwrap(),
                output_directory: root.path().join("out-seed"),
                private_mode: PrivateMode(false),
            },
            stages: vec![seed_stage],
            translation: None,
            stt: None,
            stt_translation: None,
            subtitle_output: None,
            priority: 0,
        })
        .wait()
        .await
        .unwrap();
    assert_eq!(seed_res.state, JobState::Completed);
    assert_eq!(seed_res.attempts.len(), 2);
    let seed_delta = seed_res.attempts[1].oom_backoff.as_ref().unwrap();
    assert_eq!(seed_delta.before.batch_size, Some(5));
    assert_eq!(seed_delta.after.batch_size, Some(1));
    assert_eq!(seed_delta.before.vae_encode_tile_size, Some(512));
    assert_eq!(seed_delta.after.vae_encode_tile_size, Some(256));
    assert_eq!(seed_delta.before.vae_decode_tile_size, Some(512));
    assert_eq!(seed_delta.after.vae_decode_tile_size, Some(256));
    assert_eq!(seed_delta.before.blocks_to_swap, Some(0));
    assert_eq!(seed_delta.after.blocks_to_swap, Some(8));

    // 2) DiffuEraser: chunk_frames 16->8, max_img_size 960->720.
    let diffu_stage = mock_stage(
        Stage::WatermarkRemoval,
        WATERMARK_DIFFUERASER_ENGINE_ID,
        "diffu-oom",
        json!({
            "mode": "oom_once",
            "expected_backoff": {
                "chunk_frames": 8,
                "max_img_size": 720
            }
        }),
    );
    let diffu_res = scheduler
        .submit(hinomo_runtime::scheduler::JobRequest {
            job: hinomo_core::domain::Job {
                id: "job-oom-diffu".into(),
                source_media: SourceMedia::new(&source).unwrap(),
                clip_range: None,
                stage_order: StageOrder::new(vec![Stage::WatermarkRemoval]).unwrap(),
                output_directory: root.path().join("out-diffu"),
                private_mode: PrivateMode(false),
            },
            stages: vec![diffu_stage],
            translation: None,
            stt: None,
            stt_translation: None,
            subtitle_output: None,
            priority: 0,
        })
        .wait()
        .await
        .unwrap();
    assert_eq!(diffu_res.state, JobState::Completed);
    assert_eq!(diffu_res.attempts.len(), 2);
    let diffu_delta = diffu_res.attempts[1].oom_backoff.as_ref().unwrap();
    assert_eq!(diffu_delta.before.chunk_frames, Some(16));
    assert_eq!(diffu_delta.after.chunk_frames, Some(8));
    assert_eq!(diffu_delta.before.max_img_size, Some(960));
    assert_eq!(diffu_delta.after.max_img_size, Some(720));

    // 3) LTX-2.5: staged_mode single -> staged.
    let ltx_stage = mock_stage(
        Stage::MosaicRestoration,
        MOSAIC_KUKKIRI_LTX_ENGINE_ID,
        "ltx-oom",
        json!({
            "mode": "oom_once",
            "staged_mode": "single",
            "expected_backoff": {
                "staged_mode": "staged"
            }
        }),
    );
    let ltx_res = scheduler
        .submit(hinomo_runtime::scheduler::JobRequest {
            job: hinomo_core::domain::Job {
                id: "job-oom-ltx".into(),
                source_media: SourceMedia::new(&source).unwrap(),
                clip_range: None,
                stage_order: StageOrder::new(vec![Stage::MosaicRestoration]).unwrap(),
                output_directory: root.path().join("out-ltx"),
                private_mode: PrivateMode(false),
            },
            stages: vec![ltx_stage],
            translation: None,
            stt: None,
            stt_translation: None,
            subtitle_output: None,
            priority: 0,
        })
        .wait()
        .await
        .unwrap();
    assert_eq!(ltx_res.state, JobState::Completed);
    assert_eq!(ltx_res.attempts.len(), 2);
    let ltx_delta = ltx_res.attempts[1].oom_backoff.as_ref().unwrap();
    assert_eq!(ltx_delta.before.staged_mode.as_deref(), Some("single"));
    assert_eq!(ltx_delta.after.staged_mode.as_deref(), Some("staged"));

    // 4) Floor parameters: no retry when no further relaxation is possible.
    let floor_cases = vec![
        (
            Stage::Upscaling,
            UPSCALE_SEEDVR2_3B_ENGINE_ID,
            json!({
                "mode": "oom_once",
                "vae_encode_tile_size": 256,
                "vae_decode_tile_size": 256,
                "batch_size": 1,
                "blocks_to_swap": 32
            }),
        ),
        (
            Stage::WatermarkRemoval,
            WATERMARK_DIFFUERASER_ENGINE_ID,
            json!({
                "mode": "oom_once",
                "chunk_frames": 4,
                "max_img_size": 512
            }),
        ),
        (
            Stage::MosaicRestoration,
            MOSAIC_KUKKIRI_LTX_ENGINE_ID,
            json!({
                "mode": "oom_once",
                "staged_mode": "staged"
            }),
        ),
    ];
    for (idx, (stage_kind, engine_id, params)) in floor_cases.into_iter().enumerate() {
        let stage = mock_stage(stage_kind, engine_id, &format!("floor-{idx}"), params);
        let res = scheduler
            .submit(hinomo_runtime::scheduler::JobRequest {
                job: hinomo_core::domain::Job {
                    id: format!("job-oom-floor-{idx}"),
                    source_media: SourceMedia::new(&source).unwrap(),
                    clip_range: None,
                    stage_order: StageOrder::new(vec![stage_kind]).unwrap(),
                    output_directory: root.path().join(format!("out-floor-{idx}")),
                    private_mode: PrivateMode(false),
                },
                stages: vec![stage],
                translation: None,
                stt: None,
                stt_translation: None,
                subtitle_output: None,
                priority: 0,
            })
            .wait()
            .await
            .unwrap();
        assert_eq!(res.state, JobState::Failed, "{engine_id}");
        assert_eq!(
            res.attempts.len(),
            1,
            "{engine_id} should not retry at floor"
        );
    }
}

struct Radeon(AtomicU64);
#[async_trait]
impl GpuMonitor for Radeon {
    async fn available_vram_mb(&self) -> Result<u64, RecoveryError> {
        Ok(self.0.load(Ordering::Relaxed))
    }

    async fn device_info(&self) -> Option<GpuDeviceInfo> {
        Some(GpuDeviceInfo {
            vendor: GpuVendor::Amd,
            name: "Radeon".into(),
            arch: Some("gfx1030".into()),
            hip_device_index: Some(1),
            total_vram_mb: 16364,
            available_vram_mb: self.available_vram_mb().await.ok()?,
        })
    }
}

#[tokio::test]
async fn seed7b_resume_reuses_checkpoint_and_backs_off_from_the_actual_swap_count() {
    if !dependencies_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let source = make_watermarked_av_source(root.path(), "source.mp4");
    let gpu = Arc::new(Radeon(AtomicU64::new(11000)));
    let (scheduler, store, _) = make_scheduler_with_gpu(root.path(), gpu.clone());
    let first = mock_stage(
        Stage::MosaicRestoration,
        MOSAIC_KUKKIRI_LTX_ENGINE_ID,
        "restore",
        json!({"mode":"success","copy_source":true}),
    );
    let seed = mock_stage(
        Stage::Upscaling,
        UPSCALE_SEEDVR2_7B_ENGINE_ID,
        "seed",
        json!({
            "mode":"oom_once", "batch_size":1, "precision":"fp8", "scale":2, "blocks_to_swap":16,
            "vae_encode_tile_size":512, "vae_decode_tile_size":512,
            "expected_backoff":{"blocks_to_swap":32, "vae_decode_tile_size":512}
        }),
    );
    let id = "job-seed7b-resume";
    let failed = scheduler
        .submit(hinomo_runtime::scheduler::JobRequest {
            job: hinomo_core::domain::Job {
                id: id.into(),
                source_media: SourceMedia::new(&source).unwrap(),
                clip_range: None,
                stage_order: StageOrder::new(vec![Stage::MosaicRestoration, Stage::Upscaling])
                    .unwrap(),
                output_directory: root.path().join("out"),
                private_mode: PrivateMode(false),
            },
            stages: vec![first, seed],
            translation: None,
            stt: None,
            stt_translation: None,
            subtitle_output: None,
            priority: 0,
        })
        .wait()
        .await
        .unwrap();
    assert_eq!(failed.state, JobState::Failed);
    assert_eq!(failed.attempts.len(), 1);
    let error = failed.failure.unwrap();
    assert!(
        error.contains("11264") && error.contains("11000"),
        "{error}"
    );
    assert_eq!(store.checkpoints(id).unwrap().len(), 1);

    gpu.0.store(13824, Ordering::Relaxed);
    let resumed = scheduler
        .resume_job_with_resolver(id, SubmitOptions::default(), |engine| {
            assert_eq!(engine, UPSCALE_SEEDVR2_7B_ENGINE_ID);
            Ok(mock_cmd())
        })
        .unwrap()
        .wait()
        .await
        .unwrap();
    assert_eq!(resumed.state, JobState::Completed, "{:?}", resumed.failure);
    assert_eq!(resumed.attempts.len(), 2);
    assert_eq!(
        resumed.attempts[0].seedvr2_offload.unwrap().blocks_to_swap,
        24
    );
    assert_eq!(
        resumed.attempts[1].seedvr2_offload.unwrap().blocks_to_swap,
        32
    );
    let delta = resumed.attempts[1].oom_backoff.as_ref().unwrap();
    assert_eq!(delta.before.blocks_to_swap, Some(24));
    assert_eq!(delta.after.blocks_to_swap, Some(32));
    assert_eq!(delta.after.vae_decode_tile_size, Some(512));
}

#[tokio::test]
async fn seed7b_preview_retries_with_small_tiles_and_cleans_up_at_the_floor() {
    if !dependencies_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source.mkv");
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-n",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x96:rate=8",
            "-t",
            "1",
            "-c:v",
            "ffv1",
        ])
        .arg(&source)
        .status()
        .unwrap();
    assert!(status.success());
    let gpu = Arc::new(Radeon(AtomicU64::new(12400)));
    let (scheduler, store, _) = make_scheduler_with_gpu(root.path(), gpu);
    for always_oom in [false, true] {
        let mut seed = VideoStageSpec::upscale_seedvr2_7b(
            mock_cmd(),
            UpscaleSeedVr2Params::for_7b_tier(HardwareTier::Gb16),
        )
        .unwrap();
        seed.params.extend(
            json!({
                "mode":"oom_once", "always_oom":always_oom, "copy_source":true,
                "vae_overlap":192,
                "expected_backoff":{"blocks_to_swap":32, "vae_encode_tile_size":256,
                                    "vae_decode_tile_size":256, "vae_overlap":127}
            })
            .as_object()
            .unwrap()
            .clone(),
        );
        let result = scheduler
            .run_preview_stages(
                &MediaTools::default(),
                PreviewStagesRequest {
                    hardware_tier: Some(HardwareTier::Gb16),
                    source_media: SourceMedia::new(&source).unwrap(),
                    sample: PreviewSample::new(ClipRange::new(0, 1000).unwrap()).unwrap(),
                    stages: vec![seed],
                    private_mode: PrivateMode(true),
                    frame_samples: 1,
                },
                tokio_util::sync::CancellationToken::new(),
            )
            .await;
        if always_oom {
            let error = result.unwrap_err().to_string();
            assert!(error.contains("12400") && error.contains("OOM"), "{error}");
        } else {
            assert_eq!(result.unwrap().frames.len(), 1);
        }
        assert_eq!(store.job_count().unwrap(), 0);
        assert_eq!(count_subdirs(&root.path().join("private")), 0);
    }
}

#[tokio::test]
async fn vram_recovery_guards_enforce_catalog_minimums_for_diffusion_engines() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source.bin");
    fs::write(&source, b"synthetic").unwrap();

    for (idx, (stage_kind, engine_id, min_vram)) in [
        (
            Stage::WatermarkRemoval,
            WATERMARK_DIFFUERASER_ENGINE_ID,
            12288u64,
        ),
        (
            Stage::MosaicRestoration,
            MOSAIC_KUKKIRI_LTX_ENGINE_ID,
            7680u64,
        ),
        (Stage::Upscaling, UPSCALE_SEEDVR2_3B_ENGINE_ID, 8192u64),
        (Stage::Upscaling, UPSCALE_SEEDVR2_7B_ENGINE_ID, 16384u64),
    ]
    .into_iter()
    .enumerate()
    {
        let (low_sched, _, _) =
            make_scheduler_with_vram(&root.path().join(format!("low-{idx}")), min_vram - 1, 24576);
        let stage = mock_stage(
            stage_kind,
            engine_id,
            "vram-guard",
            json!({"mode": "success"}),
        );
        let failed = low_sched
            .submit(hinomo_runtime::scheduler::JobRequest {
                job: hinomo_core::domain::Job {
                    id: format!("job-vram-low-{idx}"),
                    source_media: SourceMedia::new(&source).unwrap(),
                    clip_range: None,
                    stage_order: StageOrder::new(vec![stage_kind]).unwrap(),
                    output_directory: root.path().join(format!("out-vram-low-{idx}")),
                    private_mode: PrivateMode(false),
                },
                stages: vec![stage.clone()],
                translation: None,
                stt: None,
                stt_translation: None,
                subtitle_output: None,
                priority: 0,
            })
            .wait()
            .await
            .unwrap();
        assert_eq!(
            failed.state,
            JobState::Failed,
            "{engine_id} bypassed VRAM guard"
        );
        assert!(
            failed.attempts.is_empty(),
            "{engine_id} launched with low VRAM"
        );

        let (ok_sched, _, _) =
            make_scheduler_with_vram(&root.path().join(format!("ok-{idx}")), min_vram, 24576);
        let ok = ok_sched
            .submit(hinomo_runtime::scheduler::JobRequest {
                job: hinomo_core::domain::Job {
                    id: format!("job-vram-ok-{idx}"),
                    source_media: SourceMedia::new(&source).unwrap(),
                    clip_range: None,
                    stage_order: StageOrder::new(vec![stage_kind]).unwrap(),
                    output_directory: root.path().join(format!("out-vram-ok-{idx}")),
                    private_mode: PrivateMode(false),
                },
                stages: vec![stage],
                translation: None,
                stt: None,
                stt_translation: None,
                subtitle_output: None,
                priority: 0,
            })
            .wait()
            .await
            .unwrap();
        assert_eq!(ok.state, JobState::Completed, "{engine_id}");
    }
}

#[tokio::test]
async fn diffusion_three_stage_chaining_checkpoint_resume_and_queue_stability() {
    if !dependencies_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let source_path = make_watermarked_av_source(root.path(), "source.mp4");
    let (scheduler, sqlite, work_root) = make_scheduler_with_vram(root.path(), 16384, 16384);

    // Stage 2 wrapper that fails once on its first invocation, then delegates to real LTX entrypoint.
    let fail_marker = root.path().join("ltx_failed_once.marker");
    let wrapper_path = root.path().join("ltx_fail_once.py");
    let ltx_entry = repository_path("engines/mosaic-kukkiri-kiyo-ltx-v12/entrypoint.py");
    let wrapper_code = format!(
        r#"import pathlib, runpy, sys
marker = pathlib.Path(r"{}")
if not marker.exists():
    marker.write_text("failed")
    sys.path.insert(0, r"{}")
    import hinomo_ipc
    s = hinomo_ipc.EngineSession()
    s.receive_run()
    s.emit("ready")
    s.error("ENGINE_CRASH", "synthetic stage 2 failure")
    raise SystemExit(1)
runpy.run_path(r"{}", run_name="__main__")
"#,
        fail_marker.display(),
        repository_path("engines/sdk").display(),
        ltx_entry.display()
    );
    fs::write(&wrapper_path, wrapper_code).unwrap();

    let clip = ClipRange::new(500, 2000).unwrap();
    let request = build_video_pipeline_job(VideoPipelineJobSpec {
        job_id: "job-m4-chain-resume".into(),
        source_media: SourceMedia::new(&source_path).unwrap(),
        clip_range: Some(clip),
        stage_order: StageOrder::default(),
        stages: vec![
            VideoStageSpec::watermark_diffueraser(
                engine_cmd("engines/watermark-diffueraser/entrypoint.py"),
                WatermarkDiffuEraserParams {
                    dry_run_inpaint: true,
                    ..WatermarkDiffuEraserParams::for_tier(
                        vec![[0.6, 0.7, 0.25, 0.15]],
                        HardwareTier::Gb16,
                    )
                },
            )
            .unwrap(),
            VideoStageSpec::mosaic_kukkiri_ltx(
                EngineCommand {
                    env: Default::default(),
                    program: python(),
                    args: vec![wrapper_path.into_os_string()],
                },
                MosaicKukkiriLtxParams {
                    staged_mode: "staged".into(),
                    dry_run_restore: true,
                    ..Default::default()
                },
            )
            .unwrap(),
            VideoStageSpec::upscale_seedvr2_3b(
                engine_cmd("engines/upscale-seedvr2-3b/entrypoint.py"),
                UpscaleSeedVr2Params {
                    dry_run_upscale: true,
                    ..UpscaleSeedVr2Params::for_3b_tier(HardwareTier::Gb16)
                },
            )
            .unwrap(),
        ],
        output_directory: root.path().join("outputs-resume"),
        private_mode: PrivateMode(false),
        hardware_tier: Some(HardwareTier::Gb16),
        priority: 0,
    })
    .unwrap();

    let first_run = scheduler.submit(request).wait().await.unwrap();
    assert_eq!(first_run.state, JobState::Failed);
    assert_eq!(first_run.attempts.len(), 2);
    assert_eq!(sqlite.checkpoints("job-m4-chain-resume").unwrap().len(), 1);

    let (progress_tx, mut progress_rx) = mpsc::unbounded_channel();
    let resumed = scheduler
        .resume_job(
            "job-m4-chain-resume",
            SubmitOptions {
                final_encode: Some(FinalEncodeConfig::new(
                    NvencCodec::Hevc,
                    MediaTools::default(),
                )),
                progress: Some(progress_tx),
            },
        )
        .unwrap()
        .wait()
        .await
        .unwrap();
    assert_eq!(resumed.state, JobState::Completed);
    // Stage 1 reused checkpoint, so only Stage 2 and Stage 3 ran.
    assert_eq!(resumed.attempts.len(), 2);
    let mut reused = false;
    while let Ok(update) = progress_rx.try_recv() {
        if update.phase == "checkpoint_reused" && update.stage_id == "watermark-removal" {
            reused = true;
        }
    }
    assert!(reused, "expected Stage 1 checkpoint reuse");

    let tools = MediaTools::default();
    tools
        .verify_artifact(
            &resumed.outputs[0].path,
            &ArtifactExpectation {
                dimensions: Some((640, 480)),
                video_codec: Some("hevc".into()),
                audio_codecs: Some(vec!["aac".into()]),
                duration_ms: Some((1500, 300)),
            },
        )
        .unwrap();
    assert!(sqlite
        .checkpoints("job-m4-chain-resume")
        .unwrap()
        .is_empty());
    assert_eq!(count_subdirs(&work_root), 0);

    // Multi-batch sequential queue stability: 3 diffusion jobs back-to-back on single GPU queue.
    let mut handles = Vec::new();
    for i in 0..3 {
        let req = build_video_pipeline_job(VideoPipelineJobSpec {
            job_id: format!("job-m4-batch-{i}"),
            source_media: SourceMedia::new(&source_path).unwrap(),
            clip_range: Some(ClipRange::new(0, 500).unwrap()),
            stage_order: StageOrder::default(),
            stages: vec![
                VideoStageSpec::watermark_diffueraser(
                    engine_cmd("engines/watermark-diffueraser/entrypoint.py"),
                    WatermarkDiffuEraserParams {
                        chunk_frames: 4,
                        dry_run_inpaint: true,
                        ..WatermarkDiffuEraserParams::for_tier(
                            vec![[0.6, 0.7, 0.25, 0.15]],
                            HardwareTier::Gb12,
                        )
                    },
                )
                .unwrap(),
                VideoStageSpec::mosaic_kukkiri_ltx(
                    engine_cmd("engines/mosaic-kukkiri-kiyo-ltx-v12/entrypoint.py"),
                    MosaicKukkiriLtxParams {
                        staged_mode: "staged".into(),
                        dry_run_restore: true,
                        ..Default::default()
                    },
                )
                .unwrap(),
                VideoStageSpec::upscale_seedvr2_3b(
                    engine_cmd("engines/upscale-seedvr2-3b/entrypoint.py"),
                    UpscaleSeedVr2Params {
                        dry_run_upscale: true,
                        ..UpscaleSeedVr2Params::for_3b_tier(HardwareTier::Gb16)
                    },
                )
                .unwrap(),
            ],
            output_directory: root.path().join(format!("outputs-batch-{i}")),
            private_mode: PrivateMode(false),
            hardware_tier: Some(HardwareTier::Gb16),
            priority: i,
        })
        .unwrap();
        handles.push(scheduler.submit(req));
    }
    for handle in handles {
        let res = handle.wait().await.unwrap();
        assert_eq!(res.state, JobState::Completed, "{}", res.job_id);
        assert_eq!(res.attempts.len(), 3);
        assert!(sqlite.checkpoints(&res.job_id).unwrap().is_empty());
    }
    assert_eq!(count_subdirs(&work_root), 0);
}
