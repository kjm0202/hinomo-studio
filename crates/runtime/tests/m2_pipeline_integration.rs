use async_trait::async_trait;
use hinomo_core::{
    domain::{ClipRange, PreviewSample, PrivateMode, SourceMedia},
    job::JobState,
};
use hinomo_media::{ArtifactExpectation, MediaTools, NvencCodec};
use hinomo_runtime::{
    persistence::SqliteStore,
    pipeline::{
        build_watermark_lama_job, PreviewSampleRequest, WatermarkLamaJobSpec, WatermarkLamaParams,
    },
    scheduler::{FinalEncodeConfig, NoCompletionHook, Scheduler, SubmitOptions},
    supervisor::{EngineCommand, GpuMonitor, RecoveryError, Supervisor, SupervisorConfig},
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
use tokio_util::sync::CancellationToken;

struct ReadyGpu;
#[async_trait]
impl GpuMonitor for ReadyGpu {
    async fn available_vram_mb(&self) -> Result<u64, RecoveryError> {
        Ok(16384)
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

fn lama_command() -> EngineCommand {
    EngineCommand {
        env: Default::default(),
        program: python(),
        args: vec![repository_path("engines/watermark-lama/entrypoint.py").into_os_string()],
    }
}

fn dependencies_available() -> bool {
    video_dependencies::available(true)
}

fn make_av_source(dir: &Path) -> PathBuf {
    let source = dir.join("source_with_audio.mp4");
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

fn make_supervisor() -> Supervisor {
    Supervisor::new(
        Arc::new(ReadyGpu),
        SupervisorConfig {
            cancel_grace: Duration::from_secs(5),
            io_timeout: Duration::from_secs(10),
            recovery_timeout: Duration::from_millis(200),
            recovery_interval: Duration::from_millis(20),
            attempt_timeout: Some(Duration::from_secs(120)),
            stderr_capacity: 16 * 1024,
        },
    )
}

fn count_subdirs(root: &Path) -> usize {
    fs::read_dir(root)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .count()
}

#[tokio::test]
async fn lama_ffv1_to_nvenc_with_clip_range_audio_and_private_mode() {
    if !dependencies_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let work_root = root.path().join("work");
    let private_root = root.path().join("private");
    let output_dir = root.path().join("outputs");
    let source_path = make_av_source(root.path());

    let sqlite = Arc::new(SqliteStore::open(&root.path().join("state.sqlite")).unwrap());
    let translation = TranslationService::new(Arc::new(UnusedTransport), Duration::from_secs(30));
    let scheduler = Scheduler::new(
        make_supervisor(),
        translation,
        sqlite.clone(),
        &work_root,
        &private_root,
        Arc::new(NoCompletionHook),
    )
    .unwrap();

    let params = WatermarkLamaParams {
        mask_regions: vec![[0.6, 0.7, 0.25, 0.15]],
        crop_padding: 16,
        dry_run_inpaint: true,
    };
    let clip = ClipRange::new(500, 2000).unwrap();

    // 1) Private Mode job: must leave 0 SQLite rows and 0 private workspace dirs.
    let (progress_tx, mut progress_rx) = mpsc::unbounded_channel();
    let private_req = build_watermark_lama_job(WatermarkLamaJobSpec {
        job_id: "job-private-1".into(),
        source_media: SourceMedia::new(&source_path).unwrap(),
        clip_range: Some(clip),
        output_directory: output_dir.clone(),
        private_mode: PrivateMode(true),
        engine_command: lama_command(),
        params: params.clone(),
        priority: 0,
    })
    .unwrap();
    let private_result = scheduler
        .submit_with_options(
            private_req,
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
    assert_eq!(private_result.state, JobState::Completed);
    assert_eq!(private_result.outputs.len(), 1);
    assert_eq!(sqlite.job_count().unwrap(), 0);
    assert_eq!(count_subdirs(&private_root), 0);

    let mut phases = Vec::new();
    while let Ok(update) = progress_rx.try_recv() {
        phases.push(update.phase);
    }
    assert!(phases.contains(&"stage".to_string()));
    assert!(phases.contains(&"final_encode".to_string()));

    let tools = MediaTools::default();
    let info = tools
        .verify_artifact(
            &private_result.outputs[0].path,
            &ArtifactExpectation {
                dimensions: Some((320, 240)),
                video_codec: Some("hevc".into()),
                audio_codecs: Some(vec!["aac".into()]),
                duration_ms: Some((1500, 300)),
            },
        )
        .unwrap();
    assert_eq!(info.video_codec, "hevc");
    assert_eq!(info.audio_codecs, vec!["aac"]);

    // 2) General Mode job: persisted in SQLite and lists via list_jobs().
    let normal_req = build_watermark_lama_job(WatermarkLamaJobSpec {
        job_id: "job-normal-1".into(),
        source_media: SourceMedia::new(&source_path).unwrap(),
        clip_range: Some(clip),
        output_directory: output_dir,
        private_mode: PrivateMode(false),
        engine_command: lama_command(),
        params,
        priority: 0,
    })
    .unwrap();
    let normal_result = scheduler
        .submit_with_options(
            normal_req,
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
    assert_eq!(normal_result.state, JobState::Completed);
    let listed = sqlite.list_jobs().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "job-normal-1");
    assert_eq!(listed[0].state, "completed");
    assert_eq!(listed[0].outputs.len(), 1);
    assert_eq!(count_subdirs(&work_root), 0);
}

#[tokio::test]
async fn preview_sample_generates_before_after_pngs_and_cleans_private_workspace() {
    if !dependencies_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let work_root = root.path().join("work");
    let private_root = root.path().join("private");
    let source_path = make_av_source(root.path());

    let sqlite = Arc::new(SqliteStore::open(&root.path().join("state.sqlite")).unwrap());
    let translation = TranslationService::new(Arc::new(UnusedTransport), Duration::from_secs(30));
    let scheduler = Scheduler::new(
        make_supervisor(),
        translation,
        sqlite.clone(),
        &work_root,
        &private_root,
        Arc::new(NoCompletionHook),
    )
    .unwrap();

    let sample = PreviewSample::new(ClipRange::new(500, 2000).unwrap()).unwrap();
    let result = scheduler
        .run_preview_sample(
            &MediaTools::default(),
            PreviewSampleRequest {
                source_media: SourceMedia::new(&source_path).unwrap(),
                sample,
                engine_command: lama_command(),
                params: WatermarkLamaParams {
                    mask_regions: vec![[0.6, 0.7, 0.25, 0.15]],
                    crop_padding: 16,
                    dry_run_inpaint: true,
                },
                private_mode: PrivateMode(true),
                frame_samples: 3,
            },
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(result.start_ms, 500);
    assert_eq!(result.end_ms, 2000);
    assert_eq!((result.width, result.height), (320, 240));
    assert_eq!(result.frames.len(), 3);
    for pair in &result.frames {
        assert!(pair.before_png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(pair.after_png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_ne!(pair.before_png, pair.after_png);
    }
    assert_eq!(sqlite.job_count().unwrap(), 0);
    assert_eq!(count_subdirs(&private_root), 0);
}

#[tokio::test]
async fn major_2_preview_sample_serializes_behind_active_gpu_job() {
    if !dependencies_available() {
        return;
    }
    struct TrackingGpu {
        queries: Arc<std::sync::Mutex<Vec<std::time::Instant>>>,
    }
    #[async_trait]
    impl GpuMonitor for TrackingGpu {
        async fn available_vram_mb(&self) -> Result<u64, RecoveryError> {
            self.queries.lock().unwrap().push(std::time::Instant::now());
            Ok(16384)
        }
    }

    let root = tempfile::tempdir().unwrap();
    let work_root = root.path().join("work");
    let private_root = root.path().join("private");
    let output_dir = root.path().join("outputs");
    let source_path = make_av_source(root.path());

    let queries = Arc::new(std::sync::Mutex::new(Vec::new()));
    let supervisor = Supervisor::new(
        Arc::new(TrackingGpu {
            queries: queries.clone(),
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
    let sqlite = Arc::new(SqliteStore::open(&root.path().join("state.sqlite")).unwrap());
    let translation = TranslationService::new(Arc::new(UnusedTransport), Duration::from_secs(30));
    let scheduler = Scheduler::new(
        supervisor,
        translation,
        sqlite,
        &work_root,
        &private_root,
        Arc::new(NoCompletionHook),
    )
    .unwrap();

    // Launch a real slow GPU job (~900ms) first so it acquires Scheduler's GpuGate.
    let mock_cmd = EngineCommand {
        env: Default::default(),
        program: python(),
        args: vec![
            repository_path("tests/fixtures/mock_engine.py").into_os_string(),
            "--serve".into(),
        ],
    };
    let mut slow_params = serde_json::Map::new();
    slow_params.insert("mode".into(), serde_json::json!("slow_stage"));
    slow_params.insert("duration_ms".into(), serde_json::json!(900));
    let job_handle = scheduler.submit(hinomo_runtime::scheduler::JobRequest {
        job: hinomo_core::domain::Job {
            id: "slow-gpu-job".into(),
            source_media: SourceMedia::new(&source_path).unwrap(),
            clip_range: None,
            stage_order: hinomo_core::domain::StageOrder::new(vec![
                hinomo_core::domain::Stage::WatermarkRemoval,
            ])
            .unwrap(),
            output_directory: output_dir,
            private_mode: PrivateMode(false),
        },
        stages: vec![hinomo_runtime::scheduler::VideoStage {
            stage: hinomo_core::domain::Stage::WatermarkRemoval,
            stage_id: "slow-stage".into(),
            engine_id: "mock".into(),
            command: mock_cmd,
            artifact_name: PathBuf::from("slow.mkv"),
            params: slow_params,
            backoff: hinomo_core::domain::OomBackoffPolicy::default(),
            required_vram_mb: 1024,
            validation: hinomo_runtime::supervisor::ArtifactValidation::NonEmptyFile,
        }],
        translation: None,
        stt: None,
        stt_translation: None,
        subtitle_output: None,
        priority: 0,
    });

    // Wait until the slow GPU job has started (1st VRAM query recorded).
    let wait_deadline = std::time::Instant::now() + Duration::from_secs(10);
    while queries.lock().unwrap().is_empty() {
        assert!(std::time::Instant::now() < wait_deadline);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Concurrently trigger PreviewSample through Scheduler while the GPU job is still running.
    let preview_scheduler = scheduler.clone();
    let preview_source = source_path.clone();
    let preview_task = tokio::spawn(async move {
        let sample = PreviewSample::new(ClipRange::new(500, 1500).unwrap()).unwrap();
        preview_scheduler
            .run_preview_sample(
                &MediaTools::default(),
                PreviewSampleRequest {
                    source_media: SourceMedia::new(&preview_source).unwrap(),
                    sample,
                    engine_command: lama_command(),
                    params: WatermarkLamaParams {
                        mask_regions: vec![[0.6, 0.7, 0.25, 0.15]],
                        crop_padding: 16,
                        dry_run_inpaint: true,
                    },
                    private_mode: PrivateMode(true),
                    frame_samples: 2,
                },
                CancellationToken::new(),
            )
            .await
    });

    let job_result = job_handle.wait().await.unwrap();
    let preview_result = preview_task.await.unwrap().unwrap();
    assert_eq!(job_result.state, JobState::Completed);
    assert_eq!(preview_result.frames.len(), 2);

    let recorded = queries.lock().unwrap().clone();
    assert_eq!(
        recorded.len(),
        2,
        "expected 1 GPU query for job and 1 for preview"
    );
    let job_finished_at = job_result.attempts[0].finished_at;
    assert!(
        recorded[1] >= job_finished_at,
        "PreviewSample started GPU check before active Job released GpuGate"
    );
    assert_eq!(count_subdirs(&private_root), 0);
}
