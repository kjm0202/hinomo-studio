use async_trait::async_trait;
use hinomo_core::{
    domain::{ClipRange, HardwareTier, PrivateMode, SourceMedia, Stage, StageOrder},
    job::JobState,
};
use hinomo_media::{ArtifactExpectation, MediaTools, NvencCodec};
use hinomo_runtime::{
    persistence::SqliteStore,
    pipeline::{
        build_video_pipeline_job, MosaicKukkiriParams, UpscaleTspanParams, VideoPipelineJobSpec,
        VideoStageSpec, WatermarkLamaParams, UPSCALE_TSPAN_ENGINE_ID,
    },
    scheduler::{FinalEncodeConfig, NoCompletionHook, Scheduler, SchedulerError, SubmitOptions},
    supervisor::{
        detect_hardware_tier, detect_hardware_tier_or_default, EngineCommand, GpuMonitor,
        RecoveryError, Supervisor, SupervisorConfig,
    },
    translate::{
        TranslationRequest, TranslationResponse, TranslationService, TranslationTransport,
    },
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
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

struct FailingGpu;
#[async_trait]
impl GpuMonitor for FailingGpu {
    async fn available_vram_mb(&self) -> Result<u64, RecoveryError> {
        Err(RecoveryError::QueryFailed)
    }
}

struct UnusedTransport;
#[async_trait]
impl TranslationTransport for UnusedTransport {
    async fn complete(
        &self,
        _request: TranslationRequest<'_>,
    ) -> Result<TranslationResponse, hinomo_runtime::translate::TranslateError> {
        Err(hinomo_runtime::translate::TranslateError::Transport)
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

fn dependencies_available() -> bool {
    video_dependencies::available(true)
}

/// Generates a 320x240 @ 24fps 3s MP4 with a bright white watermark rectangle at ROI [0.6, 0.7, 0.25, 0.15]
/// and a 660Hz AAC audio track.
fn make_watermarked_av_source(dir: &Path) -> PathBuf {
    let source = dir.join("source_watermarked_audio.mp4");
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

fn make_scheduler(root: &Path) -> (Scheduler, Arc<SqliteStore>, PathBuf, PathBuf) {
    let work_root = root.join("work");
    let private_root = root.join("private");
    let sqlite = Arc::new(SqliteStore::open(&root.join("state.sqlite")).unwrap());
    let supervisor = Supervisor::new(
        Arc::new(FixedGpu {
            total_mb: 16303,
            free_mb: 14000,
        }),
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
    (scheduler, sqlite, work_root, private_root)
}

fn count_subdirs(root: &Path) -> usize {
    fs::read_dir(root)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .count()
}

fn assert_roi_watermark_changed(output_video: &Path) {
    let script = r#"
import av, numpy, sys
with av.open(sys.argv[1]) as container:
    stream = container.streams.video[0]
    frame = next(container.decode(stream)).to_ndarray(format="rgb24")
h, w = frame.shape[:2]
y0, y1 = int(h * 0.72), int(h * 0.83)
x0, x1 = int(w * 0.62), int(w * 0.83)
roi_mean = float(frame[y0:y1, x0:x1].mean())
# Original drawbox was solid white (255.0). After LaMa dry-run inpainting, mean must drop well below 245.
assert roi_mean < 245.0, f"expected watermark ROI to be inpainted (mean={roi_mean:.2f})"
"#;
    let check = Command::new(python())
        .args(["-c", script, output_video.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "ROI watermark check failed: {}",
        String::from_utf8_lossy(&check.stderr)
    );
}

#[tokio::test]
async fn default_three_stage_pipeline_with_clip_range_audio_and_cleanup() {
    if !dependencies_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let output_dir = root.path().join("outputs");
    let source_path = make_watermarked_av_source(root.path());
    let (scheduler, sqlite, work_root, _) = make_scheduler(root.path());

    let clip = ClipRange::new(500, 2000).unwrap();
    let request = build_video_pipeline_job(VideoPipelineJobSpec {
        job_id: "job-m3a-default-3stage".into(),
        source_media: SourceMedia::new(&source_path).unwrap(),
        clip_range: Some(clip),
        stage_order: StageOrder::default(),
        stages: vec![
            VideoStageSpec::watermark_lama(
                engine_cmd("engines/watermark-lama/entrypoint.py"),
                WatermarkLamaParams {
                    mask_regions: vec![[0.6, 0.7, 0.25, 0.15]],
                    crop_padding: 16,
                    dry_run_inpaint: true,
                },
            )
            .unwrap(),
            VideoStageSpec::mosaic_kukkiri_kiyo_v4(
                engine_cmd("engines/mosaic-kukkiri-kiyo-v4/entrypoint.py"),
                MosaicKukkiriParams {
                    dry_run_restore: true,
                    ..Default::default()
                },
            )
            .unwrap(),
            VideoStageSpec::upscale_tspan(
                engine_cmd("engines/upscale-tspan/entrypoint.py"),
                UpscaleTspanParams {
                    scale: 2.0,
                    dry_run_upscale: true,
                    ..UpscaleTspanParams::for_tier(HardwareTier::Gb16)
                },
            )
            .unwrap(),
        ],
        output_directory: output_dir,
        private_mode: PrivateMode(false),
        hardware_tier: Some(HardwareTier::Gb16),
        priority: 0,
    })
    .unwrap();

    let (progress_tx, mut progress_rx) = mpsc::unbounded_channel();
    let result = scheduler
        .submit_with_options(
            request,
            SubmitOptions {
                final_encode: Some(FinalEncodeConfig::new(
                    NvencCodec::Hevc,
                    MediaTools::default(),
                )),
                progress: Some(progress_tx),
            },
        )
        .wait()
        .await
        .unwrap();

    assert_eq!(result.state, JobState::Completed);
    assert_eq!(result.attempts.len(), 3);
    assert_eq!(result.outputs.len(), 1);

    let mut stage_sequence = Vec::new();
    while let Ok(update) = progress_rx.try_recv() {
        if update.phase == "stage" && stage_sequence.last() != Some(&update.stage_id) {
            stage_sequence.push(update.stage_id);
        }
    }
    assert_eq!(
        stage_sequence,
        vec!["watermark-removal", "mosaic-restoration", "upscaling"]
    );

    // Verify no ClipRange double-trimming (1500ms), 2x resolution (640x480), HEVC + AAC passthrough.
    let tools = MediaTools::default();
    let info = tools
        .verify_artifact(
            &result.outputs[0].path,
            &ArtifactExpectation {
                dimensions: Some((640, 480)),
                video_codec: Some("hevc".into()),
                audio_codecs: Some(vec!["aac".into()]),
                duration_ms: Some((1500, 300)),
            },
        )
        .unwrap();
    assert_eq!((info.width, info.height), (640, 480));
    assert_roi_watermark_changed(&result.outputs[0].path);

    // Checkpoints and work directory must be cleaned up after completion.
    assert!(sqlite
        .checkpoints("job-m3a-default-3stage")
        .unwrap()
        .is_empty());
    assert_eq!(count_subdirs(&work_root), 0);
    let listed = sqlite.list_jobs().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].state, "completed");
    assert_eq!(
        listed[0].stage_order,
        vec![
            Stage::WatermarkRemoval,
            Stage::MosaicRestoration,
            Stage::Upscaling
        ]
    );
    assert_eq!(listed[0].completed_stages, listed[0].stage_order);
    assert!(!listed[0].resumable);
}

#[tokio::test]
async fn custom_stage_order_executes_in_specified_order() {
    if !dependencies_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let output_dir = root.path().join("outputs");
    let source_path = make_watermarked_av_source(root.path());
    let (scheduler, sqlite, work_root, _) = make_scheduler(root.path());

    // Pass stages in default order, but request Upscaling -> MosaicRestoration -> WatermarkRemoval.
    let custom_order = StageOrder::new(vec![
        Stage::Upscaling,
        Stage::MosaicRestoration,
        Stage::WatermarkRemoval,
    ])
    .unwrap();
    let request = build_video_pipeline_job(VideoPipelineJobSpec {
        job_id: "job-m3a-custom-order".into(),
        source_media: SourceMedia::new(&source_path).unwrap(),
        clip_range: Some(ClipRange::new(500, 1500).unwrap()),
        stage_order: custom_order,
        stages: vec![
            VideoStageSpec::watermark_lama(
                engine_cmd("engines/watermark-lama/entrypoint.py"),
                WatermarkLamaParams {
                    mask_regions: vec![[0.6, 0.7, 0.25, 0.15]],
                    crop_padding: 24,
                    dry_run_inpaint: true,
                },
            )
            .unwrap(),
            VideoStageSpec::mosaic_kukkiri_kiyo_v4(
                engine_cmd("engines/mosaic-kukkiri-kiyo-v4/entrypoint.py"),
                MosaicKukkiriParams {
                    dry_run_restore: true,
                    ..Default::default()
                },
            )
            .unwrap(),
            VideoStageSpec::upscale_tspan(
                engine_cmd("engines/upscale-tspan/entrypoint.py"),
                UpscaleTspanParams {
                    scale: 2.0,
                    dry_run_upscale: true,
                    ..UpscaleTspanParams::for_tier(HardwareTier::Gb12)
                },
            )
            .unwrap(),
        ],
        output_directory: output_dir,
        private_mode: PrivateMode(false),
        hardware_tier: Some(HardwareTier::Gb12),
        priority: 0,
    })
    .unwrap();

    let (progress_tx, mut progress_rx) = mpsc::unbounded_channel();
    let result = scheduler
        .submit_with_options(
            request,
            SubmitOptions {
                final_encode: Some(FinalEncodeConfig::new(
                    NvencCodec::Hevc,
                    MediaTools::default(),
                )),
                progress: Some(progress_tx),
            },
        )
        .wait()
        .await
        .unwrap();

    assert_eq!(result.state, JobState::Completed);
    assert_eq!(result.attempts.len(), 3);

    let mut stage_sequence = Vec::new();
    while let Ok(update) = progress_rx.try_recv() {
        if update.phase == "stage" && stage_sequence.last() != Some(&update.stage_id) {
            stage_sequence.push(update.stage_id);
        }
    }
    assert_eq!(
        stage_sequence,
        vec!["upscaling", "mosaic-restoration", "watermark-removal"]
    );

    MediaTools::default()
        .verify_artifact(
            &result.outputs[0].path,
            &ArtifactExpectation {
                dimensions: Some((640, 480)),
                video_codec: Some("hevc".into()),
                audio_codecs: Some(vec!["aac".into()]),
                duration_ms: Some((1000, 300)),
            },
        )
        .unwrap();
    assert_roi_watermark_changed(&result.outputs[0].path);
    assert_eq!(count_subdirs(&work_root), 0);
    let listed = sqlite.list_jobs().unwrap();
    assert_eq!(
        listed[0].stage_order,
        vec![
            Stage::Upscaling,
            Stage::MosaicRestoration,
            Stage::WatermarkRemoval
        ]
    );
}

#[tokio::test]
async fn interrupted_stage_two_resumes_without_reexecuting_stage_one() {
    if !dependencies_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let output_dir = root.path().join("outputs");
    let source_path = make_watermarked_av_source(root.path());
    let (scheduler, sqlite, work_root, _) = make_scheduler(root.path());

    // Wrapper 1: logs every invocation of Stage 1 and delegates cleanly to real watermark-lama.
    let stage1_log = root.path().join("stage1_calls.log");
    let stage1_wrapper = root.path().join("stage1_wrapper.py");
    fs::write(
        &stage1_wrapper,
        format!(
            r#"
import runpy
from pathlib import Path
with Path({log:?}).open("a", encoding="utf-8") as handle:
    handle.write("run\n")
runpy.run_path({target:?}, run_name="__main__")
"#,
            log = stage1_log.to_string_lossy(),
            target = repository_path("engines/watermark-lama/entrypoint.py").to_string_lossy(),
        ),
    )
    .unwrap();

    // Wrapper 2: fails while sentinel exists; once removed, logs invocation and runs real mosaic engine.
    let stage2_flag = root.path().join("fail_stage2.flag");
    let stage2_log = root.path().join("stage2_calls.log");
    fs::write(&stage2_flag, b"fail-once").unwrap();
    let stage2_wrapper = root.path().join("stage2_wrapper.py");
    fs::write(
        &stage2_wrapper,
        format!(
            r#"
import runpy, sys
from pathlib import Path
if Path({flag:?}).exists():
    sys.path.insert(0, {sdk:?})
    import hinomo_ipc
    session = hinomo_ipc.EngineSession()
    session.receive_run()
    session.emit("ready")
    session.error("ENGINE_CRASH", "injected stage 2 failure")
    raise SystemExit(1)
with Path({log:?}).open("a", encoding="utf-8") as handle:
    handle.write("run\n")
runpy.run_path({target:?}, run_name="__main__")
"#,
            flag = stage2_flag.to_string_lossy(),
            sdk = repository_path("engines/sdk").to_string_lossy(),
            log = stage2_log.to_string_lossy(),
            target =
                repository_path("engines/mosaic-kukkiri-kiyo-v4/entrypoint.py").to_string_lossy(),
        ),
    )
    .unwrap();

    let clip = ClipRange::new(500, 2000).unwrap();
    let job_id = "job-m3a-resume-3stage";
    let request = build_video_pipeline_job(VideoPipelineJobSpec {
        job_id: job_id.into(),
        source_media: SourceMedia::new(&source_path).unwrap(),
        clip_range: Some(clip),
        stage_order: StageOrder::default(),
        stages: vec![
            VideoStageSpec::watermark_lama(
                EngineCommand {
                    env: Default::default(),
                    program: python(),
                    args: vec![stage1_wrapper.into_os_string()],
                },
                WatermarkLamaParams {
                    mask_regions: vec![[0.6, 0.7, 0.25, 0.15]],
                    crop_padding: 16,
                    dry_run_inpaint: true,
                },
            )
            .unwrap(),
            VideoStageSpec::mosaic_kukkiri_kiyo_v4(
                EngineCommand {
                    env: Default::default(),
                    program: python(),
                    args: vec![stage2_wrapper.into_os_string()],
                },
                MosaicKukkiriParams {
                    dry_run_restore: true,
                    ..Default::default()
                },
            )
            .unwrap(),
            VideoStageSpec::upscale_tspan(
                engine_cmd("engines/upscale-tspan/entrypoint.py"),
                UpscaleTspanParams {
                    scale: 2.0,
                    dry_run_upscale: true,
                    ..Default::default()
                },
            )
            .unwrap(),
        ],
        output_directory: output_dir,
        private_mode: PrivateMode(false),
        hardware_tier: Some(HardwareTier::Gb16),
        priority: 0,
    })
    .unwrap();

    // First run: Stage 1 completes and checkpoints; Stage 2 fails.
    let first = scheduler
        .submit_with_options(
            request,
            SubmitOptions {
                final_encode: Some(FinalEncodeConfig::new(
                    NvencCodec::Hevc,
                    MediaTools::default(),
                )),
                progress: None,
            },
        )
        .wait()
        .await
        .unwrap();
    assert_eq!(first.state, JobState::Failed);
    assert_eq!(first.attempts.len(), 2);
    assert_eq!(
        fs::read_to_string(&stage1_log).unwrap().lines().count(),
        1,
        "Stage 1 must have executed exactly once"
    );
    assert!(!stage2_log.exists());

    // Checkpoints and resumable summary must reflect Stage 1 completed.
    let checkpoints = sqlite.checkpoints(job_id).unwrap();
    assert_eq!(checkpoints.len(), 1);
    assert_eq!(checkpoints[0].stage_id, "watermark-removal");
    assert!(checkpoints[0].path.is_file());

    let listed_failed = sqlite.list_jobs().unwrap();
    assert_eq!(listed_failed.len(), 1);
    assert_eq!(listed_failed[0].id, job_id);
    assert_eq!(listed_failed[0].state, "failed");
    assert_eq!(
        listed_failed[0].completed_stages,
        vec![Stage::WatermarkRemoval]
    );
    assert_eq!(
        listed_failed[0].stage_order,
        vec![
            Stage::WatermarkRemoval,
            Stage::MosaicRestoration,
            Stage::Upscaling
        ]
    );
    assert!(listed_failed[0].resumable);

    // Clear Stage 2 failure sentinel and resume via Scheduler::resume_job.
    fs::remove_file(&stage2_flag).unwrap();
    let (progress_tx, mut progress_rx) = mpsc::unbounded_channel();
    let resumed = scheduler
        .resume_job(
            job_id,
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
    assert_eq!(
        resumed.attempts.len(),
        2,
        "only Stage 2 and Stage 3 should run on resume"
    );
    assert_eq!(
        fs::read_to_string(&stage1_log).unwrap().lines().count(),
        1,
        "Stage 1 must NOT be re-executed on resume"
    );
    assert_eq!(fs::read_to_string(&stage2_log).unwrap().lines().count(), 1);

    let mut reused_stages = Vec::new();
    while let Ok(update) = progress_rx.try_recv() {
        if update.phase == "checkpoint_reused" {
            reused_stages.push(update.stage_id);
        }
    }
    assert_eq!(reused_stages, vec!["watermark-removal"]);

    MediaTools::default()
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
    assert_roi_watermark_changed(&resumed.outputs[0].path);

    // Cleanup invariant after resume completion.
    assert!(sqlite.checkpoints(job_id).unwrap().is_empty());
    assert_eq!(count_subdirs(&work_root), 0);
    let listed_done = sqlite.list_jobs().unwrap();
    assert_eq!(listed_done[0].state, "completed");
    assert_eq!(listed_done[0].completed_stages, listed_done[0].stage_order);
    assert!(!listed_done[0].resumable);

    // Completed or non-existent (including Private Mode) jobs cannot be resumed.
    assert!(matches!(
        scheduler.resume_job(job_id, SubmitOptions::default()),
        Err(SchedulerError::NotResumable)
    ));
    assert!(matches!(
        scheduler.resume_job("private-job-never-persisted", SubmitOptions::default()),
        Err(SchedulerError::NotResumable)
    ));
}

#[tokio::test]
async fn hardware_tier_detection_presets_and_tspan_oom_tile_backoff() {
    if !dependencies_available() {
        return;
    }

    // 1) HardwareTier detection helper (success + failure fallback).
    let detected16 = detect_hardware_tier(&FixedGpu {
        total_mb: 16303,
        free_mb: 11200,
    })
    .await
    .unwrap();
    assert_eq!(detected16.tier, HardwareTier::Gb16);
    assert_eq!(detected16.total_vram_mb, 16303);
    assert_eq!(detected16.available_vram_mb, 11200);

    let detected8 = detect_hardware_tier(&FixedGpu {
        total_mb: 8192,
        free_mb: 7500,
    })
    .await
    .unwrap();
    assert_eq!(detected8.tier, HardwareTier::Gb8);

    assert_eq!(
        detect_hardware_tier(&FailingGpu).await,
        Err(RecoveryError::QueryFailed)
    );
    assert_eq!(
        detect_hardware_tier_or_default(&FailingGpu).await,
        HardwareTier::Below8Gb
    );

    // 2) TSPAN OOM backoff halves tile_size (512 -> 256) and retries once to real dry-run completion.
    let root = tempfile::tempdir().unwrap();
    let output_dir = root.path().join("outputs");
    let source_path = make_watermarked_av_source(root.path());
    let (scheduler, _, work_root, _) = make_scheduler(root.path());

    let tile_log = root.path().join("tspan_attempts.log");
    let oom_wrapper = root.path().join("tspan_oom_once.py");
    fs::write(
        &oom_wrapper,
        format!(
            r#"
import importlib.util, json, sys
from pathlib import Path

sys.path.insert(0, {sdk:?})
import hinomo_ipc

session = hinomo_ipc.EngineSession()
spec = session.receive_run()
session.emit("ready")

with Path({log:?}).open("a", encoding="utf-8") as handle:
    handle.write(json.dumps({{"attempt": spec["attempt"], "tile_size": spec["params"].get("tile_size")}}) + "\n")

if spec["attempt"] == 1:
    session.error("OOM", "simulated CUDA OOM at tile_size=512")
    raise SystemExit(1)

loader_spec = importlib.util.spec_from_file_location("tspan_entry", {target:?})
module = importlib.util.module_from_spec(loader_spec)
loader_spec.loader.exec_module(module)
raise SystemExit(module.run(session, module.parse_request(spec)))
"#,
            sdk = repository_path("engines/sdk").to_string_lossy(),
            log = tile_log.to_string_lossy(),
            target = repository_path("engines/upscale-tspan/entrypoint.py").to_string_lossy(),
        ),
    )
    .unwrap();

    // Only specify dry_run_upscale in explicit params so HardwareTier::Gb16 supplies tile_size=512.
    let mut explicit_params = serde_json::Map::new();
    explicit_params.insert("dry_run_upscale".into(), serde_json::json!(true));
    let request = build_video_pipeline_job(VideoPipelineJobSpec {
        job_id: "job-m3a-tspan-oom".into(),
        source_media: SourceMedia::new(&source_path).unwrap(),
        clip_range: Some(ClipRange::new(0, 1000).unwrap()),
        stage_order: StageOrder::new(vec![Stage::Upscaling]).unwrap(),
        stages: vec![VideoStageSpec::custom(
            Stage::Upscaling,
            UPSCALE_TSPAN_ENGINE_ID,
            EngineCommand {
                env: Default::default(),
                program: python(),
                args: vec![oom_wrapper.into_os_string()],
            },
            explicit_params,
        )],
        output_directory: output_dir,
        private_mode: PrivateMode(false),
        hardware_tier: Some(HardwareTier::Gb16),
        priority: 0,
    })
    .unwrap();

    // Verify HardwareTier::Gb16 injected tile_size=512.
    assert_eq!(request.stages[0].params["tile_size"], 512);
    assert_eq!(request.stages[0].backoff.min_tile_size, 64);

    let result = scheduler
        .submit_with_options(
            request,
            SubmitOptions {
                final_encode: Some(FinalEncodeConfig::new(
                    NvencCodec::Hevc,
                    MediaTools::default(),
                )),
                progress: None,
            },
        )
        .wait()
        .await
        .unwrap();

    assert_eq!(result.state, JobState::Completed);
    assert_eq!(result.attempts.len(), 2);
    let backoffs: Vec<_> = result.oom_backoffs().collect();
    assert_eq!(backoffs.len(), 1);
    assert_eq!(backoffs[0].before.tile_size, Some(512));
    assert_eq!(backoffs[0].after.tile_size, Some(256));

    let attempts: Vec<serde_json::Value> = fs::read_to_string(&tile_log)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(attempts.len(), 2);
    assert_eq!(attempts[0]["attempt"], 1);
    assert_eq!(attempts[0]["tile_size"], 512);
    assert_eq!(attempts[1]["attempt"], 2);
    assert_eq!(attempts[1]["tile_size"], 256);

    MediaTools::default()
        .verify_artifact(
            &result.outputs[0].path,
            &ArtifactExpectation {
                dimensions: Some((640, 480)),
                video_codec: Some("hevc".into()),
                audio_codecs: Some(vec!["aac".into()]),
                duration_ms: Some((1000, 300)),
            },
        )
        .unwrap();
    assert_eq!(count_subdirs(&work_root), 0);
}

#[tokio::test]
async fn major_1_scheduler_concurrent_double_resume_allows_only_one_and_preserves_completion() {
    if !dependencies_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let output_dir = root.path().join("outputs");
    let source_path = make_watermarked_av_source(root.path());
    let (scheduler, sqlite, work_root, _) = make_scheduler(root.path());

    let stage2_flag = root.path().join("fail_once.flag");
    fs::write(&stage2_flag, b"fail").unwrap();
    let stage2_wrapper = root.path().join("stage2_fail_once.py");
    fs::write(
        &stage2_wrapper,
        format!(
            r#"
import runpy, sys, time
from pathlib import Path
if Path({flag:?}).exists():
    sys.path.insert(0, {sdk:?})
    import hinomo_ipc
    session = hinomo_ipc.EngineSession()
    session.receive_run()
    session.emit("ready")
    session.error("ENGINE_CRASH", "injected stage 2 failure")
    raise SystemExit(1)
time.sleep(0.25)
runpy.run_path({target:?}, run_name="__main__")
"#,
            flag = stage2_flag.to_string_lossy(),
            sdk = repository_path("engines/sdk").to_string_lossy(),
            target =
                repository_path("engines/mosaic-kukkiri-kiyo-v4/entrypoint.py").to_string_lossy(),
        ),
    )
    .unwrap();

    let job_id = "job-m3a-double-resume-race";
    let request = build_video_pipeline_job(VideoPipelineJobSpec {
        job_id: job_id.into(),
        source_media: SourceMedia::new(&source_path).unwrap(),
        clip_range: Some(ClipRange::new(0, 1000).unwrap()),
        stage_order: StageOrder::new(vec![Stage::WatermarkRemoval, Stage::MosaicRestoration])
            .unwrap(),
        stages: vec![
            VideoStageSpec::watermark_lama(
                engine_cmd("engines/watermark-lama/entrypoint.py"),
                WatermarkLamaParams {
                    mask_regions: vec![[0.6, 0.7, 0.25, 0.15]],
                    crop_padding: 16,
                    dry_run_inpaint: true,
                },
            )
            .unwrap(),
            VideoStageSpec::mosaic_kukkiri_kiyo_v4(
                EngineCommand {
                    env: Default::default(),
                    program: python(),
                    args: vec![stage2_wrapper.into_os_string()],
                },
                MosaicKukkiriParams {
                    dry_run_restore: true,
                    ..Default::default()
                },
            )
            .unwrap(),
        ],
        output_directory: output_dir,
        private_mode: PrivateMode(false),
        hardware_tier: Some(HardwareTier::Gb16),
        priority: 0,
    })
    .unwrap();

    let first = scheduler
        .submit_with_options(
            request,
            SubmitOptions {
                final_encode: Some(FinalEncodeConfig::new(
                    NvencCodec::Hevc,
                    MediaTools::default(),
                )),
                progress: None,
            },
        )
        .wait()
        .await
        .unwrap();
    assert_eq!(first.state, JobState::Failed);

    fs::remove_file(&stage2_flag).unwrap();

    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let mut tasks = Vec::new();
    for _ in 0..2 {
        let sched = scheduler.clone();
        let sync_barrier = barrier.clone();
        tasks.push(tokio::spawn(async move {
            sync_barrier.wait().await;
            sched.resume_job(
                job_id,
                SubmitOptions {
                    final_encode: Some(FinalEncodeConfig::new(
                        NvencCodec::Hevc,
                        MediaTools::default(),
                    )),
                    progress: None,
                },
            )
        }));
    }

    let r1 = tasks.pop().unwrap().await.unwrap();
    let r2 = tasks.pop().unwrap().await.unwrap();
    let (winner, loser) = match (r1, r2) {
        (Ok(handle), Err(err)) | (Err(err), Ok(handle)) => (handle, err),
        (Ok(_), Ok(_)) => panic!("both concurrent resume_job calls succeeded"),
        (Err(e1), Err(e2)) => panic!("both concurrent resume_job calls failed: {e1:?}, {e2:?}"),
    };
    assert!(
        matches!(loser, SchedulerError::JobAlreadyActive),
        "expected JobAlreadyActive, got {loser:?}"
    );
    let result = winner.wait().await.unwrap();
    assert_eq!(result.state, JobState::Completed);
    assert_eq!(result.attempts.len(), 1, "Stage 1 must remain skipped");
    assert_eq!(sqlite.list_jobs().unwrap()[0].state, "completed");
    assert_eq!(count_subdirs(&work_root), 0);
}
