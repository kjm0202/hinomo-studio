use super::*;

#[test]
fn private_subtitle_names_do_not_identify_the_source() {
    let source = Path::new("private-original.mp4");
    let stem = subtitle_output_stem(source, true);
    assert!(!stem.contains("private-original"));
    assert_ne!(stem, subtitle_output_stem(source, true));
    assert_eq!(subtitle_output_stem(source, false), "private-original");
}

#[tokio::test]
async fn final_major_02_forced_wait_io_error_blocks_gpu() {
    let gate = Arc::new(GpuGate::default());
    let waited = crate::supervisor::wait_child(
        async { Err(io::Error::other("synthetic child wait I/O failure")) },
        std::time::Duration::from_secs(1),
    )
    .await;
    assert!(
        matches!(
            &waited,
            Err(crate::supervisor::SupervisorError::TreeTermination)
        ),
        "a forced child wait I/O error was not classified as TreeTermination"
    );
    let report = waited.map(|_| unreachable!("injected wait must fail"));
    assert!(matches!(
        gate.accept_attempt(Path::new("test"), report, ComputeBackend::Cuda),
        Err(SchedulerError::GpuUnavailable)
    ));
    gate.resume();
    assert!(matches!(
        gate.acquire(false, 0, &CancellationToken::new()).await,
        Err(SchedulerError::GpuUnavailable)
    ));
}

#[tokio::test]
async fn major_m3_resume_does_not_release_unconfirmed_engine_tree() {
    let gate = Arc::new(GpuGate::default());
    gate.block_tree(Path::new("test"));
    gate.resume();
    assert!(matches!(
        gate.acquire(false, 0, &CancellationToken::new()).await,
        Err(SchedulerError::GpuUnavailable)
    ));
}

struct ReadyGpuStub;
#[async_trait::async_trait]
impl crate::supervisor::GpuMonitor for ReadyGpuStub {
    async fn available_vram_mb(&self) -> Result<u64, crate::supervisor::RecoveryError> {
        Ok(16384)
    }
}

struct AppleMemoryStub(bool);
#[async_trait::async_trait]
impl crate::supervisor::GpuMonitor for AppleMemoryStub {
    fn backend(&self) -> ComputeBackend {
        ComputeBackend::AppleMps
    }
    fn unified_memory_ready(&self) -> Result<bool, crate::supervisor::RecoveryError> {
        Ok(self.0)
    }
    async fn available_vram_mb(&self) -> Result<u64, crate::supervisor::RecoveryError> {
        panic!("no separate VRAM")
    }
}

struct UnusedTransportStub;
#[async_trait::async_trait]
impl crate::translate::TranslationTransport for UnusedTransportStub {
    async fn complete(
        &self,
        _request: crate::translate::TranslationRequest<'_>,
    ) -> Result<crate::translate::TranslationResponse, crate::translate::TranslateError> {
        Err(crate::translate::TranslateError::Transport)
    }
}

fn make_test_scheduler(root: &Path) -> Scheduler {
    let supervisor = Supervisor::new(
        Arc::new(ReadyGpuStub),
        crate::supervisor::SupervisorConfig::default(),
    );
    scheduler_with_supervisor(root, supervisor)
}

fn apple_supervisor(ready: bool) -> Supervisor {
    Supervisor::new(
        Arc::new(AppleMemoryStub(ready)),
        crate::supervisor::SupervisorConfig {
            recovery_timeout: std::time::Duration::ZERO,
            ..Default::default()
        },
    )
}

fn scheduler_with_supervisor(root: &Path, supervisor: Supervisor) -> Scheduler {
    fs::create_dir_all(root).unwrap();
    let sqlite = Arc::new(SqliteStore::open(&root.join("state.sqlite")).unwrap());
    let translation = TranslationService::new(
        Arc::new(UnusedTransportStub),
        std::time::Duration::from_secs(5),
    );
    Scheduler::new(
        supervisor,
        translation,
        sqlite,
        &root.join("work"),
        &root.join("private"),
        Arc::new(NoCompletionHook),
    )
    .unwrap()
}

fn dummy_preview_request(source: &Path) -> PreviewSampleRequest {
    PreviewSampleRequest {
        source_media: SourceMedia::new(source).unwrap(),
        sample: hinomo_core::domain::PreviewSample::new(
            hinomo_core::domain::ClipRange::new(0, 1000).unwrap(),
        )
        .unwrap(),
        engine_command: EngineCommand {
            env: Default::default(),
            program: "python".into(),
            args: Vec::new(),
        },
        params: crate::pipeline::WatermarkLamaParams {
            mask_regions: vec![[0.1, 0.1, 0.2, 0.2]],
            crop_padding: 16,
            dry_run_inpaint: true,
        },
        private_mode: hinomo_core::domain::PrivateMode(true),
        frame_samples: 1,
    }
}

#[tokio::test]
async fn major_2_preview_sample_rejected_when_gpu_gate_blocked() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source.mp4");
    fs::write(&source, b"stub").unwrap();
    let scheduler = make_test_scheduler(root.path());
    scheduler.inner.gpu.block_tree(root.path());

    let err = scheduler
        .run_preview_sample(
            &MediaTools::default(),
            dummy_preview_request(&source),
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, PipelineError::GpuUnavailable), "{err:?}");
}

#[tokio::test]
async fn major_2_preview_tree_termination_blocks_scheduler_gpu_gate() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source.mp4");
    fs::write(&source, b"stub").unwrap();
    let scheduler = make_test_scheduler(root.path());

    let mut workspace = scheduler.inner.private.create().unwrap();
    let err = scheduler
        .inner
        .accept_preview_attempt(
            &mut workspace,
            Err(crate::supervisor::SupervisorError::TreeTermination),
        )
        .unwrap_err();
    assert!(matches!(err, PipelineError::GpuUnavailable), "{err:?}");

    // TreeUnconfirmed must remain blocked even after resume() and block subsequent jobs & previews.
    scheduler.resume();
    assert!(matches!(
        scheduler
            .inner
            .gpu
            .acquire(false, 0, &CancellationToken::new())
            .await,
        Err(SchedulerError::GpuUnavailable)
    ));
    let preview_err = scheduler
        .run_preview_sample(
            &MediaTools::default(),
            dummy_preview_request(&source),
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(preview_err, PipelineError::GpuUnavailable),
        "{preview_err:?}"
    );
}

#[tokio::test]
async fn progress_forwarder_continues_after_broadcast_lag() {
    use hinomo_core::ipc::{IpcHeader, ProgressReport, ProtocolVersion};
    use std::num::NonZeroU64;

    let make_progress = |seq: u64, completed: u64| IpcEvent {
        header: IpcHeader {
            protocol_version: ProtocolVersion::V1,
            job_id: "job-lag".into(),
            stage_id: "stage-lag".into(),
            attempt_id: "attempt-1".into(),
            sequence: NonZeroU64::new(seq).unwrap(),
        },
        body: EventBody::Progress {
            report: ProgressReport::new(completed, NonZeroU64::new(10).unwrap(), None).unwrap(),
        },
    };

    let (event_tx, event_rx) = broadcast::channel::<IpcEvent>(2);
    let (forward_tx, mut forward_rx) = mpsc::unbounded_channel();

    // Overflow the capacity-2 broadcast channel before spawning the forwarder so
    // the first recv() returns RecvError::Lagged.
    for i in 1..=5 {
        let _ = event_tx.send(make_progress(i, i));
    }

    let handle =
        spawn_progress_forwarder(event_rx, forward_tx, "job-lag".into(), "stage-lag".into());

    let _ = event_tx.send(make_progress(6, 6));
    drop(event_tx);
    handle.await.unwrap();

    let mut received = Vec::new();
    while let Ok(update) = forward_rx.try_recv() {
        received.push(update.completed);
    }
    assert!(
        received.contains(&6),
        "forwarder stopped early on Lagged; received={received:?}"
    );
}

#[tokio::test]
async fn confirmed_lease_drop_allows_next_gpu_job() {
    let gate = Arc::new(GpuGate::default());
    let cancel = CancellationToken::new();
    let lease = gate.acquire(false, 0, &cancel).await.unwrap();
    drop(lease);
    let next = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        gate.acquire(true, 0, &cancel),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!next.recovering);
}

#[tokio::test]
async fn uncertain_lease_blocks_gpu_but_completes_cpu_subtitles() {
    use hinomo_core::domain::{ClipRange, PrivateMode, StageOrder, SubtitleCue, TermDictionary};
    let root = tempfile::tempdir().unwrap();
    let scheduler = make_test_scheduler(root.path());
    let gate = &scheduler.inner.gpu;
    let cancel = CancellationToken::new();
    let lease = gate.acquire(false, 0, &cancel).await.unwrap();
    let uncertain = root.path().join("uncertain");
    assert!(matches!(
        gate.accept_attempt(
            &uncertain,
            Err(crate::supervisor::SupervisorError::TreeTermination),
            ComputeBackend::Cuda,
        ),
        Err(SchedulerError::GpuUnavailable)
    ));
    drop(lease);
    gate.block_local_timeout();
    scheduler.resume();
    for local in [true, false] {
        assert!(matches!(
            gate.acquire(local, 0, &cancel).await,
            Err(SchedulerError::GpuUnavailable)
        ));
    }
    let input = root.path().join("source.mp4");
    fs::write(&input, b"source").unwrap();
    let job = JobRequest {
        job: Job {
            id: "cpu".into(),
            source_media: SourceMedia::new(&input).unwrap(),
            clip_range: None,
            stage_order: StageOrder::new(vec![]).unwrap(),
            output_directory: root.path().join("output"),
            private_mode: PrivateMode(true),
        },
        stages: vec![],
        translation: Some(TranslationPlan {
            track: SubtitleTrack {
                language: "ja".into(),
                cues: vec![SubtitleCue {
                    range: ClipRange::new(0, 1000).unwrap(),
                    text: "original".into(),
                }],
            },
            target_language: "ko".into(),
            dictionary: TermDictionary::default(),
            chunk_lines: std::num::NonZeroUsize::MIN,
            overlap: 0,
            remote: None,
            local: None,
            local_required_vram_mb: 0,
            approval: None,
            local_only: false,
        }),
        stt: None,
        stt_translation: None,
        subtitle_output: None,
        priority: 0,
    };
    let result = scheduler.submit(job).wait().await.unwrap();
    assert_eq!(result.state, JobState::Completed);
    assert!(result.outputs.iter().any(|output| output.path.is_file()));
    assert!(gate.must_preserve(&uncertain));
}

#[tokio::test]
async fn failed_attempt_cleans_only_owned_files_and_uncertain_preview_is_preserved() {
    let root = tempfile::tempdir().unwrap();
    let scheduler = make_test_scheduler(root.path());
    let source = root.path().join("input.mp4");
    let cache = root.path().join("hf-cache");
    let output = root.path().join("completed.mp4");
    for path in [&source, &cache, &output] {
        fs::write(path, b"keep").unwrap();
    }
    let report = scheduler.inner.supervisor.execute(AttemptRequest {
        command: EngineCommand {
            env: Default::default(),
            program: std::env::var_os("HINOMO_PYTHON").map(PathBuf::from).unwrap_or_else(|| "python".into()),
            args: vec!["-c".into(), "import pathlib,sys; sys.stdin.readline(); pathlib.Path('tmp').write_bytes(b'partial'); sys.exit(1)".into()],
        },
        job_id:"failure".into(),
        stage_id:"stage".into(),
        spec: RunSpec {
            engine_id:"mock".into(),
            attempt: NonZeroU32::MIN,
            source_media: SourceMedia::new(&source).unwrap(),
            output_path: "partial.mp4".into(),
            clip_range: None,
            private_mode: hinomo_core::domain::PrivateMode(false),
            params: Map::new(),
        },
        work_root: root.path().into(),
        required_vram_mb: 1024,
        validation: ArtifactValidation::NonEmptyFile,
    },CancellationToken::new()).await.unwrap();
    assert!(matches!(
        report.disposition,
        AttemptDisposition::Failed { .. }
    ));
    assert!(report.tree_terminated);
    assert!(!root.path().join(report.attempt_id).exists());
    let mut private = scheduler.inner.private.create().unwrap();
    let partial = private.path().join("partial");
    fs::write(&partial, b"live").unwrap();
    assert!(matches!(
        scheduler.inner.accept_preview_attempt(
            &mut private,
            Err(crate::supervisor::SupervisorError::TreeTermination)
        ),
        Err(PipelineError::GpuUnavailable)
    ));
    drop(private);
    assert_eq!(fs::read(partial).unwrap(), b"live");
    for path in [&source, &cache, &output] {
        assert_eq!(fs::read(path).unwrap(), b"keep");
    }
}

#[tokio::test]
async fn restored_gpu_wait_cancellation_discards_private_video_and_preserves_source() {
    use std::time::Duration;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let scheduler = make_test_scheduler(root);
    let source = root.join("original.mp4");
    assert!(hinomo_core::background_command("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x120:duration=1",
            "-c:v",
            "libx264"
        ])
        .arg(&source)
        .status()
        .unwrap()
        .success());
    let original = fs::read(&source).unwrap();
    let manager = &scheduler.inner.private;
    let mut workspace = manager.create().unwrap();
    let restored = workspace
        .path()
        .join("attempt/.kukkiri-ltx-job/restored.mp4");
    fs::create_dir_all(restored.parent().unwrap()).unwrap();
    fs::copy(&source, &restored).unwrap();
    let media_tools = MediaTools::default();
    RecoveryMeta::capture(&media_tools, &source, None, OutputContract::default())
        .unwrap()
        .save(workspace.path())
        .unwrap();
    workspace.retain_recoverable().unwrap();
    let sessions = manager.recoverable_sessions().unwrap();
    assert_eq!(sessions.len(), 1);
    let session = manager
        .recovery_session(&sessions[0].session_id)
        .unwrap()
        .unwrap();
    let gpu = &scheduler.inner.gpu;
    let held = gpu
        .acquire(false, 0, &CancellationToken::new())
        .await
        .unwrap();
    let queued = gpu.notify.notified();
    let job = scheduler
        .submit_restored(
            "restored".into(),
            &root.join("output"),
            session,
            SubmitOptions {
                final_encode: Some(FinalEncodeConfig {
                    codec: VideoCodec::Hevc,
                    media_tools,
                }),
                progress: None,
            },
        )
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), queued)
        .await
        .unwrap();
    assert!(!job.is_finished());
    assert!(restored.is_file());
    job.cancel();
    let result = tokio::time::timeout(Duration::from_secs(5), job.wait())
        .await
        .unwrap()
        .unwrap();
    drop(held);
    assert_eq!(result.state, JobState::Cancelled);
    assert!(result.failure.is_none() && result.outputs.is_empty());
    assert!(!restored.exists());
    assert!(manager.recoverable_sessions().unwrap().is_empty());
    assert_eq!(fs::read(source).unwrap(), original);
}

#[cfg(unix)]
#[tokio::test]
async fn apple_space_resume_probes_the_source_only_when_a_checkpoint_must_be_rebuilt() {
    use crate::pipeline::{build_watermark_lama_job, WatermarkLamaJobSpec};
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let scheduler = scheduler_with_supervisor(&root, apple_supervisor(true));
    let probe = root.join("ffprobe");
    let marker = root.join("ffprobe.seen");
    fs::write(&probe, "#!/bin/sh\n: > \"$0.seen\"\nexit 1\n").unwrap();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o700)).unwrap();
    scheduler.set_media_tools(MediaTools::new(root.join("unused-ffmpeg"), &probe));
    let source = root.join("source.mp4");
    fs::write(&source, b"source").unwrap();
    let request = || {
        let mut sample = dummy_preview_request(&source);
        sample.engine_command.program = root.join("missing-engine");
        let mut request = build_watermark_lama_job(WatermarkLamaJobSpec {
            job_id: "space".into(),
            source_media: sample.source_media,
            clip_range: None,
            output_directory: root.join("output"),
            private_mode: hinomo_core::domain::PrivateMode(false),
            engine_command: sample.engine_command,
            params: sample.params,
            priority: 0,
        })
        .unwrap();
        request.stages[0].validation = ArtifactValidation::NonEmptyFile;
        request
    };

    // Capture the actual stored plan with a deliberately absent engine.
    let first = scheduler.submit(request()).wait().await.unwrap();
    assert_eq!(first.state, JobState::Failed);
    fs::remove_file(&marker).unwrap();
    let db = &scheduler.inner.sqlite;
    let saved = db.load_resumable_job("space").unwrap();
    let plan = serde_json::to_string(&saved.stages).unwrap();
    let workspace = db
        .begin_with_plan(&saved.job, &scheduler.inner.work_root.join("unused"), &plan)
        .unwrap();
    let path = workspace.join("checkpoint.mkv");
    fs::write(&path, b"saved").unwrap();
    let artifact = ValidatedArtifact::from_existing(&workspace, &path).unwrap();
    db.commit_checkpoint("space", &saved.stages[0].stage_id, &artifact)
        .unwrap();
    db.finish("space", JobState::Failed, &[], 0).unwrap();

    fs::write(&path, b"").unwrap();
    let invalid = scheduler.submit(request()).wait().await.unwrap();
    assert_eq!(invalid.state, JobState::Failed);
    fs::remove_file(&marker).unwrap();

    fs::write(&path, b"saved").unwrap();
    let valid = scheduler.submit(request()).wait().await.unwrap();
    assert_eq!(valid.state, JobState::Completed);
    assert!(valid.attempts.is_empty());
    assert!(!marker.exists());
    assert_eq!(fs::read(&valid.outputs[0].path).unwrap(), b"saved");
}

fn save_apple_mosaic_checkpoint(
    scheduler: &Scheduler,
    root: &Path,
    id: &str,
    engine: &str,
    edit: impl FnOnce(&mut StoredStagePlan),
) -> PathBuf {
    let workspace = scheduler.inner.work_root.join(id);
    fs::create_dir(&workspace).unwrap();
    let source = root.join(format!("{id}.mp4"));
    fs::write(&source, b"source").unwrap();
    let job = Job {
        id: id.into(),
        source_media: SourceMedia::new(source).unwrap(),
        clip_range: None,
        stage_order: hinomo_core::domain::StageOrder::new(vec![Stage::MosaicRestoration]).unwrap(),
        output_directory: root.join("output"),
        private_mode: hinomo_core::domain::PrivateMode(false),
    };
    let mut stage = StoredStagePlan {
        stage: Stage::MosaicRestoration,
        stage_id: "mosaic-restoration".into(),
        engine_id: engine.into(),
        program: PathBuf::new(),
        args: vec![],
        artifact_name: "restored.mkv".into(),
        params: crate::pipeline::resolve_video_params(
            &scheduler.inner.catalog,
            engine,
            None,
            &Map::new(),
        )
        .unwrap(),
        validation: ArtifactValidation::Media(ArtifactExpectation {
            video_codec: Some("ffv1".into()),
            ..Default::default()
        }),
        backoff: "Any".into(),
        min_tile_size: None,
        required_vram_mb: 0,
    };
    edit(&mut stage);
    let plan = serde_json::to_string(&[&stage]).unwrap();
    let db = &scheduler.inner.sqlite;
    db.begin_with_plan(&job, &workspace, &plan).unwrap();
    let path = workspace.join(&stage.artifact_name);
    fs::write(&path, b"ffv1\n").unwrap();
    let artifact = ValidatedArtifact::from_existing(&workspace, &path).unwrap();
    db.commit_checkpoint(id, &stage.stage_id, &artifact)
        .unwrap();
    db.finish(id, JobState::Failed, &[], 0).unwrap();
    path
}

fn uninstalled_apple_engines(root: &Path) -> Arc<EngineInstaller> {
    Arc::new(EngineInstaller::new(
        root.join("engines-env"),
        root.join("engines"),
        EngineCatalog::for_backend(ComputeBackend::AppleMps).unwrap(),
        Arc::new(crate::installer::GithubUvProvider::new().unwrap()),
    ))
}

#[cfg(unix)]
#[tokio::test]
async fn apple_resume_only_requires_the_engine_and_kiyo_h264_for_unfinished_stages() {
    use crate::pipeline::{
        MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID, MOSAIC_KUKKIRI_LTX_ENGINE_ID, MOSAIC_LADA_ENGINE_ID,
    };
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let mut scheduler = scheduler_with_supervisor(&root, apple_supervisor(true));
    Arc::get_mut(&mut scheduler.inner).unwrap().catalog =
        EngineCatalog::for_backend(ComputeBackend::AppleMps)
            .unwrap()
            .with_unified_memory(Some(36 << 30));
    let installer = uninstalled_apple_engines(&root);
    let probe = root.join("ffprobe");
    // Report the test file's first line as its codec. No actual media tools or GPU.
    fs::write(&probe, r#"#!/bin/sh
for input do :; done
case "$input" in
    *.mkv) read -r codec < "$input" ;;
    *) exit 1 ;;
esac
printf '{"streams":[{"codec_type":"video","codec_name":"%s","width":64,"height":64,"avg_frame_rate":"30/1","duration":"1"}]}\n' "$codec"
"#).unwrap();
    fs::set_permissions(&probe, fs::Permissions::from_mode(0o700)).unwrap();
    scheduler.set_media_tools(MediaTools::new(root.join("no-ffmpeg"), probe));
    for (id, engine) in [
        ("lada", MOSAIC_LADA_ENGINE_ID),
        ("kiyo", MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID),
        ("ltx", MOSAIC_KUKKIRI_LTX_ENGINE_ID),
    ] {
        let path = save_apple_mosaic_checkpoint(&scheduler, &root, id, engine, |_| {});
        let resume = || {
            scheduler
                .resume_with_installer(
                    id,
                    SubmitOptions::default(),
                    &BTreeMap::new(),
                    Some(installer.clone()),
                )
                .unwrap()
        };
        fs::write(&path, b"h264\n").unwrap();
        let invalid = resume().wait().await.unwrap();
        assert_eq!(invalid.state, JobState::Failed);
        let reason = if cfg!(target_os = "macos") && engine != MOSAIC_LADA_ENGINE_ID {
            SchedulerError::AppleKiyoNeedsH264
        } else {
            SchedulerError::AppleResumeEngineUnavailable
        };
        assert_eq!(invalid.failure, Some(reason.to_string()));
        assert!(invalid.attempts.is_empty() && invalid.outputs.is_empty());

        fs::write(&path, b"ffv1\n").unwrap();
        let valid = resume().wait().await.unwrap();
        assert_eq!(valid.state, JobState::Completed);
        assert!(valid.attempts.is_empty());
        assert_eq!(fs::read(&valid.outputs[0].path).unwrap(), b"ffv1\n");
    }
}

#[tokio::test]
async fn apple_resume_rejects_stored_executables_arguments_and_weakened_validation() {
    use crate::pipeline::MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let scheduler = scheduler_with_supervisor(root, apple_supervisor(true));
    let installer = uninstalled_apple_engines(root);
    for id in ["program", "arguments", "no-codec", "no-probe", "nvenc"] {
        save_apple_mosaic_checkpoint(
            &scheduler,
            root,
            id,
            MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID,
            |stage| match id {
                "program" => stage.program = root.join("untrusted-program"),
                "arguments" => stage.args.push("untrusted-command".into()),
                "no-codec" => {
                    stage.validation = ArtifactValidation::Media(ArtifactExpectation::default())
                }
                "no-probe" => stage.validation = ArtifactValidation::NonEmptyFile,
                "nvenc" => {
                    stage
                        .params
                        .insert(CHECKPOINT_PARAM.into(), "near_lossless_nvenc".into());
                }
                _ => unreachable!(),
            },
        );
        assert!(matches!(
            scheduler.resume_with_installer(
                id,
                SubmitOptions::default(),
                &BTreeMap::new(),
                Some(installer.clone())
            ),
            Err(SchedulerError::NotResumable)
        ));
    }
}

#[tokio::test]
async fn apple_failure_pressure_preserves_preview_cleanup_and_encoder_recovery() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let scheduler = scheduler_with_supervisor(root, apple_supervisor(false));
    let source = root.join("private-source.mp4");
    fs::write(&source, b"source").unwrap();
    let tools = scheduler.media_tools();
    let preview =
        |cancel| scheduler.run_preview_sample(&tools, dummy_preview_request(&source), cancel);
    let error = preview(CancellationToken::new()).await.unwrap_err();
    assert!(matches!(
        error,
        PipelineError::EngineFailed { ref code, ref message }
            if code == "MEMORY_PRESSURE" && *message == SchedulerError::AppleMemoryPressure.to_string()
    ));
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(matches!(
        preview(cancelled).await,
        Err(PipelineError::Cancelled)
    ));
    assert!(!scheduler
        .inner
        .private
        .root()
        .read_dir()
        .unwrap()
        .flatten()
        .any(|e| e.path().is_dir()));

    let gate = &scheduler.inner.gpu;
    gate.block_local_timeout();
    gate.resume();
    let cancel = CancellationToken::new();
    assert!(matches!(
        gate.acquire_encoder(&scheduler.inner.supervisor, 0, &cancel)
            .await,
        Err(SchedulerError::AppleMemoryPressure)
    ));
    // A failed pressure check must not release the recovery gate.
    assert!(matches!(
        gate.acquire(false, 0, &cancel).await,
        Err(SchedulerError::GpuUnavailable)
    ));
    gate.resume();
    assert!(
        !gate
            .acquire_encoder(&apple_supervisor(true), 0, &cancel)
            .await
            .unwrap()
            .recovering
    );
}

#[tokio::test]
async fn apple_subtitle_mux_requires_a_video_stage_and_final_encoder() {
    use crate::pipeline::{
        attach_subtitle_pipeline, build_subtitle_only_job, build_watermark_lama_job,
        SttEngineParams, SubtitleJobSpec, WatermarkLamaJobSpec,
    };
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = root.join("private-source.mp4");
    fs::write(&source, b"source").unwrap();
    let scheduler = scheduler_with_supervisor(root, apple_supervisor(false));
    let preview = dummy_preview_request(&source);
    let subs = || SubtitleJobSpec {
        stt_command: preview.engine_command.clone(),
        stt_params: SttEngineParams::kotoba_whisper_mps(),
        translation: None,
        output_options: SubtitleOutputOptions {
            soft_mux: true,
            target_language: "ja".into(),
            ..Default::default()
        },
        required_vram_mb: 0,
    };
    let speech = build_subtitle_only_job(
        "only-speech".into(),
        preview.source_media.clone(),
        None,
        root.join("out"),
        preview.private_mode,
        0,
        subs(),
    )
    .unwrap();
    let video = build_watermark_lama_job(WatermarkLamaJobSpec {
        job_id: "no-encoder".into(),
        source_media: preview.source_media,
        clip_range: None,
        output_directory: root.join("out"),
        private_mode: preview.private_mode,
        engine_command: preview.engine_command.clone(),
        params: preview.params,
        priority: 0,
    })
    .unwrap();
    let mixed = attach_subtitle_pipeline(video, subs()).unwrap();
    for request in [speech, mixed] {
        assert!(matches!(
            scheduler.submit(request).wait().await,
            Err(SchedulerError::InvalidJob)
        ));
    }
    assert!(!root.join("out").exists());
    assert_eq!(scheduler.private_jobs().unwrap(), 0);
}

fn ipc_error_command(code: &str) -> EngineCommand {
    // Echo an IPC error containing the source path to exercise private-mode redaction.
    EngineCommand {
        env: Default::default(),
        program: std::env::var_os("HINOMO_PYTHON").map(PathBuf::from).unwrap_or_else(|| "python".into()),
        args: vec![
            "-c".into(),
            "import json,sys; e=json.loads(sys.stdin.readline()); path=e.pop('spec')['source_media']; e.update(type='error',code=sys.argv[1],message=path); print(json.dumps(e))".into(),
            code.into(),
        ],
    }
}

#[tokio::test]
async fn cuda_resume_preserves_legacy_flashvsr_plan_and_explicit_tile_limits() {
    use crate::pipeline::{
        UPSCALE_FLASHVSR_PLUS_ENGINE_ID as FLASH, UPSCALE_TSPAN_ENGINE_ID as TSPAN,
    };
    use hinomo_core::domain::{PrivateMode, StageOrder};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let scheduler = make_test_scheduler(root);
    let db = &scheduler.inner.sqlite;
    let catalog = &scheduler.inner.catalog;
    let source = root.join("source.mp4");
    fs::write(&source, b"source").unwrap();
    for (id, engine, stored_min, expected) in [
        ("legacy-flash", FLASH, None, 128),
        ("custom-flash", FLASH, Some(160), 160),
        ("custom-tspan", TSPAN, Some(128), 128),
    ] {
        let job = Job {
            id: id.into(),
            source_media: SourceMedia::new(&source).unwrap(),
            clip_range: None,
            stage_order: StageOrder::new(vec![Stage::Upscaling]).unwrap(),
            output_directory: root.join("output"),
            private_mode: PrivateMode(false),
        };
        let command = ipc_error_command("OOM");
        let mut params =
            crate::pipeline::resolve_video_params(catalog, engine, None, &Map::new()).unwrap();
        params.insert("tile_size".into(), 192.into());
        let stage = StoredStagePlan {
            stage: Stage::Upscaling,
            stage_id: "upscaling".into(),
            engine_id: engine.into(),
            program: command.program,
            args: command.args,
            artifact_name: "upscaled.mkv".into(),
            params,
            validation: ArtifactValidation::NonEmptyFile,
            backoff: "Any".into(),
            min_tile_size: stored_min,
            required_vram_mb: catalog.get(engine).unwrap().min_vram_mb,
        };
        let plan = serde_json::to_string(&[stage]).unwrap();
        assert_eq!(plan.contains("min_tile_size"), stored_min.is_some());
        let workspace = scheduler.inner.work_root.join(Uuid::new_v4().to_string());
        fs::create_dir(&workspace).unwrap();
        db.begin_with_plan(&job, &workspace, &plan).unwrap();
        db.finish(id, JobState::Failed, &[], 0).unwrap();

        let result = scheduler
            .resume_job(id, SubmitOptions::default())
            .unwrap()
            .wait()
            .await
            .unwrap();
        assert_eq!(result.attempts.len(), 2, "{id}");
        let retry = result.attempts[1].oom_backoff.as_ref().unwrap();
        assert_eq!(retry.after.tile_size, Some(expected), "{id}");
    }
}

#[tokio::test]
async fn apple_ltx_never_retains_private_recovery_files_or_retries_staged() {
    use crate::pipeline::{
        build_video_pipeline_job_with_catalog, VideoPipelineJobSpec,
        MOSAIC_KUKKIRI_LTX_ENGINE_ID as LTX,
    };
    use hinomo_core::domain::{PrivateMode, StageOrder};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = root.join("private-source.mp4");
    fs::write(&source, b"source").unwrap();
    let mut scheduler = scheduler_with_supervisor(root, apple_supervisor(true));
    let catalog = EngineCatalog::for_backend(ComputeBackend::AppleMps)
        .unwrap()
        .with_unified_memory(Some(36 << 30));
    Arc::get_mut(&mut scheduler.inner).unwrap().catalog = catalog.clone();
    scheduler.set_media_tools(MediaTools::new(
        root.join("no-ffmpeg"),
        root.join("no-ffprobe"),
    ));
    let request = build_video_pipeline_job_with_catalog(
        VideoPipelineJobSpec {
            job_id: "private-ltx".into(),
            source_media: SourceMedia::new(&source).unwrap(),
            clip_range: None,
            stage_order: StageOrder::new(vec![Stage::MosaicRestoration]).unwrap(),
            stages: vec![VideoStageSpec::custom(
                Stage::MosaicRestoration,
                LTX,
                ipc_error_command("ENGINE_CRASH"),
                Map::new(),
            )],
            output_directory: root.join("output"),
            private_mode: PrivateMode(true),
            hardware_tier: None,
            priority: 0,
        },
        &catalog,
    )
    .unwrap();
    let result = scheduler.submit(request).wait().await.unwrap();
    // The supervisor independently checks physical memory before spawning the
    // mock. Both early refusal and engine failure must clean private files.
    assert_eq!(
        result.failure,
        Some(SchedulerError::StageFailed.to_string())
    );
    assert_eq!(scheduler.private_jobs().unwrap(), 0);
    assert!(scheduler
        .inner
        .private
        .recoverable_sessions()
        .unwrap()
        .is_empty());
    let policy = OomBackoffPolicy::for_engine(LTX);
    let current = OomParameters {
        staged_mode: Some("single".into()),
        ..Default::default()
    };
    assert_eq!(
        scheduler.inner.after_oom(policy, 1, current.clone()),
        OomDecision::Fail
    );
    let cuda = make_test_scheduler(&root.join("cuda"));
    assert!(matches!(
        cuda.inner.after_oom(policy, 1, current),
        OomDecision::Retry(_)
    ));
}

#[tokio::test]
async fn apple_failure_video_and_speech_expose_only_safe_diagnostics() {
    use crate::pipeline::{
        build_subtitle_only_job, build_watermark_lama_job, SttEngineParams, SubtitleJobSpec,
        WatermarkLamaJobSpec,
    };
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let source = root.join("private-source.mp4");
    fs::write(&source, b"source").unwrap();
    for (ready, code, expected) in [
        (false, "ENGINE_CRASH", SchedulerError::AppleMemoryPressure),
        (true, "MODEL_MISSING", SchedulerError::AppleModelMissing),
        (true, "OOM", SchedulerError::AppleOutOfMemory),
        (true, "ENGINE_CRASH", SchedulerError::StageFailed),
    ] {
        let scheduler = scheduler_with_supervisor(root, apple_supervisor(ready));
        scheduler.set_media_tools(MediaTools::new(
            root.join("no-ffmpeg"),
            root.join("no-ffprobe"),
        ));
        let command = ipc_error_command(code);
        let preview = dummy_preview_request(&source);
        let speech = build_subtitle_only_job(
            "speech".into(),
            preview.source_media.clone(),
            None,
            root.join("output"),
            preview.private_mode,
            0,
            SubtitleJobSpec {
                stt_command: command.clone(),
                stt_params: SttEngineParams::kotoba_whisper_mps(),
                translation: None,
                output_options: SubtitleOutputOptions::default(),
                required_vram_mb: 0,
            },
        )
        .unwrap();
        let video = build_watermark_lama_job(WatermarkLamaJobSpec {
            job_id: "video".into(),
            source_media: preview.source_media,
            clip_range: None,
            output_directory: root.join("output"),
            private_mode: preview.private_mode,
            engine_command: command,
            params: preview.params,
            priority: 0,
        })
        .unwrap();
        for request in [video, speech] {
            let result = scheduler.submit(request).wait().await.unwrap();
            assert_eq!(result.state, JobState::Failed);
            assert_eq!(result.failure, Some(expected.to_string()));
            assert_eq!(result.attempts.len(), usize::from(ready));
            assert_eq!(scheduler.private_jobs().unwrap(), 0);
        }
    }
}

#[test]
fn apple_failure_seedvr2_oom_never_enables_cpu_swap_or_changes_cuda_behavior() {
    use crate::supervisor::{RecoveryError, SupervisorError};
    let temp = tempfile::tempdir().unwrap();
    let apple = scheduler_with_supervisor(&temp.path().join("apple"), apple_supervisor(true));
    let cuda = make_test_scheduler(&temp.path().join("cuda"));
    for id in ["upscale-seedvr2-3b", "upscale-seedvr2-7b"] {
        let policy = OomBackoffPolicy::for_engine(id);
        let minimum = OomParameters {
            vae_encode_tile_size: Some(128),
            vae_decode_tile_size: Some(128),
            batch_size: Some(1),
            blocks_to_swap: Some(0),
            ..Default::default()
        };
        assert_eq!(
            apple.inner.after_oom(policy, 1, minimum.clone()),
            OomDecision::Fail
        );
        let OomDecision::Retry(delta) = cuda.inner.after_oom(policy, 1, minimum.clone()) else {
            panic!("CUDA should retain its block swap retry");
        };
        assert_eq!(delta.after.blocks_to_swap, Some(8));
        let larger = OomParameters {
            batch_size: Some(5),
            ..minimum
        };
        let OomDecision::Retry(delta) = apple.inner.after_oom(policy, 1, larger) else {
            panic!("a smaller batch should be retried");
        };
        assert_eq!(delta.after.batch_size, Some(1));
        assert_eq!(delta.after.blocks_to_swap, Some(0));
    }
    for code in [EngineErrorCode::Oom, EngineErrorCode::ModelMissing] {
        assert!(matches!(
            cuda.inner.stage_failure(code),
            SchedulerError::StageFailed
        ));
    }
    assert!(matches!(
        cuda.inner.gpu.accept_attempt(
            temp.path(),
            Err(SupervisorError::Gpu(RecoveryError::Timeout)),
            ComputeBackend::Cuda,
        ),
        Err(SchedulerError::StageFailed)
    ));
    assert!(matches!(
        apple.inner.gpu.accept_attempt(
            temp.path(),
            Err(SupervisorError::TreeTermination),
            ComputeBackend::AppleMps,
        ),
        Err(SchedulerError::GpuUnavailable)
    ));
    assert!(apple.inner.gpu.must_preserve(temp.path()));
}

#[tokio::test]
async fn encoder_accepts_recovered_unified_memory_without_a_vram_reading() {
    let supervisor = apple_supervisor(true);
    let gate = Arc::new(GpuGate::default());
    gate.block_local_timeout();
    gate.resume();
    let lease = gate
        .acquire_encoder(&supervisor, 0, &CancellationToken::new())
        .await
        .unwrap();
    assert!(!lease.recovering);
}

#[tokio::test]
async fn encoder_checks_vram_only_on_resume_and_confirms_recovery() {
    use crate::supervisor::{GpuMonitor, RecoveryError, SupervisorConfig};
    use std::sync::atomic::AtomicUsize;

    #[derive(Default)]
    struct Monitor(AtomicUsize);
    #[async_trait::async_trait]
    impl GpuMonitor for Monitor {
        async fn available_vram_mb(&self) -> Result<u64, RecoveryError> {
            match self.0.fetch_add(1, Ordering::SeqCst) {
                0 => Err(RecoveryError::QueryFailed),
                _ => Ok(1),
            }
        }
    }

    let monitor = Arc::new(Monitor::default());
    let supervisor = Supervisor::new(monitor.clone(), SupervisorConfig::default());
    let gate = Arc::new(GpuGate::default());
    let cancel = CancellationToken::new();
    let acquire = || gate.acquire_encoder(&supervisor, 0, &cancel);
    drop(acquire().await.unwrap());
    assert_eq!(monitor.0.load(Ordering::SeqCst), 0);
    gate.block_local_timeout();
    gate.resume();
    assert!(matches!(
        acquire().await,
        Err(SchedulerError::GpuUnavailable)
    ));
    assert!(matches!(
        acquire().await,
        Err(SchedulerError::GpuUnavailable)
    ));
    assert_eq!(monitor.0.load(Ordering::SeqCst), 1);
    gate.resume();
    assert!(!acquire().await.unwrap().recovering);
    drop(acquire().await.unwrap());
    assert_eq!(monitor.0.load(Ordering::SeqCst), 2);
}
