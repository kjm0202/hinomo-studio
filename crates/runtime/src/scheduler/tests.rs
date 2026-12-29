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
        gate.accept_attempt(Path::new("test"), report),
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
    let sqlite = Arc::new(SqliteStore::open(&root.join("state.sqlite")).unwrap());
    let supervisor = Supervisor::new(
        Arc::new(ReadyGpuStub),
        crate::supervisor::SupervisorConfig::default(),
    );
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

#[tokio::test]
async fn seedvr2_native_failure_survives_scheduler_cleanup_and_retries_only_once() {
    use hinomo_core::domain::PrivateMode;
    let root = tempfile::tempdir().unwrap();
    let scheduler = make_test_scheduler(root.path());
    let source = root.path().join("source.mkv");
    fs::write(&source, b"input").unwrap();
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../engines/sdk");
    let worker = r#"
import os, sys
from pathlib import Path
sys.path.insert(0, sys.argv[1])
import hinomo_ipc
session = hinomo_ipc.EngineSession()
session.receive_run()
session.emit("ready")
out = Path.cwd() / "attempt.mkv"
retry = os.getenv("HINOMO_SEEDVR2_RETRY_2D") == "1"
with Path(sys.argv[2]).open("a") as log:
    log.write("2" if retry else "3")
if not retry or sys.argv[3] == "twice":
    out.write_bytes(b"partial")
    Path(".seedvr2-native-active").touch()
    if sys.argv[3] == "invalid":
        session.error("INVALID_INPUT", "bad video")
        sys.exit(1)
    os._exit(33)
assert not out.exists()
out.write_bytes(b"complete")
session.result(out)
"#;
    for (mode, log) in [("recover", "32"), ("twice", "32"), ("invalid", "3")] {
        let trace = root.path().join(format!("{mode}.txt"));
        let work = root.path().join(mode);
        fs::create_dir(&work).unwrap();
        let request = AttemptRequest {
            command: EngineCommand {
                env: Default::default(),
                program: std::env::var_os("HINOMO_PYTHON")
                    .unwrap_or_else(|| "python".into())
                    .into(),
                args: vec![
                    "-c".into(),
                    worker.into(),
                    sdk.clone().into_os_string(),
                    trace.clone().into_os_string(),
                    mode.into(),
                ],
            },
            job_id: mode.into(),
            stage_id: "upscaling".into(),
            spec: RunSpec {
                engine_id: "upscale-seedvr2-3b".into(),
                attempt: NonZeroU32::MIN,
                source_media: SourceMedia::new(&source).unwrap(),
                output_path: "attempt.mkv".into(),
                clip_range: None,
                private_mode: PrivateMode(false),
                params: Map::new(),
            },
            work_root: work.clone(),
            required_vram_mb: 8192,
            validation: ArtifactValidation::NonEmptyFile,
        };
        let report = scheduler
            .inner
            .supervisor
            .execute(request, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(trace).unwrap(), log);
        let recovered = mode == "recover";
        assert_eq!(
            matches!(report.disposition, AttemptDisposition::Completed(_)),
            recovered
        );
        assert_eq!(fs::read_dir(work).unwrap().count(), usize::from(recovered));
    }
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
            Err(crate::supervisor::SupervisorError::TreeTermination)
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
                    codec: NvencCodec::Hevc,
                    backend: VideoEncoderBackend::Nvenc,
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
