use super::dto::{resolve_data_dir_with, resolve_engines_dir_with};
use super::power::{queue_blocks_power, PowerState};
#[cfg(windows)]
use super::JobProgressEvent;
use super::{
    AppRuntime, ClipRangeInput, DisabledTranslationTransport, JobSummary, PreviewSampleInput,
    SaveTermDictionaryInput, SaveTranslationProfileInput, SchedulePowerActionInput, SubmitJobInput,
    SubtitleJobInput, VideoStageInput,
};
use crate::operations::OperationState;
use async_trait::async_trait;
use hinomo_core::domain::{
    CheckpointMode, HardwareTier, PrivateMode, SourceMedia, Stage, TermEntry, TranslationLocation,
};
use hinomo_media::{MediaTools, NvencCodec};
use hinomo_runtime::installer::UvProvider;
use hinomo_runtime::keyring::{MemorySecretStore, SecretStore};
use hinomo_runtime::pipeline::{
    build_video_pipeline_job, VideoPipelineJobSpec, MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID,
    MOSAIC_KUKKIRI_LTX_ENGINE_ID, STT_KOTOBA_WHISPER_ENGINE_ID, UPSCALE_FLASHVSR_PLUS_ENGINE_ID,
    UPSCALE_SEEDVR2_3B_ENGINE_ID, UPSCALE_SEEDVR2_7B_ENGINE_ID, UPSCALE_TSPAN_ENGINE_ID,
    WATERMARK_DIFFUERASER_ENGINE_ID, WATERMARK_LAMA_ENGINE_ID, WATERMARK_PROPAINTERX_ENGINE_ID,
};
use hinomo_runtime::power::{PowerAction, PowerExecutor};
use hinomo_runtime::supervisor::{EngineCommand, GpuMonitor};
use hinomo_runtime::translate::{
    TranslateError, TranslationRequest, TranslationResponse, TranslationTransport,
};
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use std::{env, fs};
use tokio::sync::mpsc;
use uuid::Uuid;

use hinomo_runtime::privacy::PrivateWorkspaces;
use hinomo_runtime::{installer::InstallerError, supervisor::RecoveryError};

struct ReadyGpu;
#[async_trait]
impl GpuMonitor for ReadyGpu {
    async fn available_vram_mb(&self) -> Result<u64, RecoveryError> {
        Ok(16384)
    }
}

struct StubUv;
#[async_trait]
impl UvProvider for StubUv {
    fn find_on_path(&self) -> Option<PathBuf> {
        None
    }
    async fn download(&self, _destination: &Path) -> Result<(), InstallerError> {
        Err(InstallerError::Download("offline test stub".into()))
    }
}

#[test]
fn data_override_wins_over_portable_file() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("portable.txt"), "").unwrap();
    let exe = root.path().join("hinomo-desktop.exe");
    let custom = root.path().join("custom");
    assert_eq!(
        resolve_data_dir_with(Some(custom.clone()), Some(&exe), || unreachable!()),
        custom
    );
}

#[test]
fn portable_file_selects_data_beside_exe() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("portable.txt"), "").unwrap();
    let exe = root.path().join("hinomo-desktop.exe");
    assert_eq!(
        resolve_data_dir_with(Some(PathBuf::new()), Some(&exe), || unreachable!()),
        root.path().join("data")
    );
}

#[test]
fn missing_or_directory_marker_uses_default_data_dir() {
    let root = tempfile::tempdir().unwrap();
    let exe = root.path().join("hinomo-desktop.exe");
    let fallback = || root.path().join("default");
    assert_eq!(
        resolve_data_dir_with(None, Some(&exe), fallback),
        fallback()
    );
    fs::create_dir(root.path().join("portable.txt")).unwrap();
    assert_eq!(
        resolve_data_dir_with(None, Some(&exe), fallback),
        fallback()
    );
    assert_eq!(resolve_data_dir_with(None, None, fallback), fallback());
}

#[test]
fn finds_engines_beside_exe() {
    let root = tempfile::tempdir().unwrap();
    let engines = root.path().join("engines");
    let lama = engines.join("watermark-lama");
    fs::create_dir_all(&lama).unwrap();
    fs::write(lama.join("entrypoint.py"), "").unwrap();
    let exe = root.path().join("hinomo-desktop.exe");
    assert_eq!(
        resolve_engines_dir_with(None, Some(exe)),
        engines.canonicalize().unwrap()
    );
}

fn test_engines_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../engines")
        .canonicalize()
        .unwrap()
}

#[test]
fn app_bundle_never_falls_back_to_a_launch_directory() {
    let root = tempfile::tempdir().unwrap();
    let contents = root.path().join("한글 App.app/Contents");
    let exe = contents.join("MacOS/hinomo-desktop");
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::write(contents.join("MacOS/portable.txt"), "").unwrap();
    assert_eq!(
        resolve_data_dir_with(None, Some(&exe), || root.path().join("outside")),
        root.path().join("outside")
    );
    let cwd = test_engines_dir().parent().unwrap().to_owned();
    assert_eq!(
        resolve_engines_dir_with(Some(cwd), Some(exe)),
        contents.join("Resources/engines")
    );
}

#[tokio::test]
async fn missing_metal_prevents_package_download_and_marks_the_catalog() {
    use hinomo_runtime::catalog::ComputeBackend;
    struct NoMetal;
    #[async_trait]
    impl GpuMonitor for NoMetal {
        fn backend(&self) -> ComputeBackend {
            ComputeBackend::AppleMps
        }
        fn unified_memory_ready(&self) -> Result<bool, RecoveryError> {
            Err(RecoveryError::MetalUnavailable)
        }
        async fn available_vram_mb(&self) -> Result<u64, RecoveryError> {
            panic!("unexpected VRAM check")
        }
    }
    let root = tempfile::tempdir().unwrap();
    let app = AppRuntime::new(
        root.path().join("data"),
        test_engines_dir(),
        Arc::new(NoMetal),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
    )
    .unwrap();
    let catalog = app.list_engines().unwrap();
    assert_eq!(catalog.len(), 12);
    assert!(catalog.iter().all(
        |engine| engine.unavailable_reason == Some("metal_unavailable") && !engine.installable
    ));
    let result = app
        .install_engine(catalog[0].id.clone(), true, |_| {
            panic!("unexpected download")
        })
        .await;
    assert!(result.unwrap_err().contains("Metal"));
    assert!(app.list_active_operations().is_empty());
}

#[tokio::test]
async fn lists_thirteen_engines_and_registers_byob_sdk() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = AppRuntime::new(
        dir.path().join("data"),
        test_engines_dir(),
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
    )
    .unwrap();

    let engines = runtime.list_engines().unwrap();
    assert_eq!(engines.len(), 13);
    let lama = engines
        .iter()
        .find(|item| item.id == "watermark-lama")
        .unwrap();
    assert!(lama.installable);
    assert!(!lama.installed);
    let byob = engines
        .iter()
        .find(|item| item.id == "upscale-rtx-byob")
        .unwrap();
    assert!(byob.byob);
    assert!(!byob.installed);

    let sdk = dir.path().join("rtx-sdk");
    fs::create_dir(&sdk).unwrap();
    fs::write(sdk.join("nvVideoEffects.dll"), b"stub").unwrap();
    assert!(runtime
        .register_byob_engine("upscale-rtx-byob", &sdk, false)
        .is_err());
    let status = runtime
        .register_byob_engine("upscale-rtx-byob", &sdk, true)
        .unwrap();
    assert!(status.installed);
    assert!(status.byob_path.is_some());

    runtime.uninstall_engine("upscale-rtx-byob").unwrap();
    let engines_after = runtime.list_engines().unwrap();
    assert!(
        !engines_after
            .iter()
            .find(|item| item.id == "upscale-rtx-byob")
            .unwrap()
            .installed
    );
}

#[tokio::test]
async fn probe_and_frame_extraction_return_png_data_url_without_disk_cache() {
    if !ffmpeg_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("sample.mp4");
    let generated = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-n",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x120:rate=24",
            "-t",
            "2",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&source)
        .output()
        .unwrap();
    assert!(generated.status.success());

    let runtime = AppRuntime::new(
        dir.path().join("data"),
        test_engines_dir(),
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
    )
    .unwrap();

    let probed = runtime.probe_media(source.clone()).await.unwrap();
    assert_eq!(
        (probed.media_info.width, probed.media_info.height),
        (160, 120)
    );
    assert!(probed
        .preview_frame_data_url
        .starts_with("data:image/png;base64,"));

    let frame = runtime.extract_preview_frame(source, 500).await.unwrap();
    assert_eq!(frame.timestamp_ms, 500);
    assert!(frame.data_url.starts_with("data:image/png;base64,"));
    assert_eq!(runtime.sqlite_job_count().unwrap(), 0);
}

fn python_for_tests() -> PathBuf {
    env::var_os("HINOMO_PYTHON")
        .map(PathBuf::from)
        .unwrap_or_else(|| "python".into())
}

fn test_dependency(command: &mut std::process::Command, requirement: &str) -> bool {
    if command.output().is_ok_and(|output| output.status.success()) {
        return true;
    }
    if env::var("HINOMO_STRICT_TESTS").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true")) {
        panic!("HINOMO_STRICT_TESTS: missing {requirement}");
    }
    eprintln!("SKIP: missing {requirement}");
    false
}

fn ffmpeg_available() -> bool {
    test_dependency(
        std::process::Command::new("ffmpeg").arg("-version"),
        "ffmpeg",
    )
}

fn lama_deps_available() -> bool {
    ffmpeg_available()
        && test_dependency(
            std::process::Command::new(python_for_tests()).args(["-c", "import av, cv2, numpy"]),
            "HINOMO_PYTHON with av, cv2, numpy",
        )
}

fn make_test_video(path: &Path, seconds: u32) {
    let output = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-n",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x120:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-t",
            &seconds.to_string(),
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
        ])
        .arg(path)
        .output()
        .unwrap();
    assert!(output.status.success());
}

#[tokio::test]
async fn major_1_cancel_job_terminates_engine_and_reports_cancelled_with_zero_outputs() {
    if !lama_deps_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("long.mp4");
    let output_dir = dir.path().join("outputs");
    fs::create_dir(&output_dir).unwrap();
    make_test_video(&source, 30);

    let engines_dir = test_engines_dir();
    let lama_cmd = EngineCommand {
        env: Default::default(),
        program: python_for_tests(),
        args: vec![engines_dir
            .join("watermark-lama")
            .join("entrypoint.py")
            .into_os_string()],
    };
    let runtime = AppRuntime::new(
        dir.path().join("data"),
        engines_dir,
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        Some(lama_cmd),
    )
    .unwrap();

    let (tx, mut rx) = mpsc::unbounded_channel();
    let submitted = runtime
        .submit_job(
            SubmitJobInput {
                checkpoint_mode: Default::default(),
                source_path: source,
                output_directory: output_dir.clone(),
                clip_range: None,
                stages: Vec::new(),
                hardware_tier: None,
                mask_regions: vec![[0.5, 0.5, 0.3, 0.2]],
                crop_padding: 16,
                codec: NvencCodec::Hevc,
                private_mode: false,
                dry_run_inpaint: true,
                subtitle: None,
            },
            move |event| {
                let _ = tx.send(event);
            },
        )
        .unwrap();

    // Wait until the engine has started reporting progress, then cancel via AppRuntime::cancel_job.
    let mut events = Vec::new();
    let mut cancelled_sent = false;
    while let Some(event) = tokio::time::timeout(Duration::from_secs(60), rx.recv())
        .await
        .expect("timed out waiting for job events")
    {
        let is_terminal = event.state != "running";
        if !cancelled_sent && event.state == "running" && event.completed > 0 {
            assert!(runtime.cancel_job(&submitted.id).unwrap());
            cancelled_sent = true;
        }
        events.push(event);
        if is_terminal {
            break;
        }
    }
    assert!(cancelled_sent, "job finished before cancel could be issued");

    // Ensure no late "running" event arrives after terminal event.
    assert!(
        tokio::time::timeout(Duration::from_millis(200), rx.recv())
            .await
            .is_ok_and(|next| next.is_none()),
        "expected event channel to close cleanly after terminal event"
    );

    let last = events.last().unwrap();
    assert_eq!(last.state, "cancelled", "expected cancelled, got {last:?}");
    assert!(last.outputs.is_empty());
    assert_eq!(fs::read_dir(&output_dir).unwrap().count(), 0);

    let listed = runtime.list_jobs().unwrap();
    let summary = listed.iter().find(|job| job.id == submitted.id).unwrap();
    assert_eq!(summary.state, "cancelled");
    assert!(summary.outputs.is_empty());
}

#[tokio::test]
async fn major_3_progress_events_drain_before_terminal_state_and_never_revert() {
    if !lama_deps_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("short.mp4");
    let output_dir = dir.path().join("outputs");
    fs::create_dir(&output_dir).unwrap();
    make_test_video(&source, 2);

    let engines_dir = test_engines_dir();
    let lama_cmd = EngineCommand {
        env: Default::default(),
        program: python_for_tests(),
        args: vec![engines_dir
            .join("watermark-lama")
            .join("entrypoint.py")
            .into_os_string()],
    };
    let runtime = AppRuntime::new(
        dir.path().join("data"),
        engines_dir,
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        Some(lama_cmd),
    )
    .unwrap();

    let (tx, mut rx) = mpsc::unbounded_channel();
    let submitted = runtime
        .submit_job(
            SubmitJobInput {
                checkpoint_mode: Default::default(),
                source_path: source,
                output_directory: output_dir,
                clip_range: Some(ClipRangeInput {
                    start_ms: 0,
                    end_ms: 1500,
                }),
                stages: Vec::new(),
                hardware_tier: None,
                mask_regions: vec![[0.5, 0.5, 0.3, 0.2]],
                crop_padding: 16,
                codec: NvencCodec::Hevc,
                private_mode: false,
                dry_run_inpaint: true,
                subtitle: None,
            },
            move |event| {
                let _ = tx.send(event);
            },
        )
        .unwrap();

    let mut events = Vec::new();
    while let Some(event) = tokio::time::timeout(Duration::from_secs(60), rx.recv())
        .await
        .expect("timed out waiting for job completion")
    {
        events.push(event);
    }

    assert!(
        events.iter().any(|event| event.state == "running"),
        "expected at least one running progress event"
    );
    let terminal_index = events
        .iter()
        .position(|event| event.state != "running")
        .expect("expected a terminal event");
    assert_eq!(
        terminal_index,
        events.len() - 1,
        "terminal event must be strictly last with 0 trailing running events: {events:?}"
    );
    assert_eq!(events[terminal_index].state, "completed");
    assert_eq!(events[terminal_index].phase, "completed");
    assert_eq!(events[terminal_index].outputs.len(), 1);

    let listed = runtime.list_jobs().unwrap();
    let summary = listed.iter().find(|job| job.id == submitted.id).unwrap();
    assert_eq!(summary.state, "completed");
    assert_eq!(summary.phase, "completed");
    assert_eq!(summary.outputs.len(), 1);
}

struct FailingGpu;
#[async_trait]
impl GpuMonitor for FailingGpu {
    async fn available_vram_mb(&self) -> Result<u64, RecoveryError> {
        Err(RecoveryError::QueryFailed)
    }
}

fn all_engine_overrides(engines_dir: &Path) -> HashMap<String, EngineCommand> {
    let py = python_for_tests();
    let mut map = HashMap::new();
    for id in [
        WATERMARK_LAMA_ENGINE_ID,
        MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID,
        UPSCALE_TSPAN_ENGINE_ID,
    ] {
        map.insert(
            id.to_owned(),
            EngineCommand {
                env: Default::default(),
                program: py.clone(),
                args: vec![engines_dir.join(id).join("entrypoint.py").into_os_string()],
            },
        );
    }
    map
}

fn test_runtime(root: &Path) -> AppRuntime {
    let engines = test_engines_dir();
    AppRuntime::new(
        root.join("data"),
        engines.clone(),
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
    )
    .unwrap()
    .with_engine_command_overrides(all_engine_overrides(&engines))
}

#[tokio::test]
async fn portable_engine_uses_same_tspan_weights_as_app() {
    let root = tempfile::tempdir().unwrap();
    let exe = root.path().join("hinomo-desktop.exe");
    fs::write(root.path().join("portable.txt"), "").unwrap();
    let local = root.path().join("local-app-data");
    let data = resolve_data_dir_with(None, Some(&exe), || local.join("HinomoStudio"));
    let engines = test_engines_dir();
    let mut overrides = all_engine_overrides(&engines);
    let env = &mut overrides.get_mut(UPSCALE_TSPAN_ENGINE_ID).unwrap().env;
    env.insert("LOCALAPPDATA".into(), local.into_os_string());
    env.insert("HINOMO_DATA_DIR".into(), "stale".into());
    let runtime = AppRuntime::new(
        data.clone(),
        engines,
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
    )
    .unwrap()
    .with_engine_command_overrides(overrides);
    let mut command = runtime
        .resolve_engine_command(UPSCALE_TSPAN_ENGINE_ID)
        .unwrap();
    assert!(data.is_absolute());
    assert_eq!(
        command.env[&OsString::from("HINOMO_DATA_DIR")],
        data.as_os_str()
    );
    let models = data.join("models").join(UPSCALE_TSPAN_ENGINE_ID);
    fs::create_dir_all(&models).unwrap();
    let weights = models.join("tspan_2x.pth");
    fs::write(&weights, [0; 1024]).unwrap();
    let status = runtime.installer.weights_status(UPSCALE_TSPAN_ENGINE_ID);
    assert_eq!(status.weights_path.as_deref(), Some(models.as_path()));
    assert_eq!(status.weights_bytes, 1024);
    command.args.splice(
            ..0,
            [
                "-B".into(),
                "-c".into(),
                "import runpy, sys; adapter = runpy.run_path(sys.argv[1]); assert adapter['resolve_default_model_path'](2) == adapter['Path'](sys.argv[2])".into(),
            ],
        );
    command.args.push(weights.into_os_string());
    let output = command
        .to_process()
        .current_dir(root.path())
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn orphan(root: &Path) -> (String, PathBuf) {
    let id = Uuid::new_v4().to_string();
    let path = root.join("data/private").join(&id);
    fs::create_dir_all(&path).unwrap();
    fs::write(
        path.join(".hinomo-private-session"),
        b"hinomo-private-session-v1\n",
    )
    .unwrap();
    fs::write(path.join(".active"), []).unwrap();
    (id, path)
}

fn orphan_parts(root: &Path, source: &Path) -> (String, PathBuf) {
    let (id, path) = orphan(root);
    let job = path.join("attempt/.kukkiri-ltx-old/restored.mp4.kukkiri-job");
    fs::create_dir_all(&job).unwrap();
    fs::write(job.join("job.json"), serde_json::json!({
            "identity":{"source":source,"config":{"version":"ltx-v1.2","sensitivity":"high","codec":"hevc"}},
            "parts":[[0,10],[10,20],[20,30]]
        }).to_string()).unwrap();
    for i in 0..2 {
        fs::write(
            job.join(format!("part{i:03}.json")),
            br#"{"output_bytes":4}"#,
        )
        .unwrap();
        fs::write(job.join(format!("part{i:03}.hevc")), b"data").unwrap();
    }
    fs::write(job.join("part002.json"), br#"{"output_bytes":8}"#).unwrap();
    (id, path)
}

#[test]
fn private_startup_removes_unverifiable_prepared_and_changed_sources() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source.mp4");
    fs::write(&source, b"original").unwrap();
    let (_, legacy) = orphan_parts(root.path(), &source);
    let dir = legacy.join("attempt/.kukkiri-ltx-old");
    let prepared = dir.join("nvdec_input.mp4");
    fs::write(&prepared, b"silent").unwrap();
    let job = dir.join("restored.mp4.kukkiri-job/job.json");
    let mut data: serde_json::Value = serde_json::from_slice(&fs::read(&job).unwrap()).unwrap();
    data["identity"]["source"] = serde_json::json!(prepared);
    fs::write(job, data.to_string()).unwrap();
    let (_, changed) = orphan_parts(root.path(), &source);
    fs::write(
        changed.join("recovery-meta.json"),
        serde_json::json!({
            "original_source_media":source, "size":8, "mtime_ns":0, "has_audio":true
        })
        .to_string(),
    )
    .unwrap();
    let runtime = test_runtime(root.path());
    assert!(runtime
        .list_recoverable_private_sessions()
        .unwrap()
        .is_empty());
    assert!(!legacy.exists() && !changed.exists() && source.is_file());
}

#[test]
fn private_rejects_missing_codec_and_blocks_unfinished_compound_parts() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source.mp4");
    fs::write(&source, b"source").unwrap();
    for codec in [None, Some(""), Some("bogus"), Some("hevc")] {
        let (_, path) = orphan_parts(root.path(), &source);
        let job = path.join("attempt/.kukkiri-ltx-old/restored.mp4.kukkiri-job");
        let mut data: serde_json::Value =
            serde_json::from_slice(&fs::read(job.join("job.json")).unwrap()).unwrap();
        let config = data["identity"]["config"].as_object_mut().unwrap();
        config.remove("codec");
        if let Some(c) = codec {
            config.insert("codec".into(), serde_json::json!(c));
        }
        fs::write(job.join("job.json"), data.to_string()).unwrap();
        fs::write(job.join("part000.json"), b"{}").unwrap();
        for i in 0..2 {
            fs::remove_file(job.join(format!("part{i:03}.hevc"))).unwrap();
        }
        let manager = PrivateWorkspaces::new(root.path().join("data/private")).unwrap();
        assert_eq!(manager.cleanup_orphans().unwrap(), 1);
        assert!(!path.exists());
    }
    let (id, path) = orphan_parts(root.path(), &source);
    let stat = source.metadata().unwrap();
    fs::write(path.join("recovery-meta.json"),serde_json::json!({
            "original_source_media":source,"size":stat.len(),"has_audio":false,
            "mtime_ns":stat.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64,
            "expected_stage_count":2,"completed_stage_count":0,"final_codec":"h264",
            "stage_order":["mosaic_restoration","upscaling"]
        }).to_string()).unwrap();
    let runtime = test_runtime(root.path());
    let list = runtime.list_recoverable_private_sessions().unwrap();
    assert_eq!(list.len(), 1);
    assert!(!list[0].can_resume);
    assert!(runtime
        .resume_private_recovery_session(&id, None, None, |_| {})
        .unwrap_err()
        .contains("incomplete"));
    assert!(path.is_dir());
}

#[test]
fn private_startup_uses_managed_tools_despite_broken_path_ffprobe() {
    const CHILD: &str = "HINOMO_MANAGED_RECOVERY_TEST_ROOT";
    if let Some(root) = env::var_os(CHILD) {
        let root = PathBuf::from(root);
        let source = root.join("source.mp4");
        assert!(matches!(
            MediaTools::new("ffmpeg", "ffprobe").probe(&source),
            Err(hinomo_media::MediaError::MissingVideo)
        ));
        // Search only the broken fixture PATH, without Finder's valid Homebrew fallback.
        let path = env::var_os("PATH").unwrap();
        let (tools, origin, _) =
            MediaTools::discover_in(env::split_paths(&path), None, Some(&root.join("data")))
                .unwrap();
        assert_eq!(origin, hinomo_media::MediaToolsSource::Managed);
        let runtime = test_runtime(&root);
        let sessions = runtime.list_recoverable_private_sessions().unwrap();
        assert_eq!(sessions.len(), 1);
        assert!(!sessions[0].can_resume);
        drop(runtime);
        let runtime = AppRuntime::new_with_services(
            root.join("data"),
            test_engines_dir(),
            Arc::new(ReadyGpu),
            Arc::new(StubUv),
            tools,
            None,
            Arc::new(MemorySecretStore::default()),
            Arc::new(DisabledTranslationTransport),
        )
        .unwrap();
        let sessions = runtime.list_recoverable_private_sessions().unwrap();
        assert_eq!(sessions.len(), 1);
        assert!(sessions[0].can_resume);
        assert_eq!(sessions[0].kind, "kukkiri_restored");
        return;
    }
    let (root, _) = private_recovery_fixture();
    compile_test_ffprobe(
        root.path(),
        r##"fn main() { println!(r#"{{"streams":[]}}"#); }"##,
    );
    run_recovery_child(
        root.path(),
        CHILD,
        "private_startup_uses_managed_tools_despite_broken_path_ffprobe",
        root.path().as_os_str(),
    );
}

#[test]
fn private_startup_preserves_video_when_path_probes_disagree() {
    const CHILD: &str = "HINOMO_CONFLICTING_RECOVERY_TEST_ROOT";
    if let Some(root) = env::var_os(CHILD) {
        let root = PathBuf::from(root);
        let data = root.join("data");
        let (tools, origin) = MediaTools::discover(None, Some(&data)).unwrap();
        assert_eq!(origin, hinomo_media::MediaToolsSource::SystemPath);
        assert_eq!(tools.bin_dir(), Some(root.join("pair").as_path()));
        let source = root.join("source.mp4");
        assert!(MediaTools::new("ffmpeg", "ffprobe").probe(&source).is_ok());
        assert!(matches!(
            tools.probe(&source),
            Err(hinomo_media::MediaError::MissingVideo)
        ));
        let runtime = AppRuntime::new(
            data,
            test_engines_dir(),
            Arc::new(ReadyGpu),
            Arc::new(StubUv),
            tools,
            None,
        )
        .unwrap();
        let sessions = runtime.list_recoverable_private_sessions().unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].kind, "kukkiri_parts");
        assert!(!sessions[0].can_resume);
        assert!(runtime
            .resume_private_recovery_session(&sessions[0].session_id, None, None, |_| {})
            .unwrap_err()
            .contains("FFprobe"));
        return;
    }
    let (root, session) = private_recovery_fixture();
    let restored = session.join("restored.mp4");
    let job = session.join("restored.mp4.kukkiri-job");
    fs::create_dir(&job).unwrap();
    let part = job.join("part000.h264");
    assert!(hinomo_core::background_command("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(&restored)
        .args(["-an", "-c:v", "copy", "-f", "h264"])
        .arg(&part)
        .status()
        .unwrap()
        .success());
    fs::write(
        job.join("job.json"),
        serde_json::json!({
            "identity":{"source":root.path().join("source.mp4"),
                "config":{"version":"ltx-v1.2","sensitivity":"high","codec":"h264"}},
            "parts":[[0,24]]
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        job.join("part000.json"),
        serde_json::json!({
            "output_bytes":part.metadata().unwrap().len()
        })
        .to_string(),
    )
    .unwrap();
    let first = root.path().join("first");
    let pair = root.path().join("pair");
    fs::create_dir(&first).unwrap();
    fs::create_dir(&pair).unwrap();
    let bin = root.path().join("data/tools/ffmpeg/bin");
    let (tools, _) = MediaTools::discover(None, None).unwrap();
    for (tool, dir) in [(tools.ffprobe_path(), &first), (tools.ffmpeg_path(), &pair)] {
        let name = tool.file_name().unwrap();
        let source = bin.join(name);
        let target = dir.join(name);
        if fs::hard_link(&source, &target).is_err() {
            fs::copy(source, target).unwrap();
        }
    }
    compile_test_ffprobe(
        &pair,
        r##"fn main() {
            if std::env::args().nth(1).as_deref() == Some("-version") {
                println!("ffprobe version 7.0");
            } else {
                println!(r#"{{"streams":[]}}"#);
            }
        }"##,
    );
    let path = env::join_paths([first, pair]).unwrap();
    run_recovery_child(
        root.path(),
        CHILD,
        "private_startup_preserves_video_when_path_probes_disagree",
        &path,
    );
    assert!(restored.is_file() && part.is_file());
}

fn private_recovery_fixture() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source.mp4");
    make_test_video(&source, 1);
    let stat = source.metadata().unwrap();
    let (_, session) = orphan(root.path());
    fs::write(session.join("recovery-meta.json"), serde_json::json!({
            "original_source_media":source, "size":stat.len(), "has_audio":true,
            "mtime_ns":stat.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64
        }).to_string()).unwrap();
    let restored = session.join("restored.mp4");
    fs::copy(&source, &restored).unwrap();
    let (tools, _) = MediaTools::discover(None, None).unwrap();
    let bin = root.path().join("data/tools/ffmpeg/bin");
    fs::create_dir_all(&bin).unwrap();
    for tool in [tools.ffmpeg_path(), tools.ffprobe_path()] {
        let target = bin.join(tool.file_name().unwrap());
        let original = tool.canonicalize().unwrap();
        if fs::hard_link(&original, &target).is_err() {
            fs::copy(original, target).unwrap();
        }
    }
    (root, session)
}

fn compile_test_ffprobe(dir: &Path, program: &str) {
    let stub = dir.join("ffprobe.rs");
    fs::write(&stub, program).unwrap();
    let result = hinomo_core::background_command("rustc")
        .arg(stub)
        .arg("--out-dir")
        .arg(dir)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

fn run_recovery_child(root: &Path, key: &str, test: &str, path: &std::ffi::OsStr) {
    let child = hinomo_core::background_command(env::current_exe().unwrap())
        .args(["--exact", &format!("runtime::tests::{test}")])
        .env(key, root)
        .env("PATH", path)
        .env_remove("HINOMO_FFMPEG_DIR")
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
    assert!(String::from_utf8_lossy(&child.stdout).contains("1 passed"));
}

#[test]
fn private_startup_without_ffprobe_preserves_merged_video() {
    const CHILD: &str = "HINOMO_PRIVATE_FFPROBE_TEST_ROOT";
    if let Some(root) = env::var_os(CHILD) {
        let root = PathBuf::from(root);
        let manager = PrivateWorkspaces::new(root.join("data/private")).unwrap();
        assert_eq!(manager.cleanup_orphans().unwrap(), 1);
        let runtime = test_runtime(&root);
        let list = runtime.list_recoverable_private_sessions().unwrap();
        assert_eq!(list.len(), 1);
        assert!(!list[0].can_resume);
        assert!(runtime
            .resume_private_recovery_session(&list[0].session_id, None, None, |_| {})
            .unwrap_err()
            .contains("FFprobe"));
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source.mp4");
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
    let stat = source.metadata().unwrap();
    let (_, path) = orphan(root.path());
    let (_, empty) = orphan(root.path());
    for session in [&path, &empty] {
        fs::write(session.join("recovery-meta.json"),serde_json::json!({
                "original_source_media":source,"size":stat.len(),"has_audio":false,
                "mtime_ns":stat.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64
            }).to_string()).unwrap();
    }
    fs::copy(&source, path.join("restored.mp4")).unwrap();
    fs::write(empty.join("restored.mp4"), []).unwrap();
    let child = hinomo_core::background_command(env::current_exe().unwrap())
        .args([
            "--exact",
            "runtime::tests::private_startup_without_ffprobe_preserves_merged_video",
        ])
        .env(CHILD, root.path())
        .env("PATH", root.path())
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
    assert!(!empty.exists() && path.join("restored.mp4").is_file());
}

#[test]
fn private_recovery_is_anonymous_owned_exclusive_and_discardable() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("sensitive-name.mp4");
    let (id, path) = orphan_parts(root.path(), &source);
    fs::write(&source, b"source").unwrap();
    let (_, legacy) = orphan_parts(root.path(), &root.path().join("gone.mp4"));
    let (other, media) = orphan(root.path());
    fs::write(media.join("intermediate.mkv"), b"media").unwrap();
    let (_, empty) = orphan(root.path());
    fs::write(empty.join("empty.lock"), []).unwrap();
    fs::write(empty.join("dummy.txt"), b"dummy").unwrap();
    let runtime = test_runtime(root.path());
    assert!(!empty.exists() && !legacy.exists() && !media.exists());
    let sessions = runtime.list_recoverable_private_sessions().unwrap();
    assert_eq!(sessions.len(), 1);
    let json = serde_json::to_string(&sessions).unwrap();
    assert!(!json.contains("sensitive-name") && !json.contains("attempt"));
    let parts = sessions.iter().find(|s| s.session_id == id).unwrap();
    assert_eq!(parts.kind, "kukkiri_parts");
    assert_eq!((parts.completed_parts, parts.total_parts), (2, 3));
    assert!(parts.total_bytes > 8 && parts.updated_epoch_s > 0 && parts.can_resume);
    assert!(runtime
        .resume_private_recovery_session(&other, None, None, |_| {})
        .is_err());
    for invalid in [
        "..",
        ".",
        "a/b",
        r"a\b",
        &format!("../{id}"),
        &format!(r"{id}\.."),
    ] {
        assert!(runtime.discard_private_recovery_session(invalid).is_err());
        assert!(runtime
            .resume_private_recovery_session(invalid, None, None, |_| {})
            .is_err());
    }
    assert!(runtime
        .list_recoverable_private_sessions()
        .unwrap()
        .iter()
        .any(|s| s.session_id == id && s.can_resume));
    let lease = runtime.acquire_recovery(&id).unwrap().unwrap();
    assert!(runtime.discard_private_recovery_session(&id).is_err());
    assert_eq!(
        runtime.list_recoverable_private_sessions().unwrap().len(),
        0
    );
    drop(lease);
    assert!(runtime.discard_private_recovery_session(&id).unwrap());
    assert!(!runtime.discard_private_recovery_session(&id).unwrap());
    assert!(!runtime.discard_private_recovery_session(&other).unwrap());
    assert!(!path.exists() && !media.exists() && source.is_file());
}

#[tokio::test]
async fn private_new_job_keeps_original_metadata_on_encoder_failure() {
    let root = tempfile::tempdir().unwrap();
    let (runtime, id, dir) = failed_private_encode(&root, false).await;
    assert!(runtime.discard_private_recovery_session(&id).unwrap());
    assert!(!dir.exists() && root.path().join("media/first-original.mkv").is_file());
}

#[cfg(windows)]
#[tokio::test]
async fn private_compound_retry_preserves_contract_and_uses_original_folder() {
    let root = tempfile::tempdir().unwrap();
    let (runtime, id, dir) = failed_private_encode(&root, true).await;
    drop(runtime);
    let meta: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("recovery-meta.json")).unwrap()).unwrap();
    assert_eq!(meta["final_codec"], "h264");
    assert_eq!(meta["expected_stage_count"], 3);
    assert_eq!(meta["completed_stage_count"], 3);
    assert!(meta["final_video_artifact"]
        .as_str()
        .unwrap()
        .ends_with("upscale-tspan.mkv"));
    let tracks = dir.join(meta["completed_subtitles"].as_str().unwrap());
    assert!(tracks.is_file());
    let mut runtime = test_runtime(root.path());
    runtime.engine_command_overrides.clear();
    let old = root.path().join("Synthetic-A");
    let shim = root.path().join("encode.py");
    fs::write(
        &shim,
        r#"
import sys, subprocess
args = sys.argv[1:]
assert float(args[args.index("-ss")+1]) == 0.5 and float(args[args.index("-t")+1]) == 1
args[args.index("h264_nvenc")] = "libx264"
sys.exit(subprocess.call(["ffmpeg", *args]))
"#,
    )
    .unwrap();
    let encode = root.path().join("encode.cmd");
    fs::write(
        &encode,
        format!(
            "@echo off\r\n\"{}\" \"{}\" %*\r\n",
            python_for_tests().display(),
            shim.display()
        ),
    )
    .unwrap();
    runtime.set_media_tools(MediaTools::new(encode, "ffprobe"));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let summary = runtime
        .resume_private_recovery_session(
            &id,
            Some(old.to_string_lossy().into_owned()),
            Some(true),
            move |event| {
                tx.send(event).unwrap();
            },
        )
        .unwrap();
    assert_eq!(summary.codec, Some(NvencCodec::H264));
    assert_eq!(
        summary.stage_order,
        [Stage::MosaicRestoration, Stage::Upscaling]
    );
    assert!(summary.output_directory.as_os_str().is_empty());
    let event = loop {
        let event = tokio::time::timeout(Duration::from_secs(20), rx.recv())
            .await
            .unwrap()
            .unwrap();
        if event.state != "running" {
            break event;
        }
    };
    assert_eq!(event.state, "completed", "{:?}", event.failure);
    assert_eq!(event.outputs.len(), 2);
    assert!(event
        .outputs
        .iter()
        .all(|a| a.path.components().count() == 1));
    let output = |ext: &str| {
        root.path().join("media").join(
            &event
                .outputs
                .iter()
                .find(|a| a.path.extension().is_some_and(|e| e == ext))
                .unwrap()
                .path,
        )
    };
    let info = MediaTools::default().probe(&output("mp4")).unwrap();
    assert_eq!((info.width, info.height), (320, 240));
    assert_eq!(info.video_codec, "h264");
    assert_eq!(info.audio_codecs, ["aac"]);
    assert_eq!(info.subtitle_codecs, ["mov_text"]);
    assert!(fs::read_to_string(output("srt")).unwrap().contains("-->"));
    assert!(
        !old.exists() && !dir.exists() && root.path().join("media/first-original.mkv").is_file()
    );
    assert!(runtime.sqlite.list_jobs().unwrap().is_empty());
}

async fn failed_private_encode(
    root: &tempfile::TempDir,
    compound: bool,
) -> (AppRuntime, String, PathBuf) {
    fs::create_dir(root.path().join("media")).unwrap();
    let source = root.path().join("media/first-original.mkv");
    assert!(hinomo_core::background_command("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x120:rate=24:duration=2",
            "-f",
            "lavfi",
            "-i",
            "sine=duration=2",
            "-c:a",
            "aac",
            "-c:v",
            "ffv1"
        ])
        .arg(&source)
        .status()
        .unwrap()
        .success());
    let mut runtime = test_runtime(root.path());
    runtime.set_media_tools(MediaTools::new(
        root.path().join("missing-encoder"),
        "ffprobe",
    ));
    let script = r#"
import sys, shutil, subprocess
from pathlib import Path
sys.path.insert(0, sys.argv[1])
import hinomo_ipc
session = hinomo_ipc.EngineSession()
spec = session.receive_run()
session.emit('ready')
out = Path(spec['output_path'])
work = out.parent / ".kukkiri-ltx-job"
work.mkdir()
assert (out.parent.parent / "recovery-meta.json").is_file()
subprocess.run(["ffmpeg","-v","error","-i",spec["source_media"],"-an","-c:v","libx264",str(work/"restored.mp4")],check=True)
subprocess.run(["ffmpeg","-v","error","-ss","0.5","-t","1","-i",spec["source_media"],"-an","-c:v","ffv1",str(out)], check=True)
session.result(str(out))
"#;
    runtime.engine_command_overrides.insert(
        MOSAIC_KUKKIRI_LTX_ENGINE_ID.into(),
        EngineCommand {
            env: Default::default(),
            program: python_for_tests(),
            args: vec![
                "-c".into(),
                script.into(),
                test_engines_dir().join("sdk").into_os_string(),
            ],
        },
    );
    let mut input = serde_json::json!({
        "source_path":source, "output_directory":root.path().join("out"),
        "clip_range":{"start_ms":500,"end_ms":1500},
        "private_mode":true, "stages":[{"stage":"mosaic_restoration","engine_id":MOSAIC_KUKKIRI_LTX_ENGINE_ID}]
    });
    if compound {
        runtime.engine_command_overrides.insert(
            STT_KOTOBA_WHISPER_ENGINE_ID.into(),
            EngineCommand {
                env: Default::default(),
                program: python_for_tests(),
                args: vec![test_engines_dir()
                    .join("stt-kotoba-whisper/entrypoint.py")
                    .into_os_string()],
            },
        );
        input["codec"] = serde_json::json!("h264");
        input["stages"].as_array_mut().unwrap().push(serde_json::json!({
                "stage":"upscaling", "engine_id":UPSCALE_TSPAN_ENGINE_ID, "scale":2,"dry_run_upscale":true
            }));
        input["subtitle"] = serde_json::json!({"stt_engine_id":STT_KOTOBA_WHISPER_ENGINE_ID,
                "dry_run_stt":true, "write_srt":true,"soft_mux":true, "local_only":true});
    }
    let input = serde_json::from_value(input).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    runtime
        .submit_job(input, move |event| {
            tx.send(event).unwrap();
        })
        .unwrap();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(20), rx.recv())
            .await
            .unwrap()
            .unwrap();
        if event.state != "running" {
            assert_eq!(event.state, "failed");
            break;
        }
    }
    let sessions = runtime.list_recoverable_private_sessions().unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].kind, "kukkiri_restored");
    assert!(!serde_json::to_string(&sessions)
        .unwrap()
        .contains("first-original"));
    let dir = root
        .path()
        .join("data/private")
        .join(&sessions[0].session_id);
    let meta: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("recovery-meta.json")).unwrap()).unwrap();
    assert_eq!(meta["has_audio"], true);
    assert_eq!(
        Path::new(meta["original_source_media"].as_str().unwrap()),
        source.canonicalize().unwrap()
    );
    assert!(runtime.sqlite.list_jobs().unwrap().is_empty());
    (runtime, sessions[0].session_id.clone(), dir)
}

#[cfg(windows)]
#[tokio::test]
async fn private_resume_forwards_checkpoint_and_cleans_after_publication() {
    verify_private_audio_recovery(false).await;
}

#[cfg(windows)]
#[tokio::test]
async fn private_missing_audio_retains_restored_video_for_encode_only_retry() {
    verify_private_audio_recovery(true).await;
}

#[cfg(windows)]
async fn verify_private_audio_recovery(drop_audio: bool) {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("private-original.mkv");
    assert!(hinomo_core::background_command("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x120:rate=24:duration=2",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=2",
            "-c:a",
            "aac",
            "-c:v",
            "ffv1"
        ])
        .arg(&source)
        .status()
        .unwrap()
        .success());
    let (id, path) = orphan_parts(root.path(), &source);
    let dir = path.join("attempt/.kukkiri-ltx-old");
    let prepared = dir.join("nvdec_input.mp4");
    assert!(hinomo_core::background_command("ffmpeg")
        .args(["-v", "error", "-ss", "0.5", "-i"])
        .arg(&source)
        .args(["-t", "1", "-an", "-c:v", "libx264"])
        .arg(&prepared)
        .status()
        .unwrap()
        .success());
    assert!(MediaTools::default()
        .probe(&prepared)
        .unwrap()
        .audio_codecs
        .is_empty());
    let job = dir.join("restored.mp4.kukkiri-job/job.json");
    let mut identity: serde_json::Value = serde_json::from_slice(&fs::read(&job).unwrap()).unwrap();
    identity["identity"]["source"] = serde_json::json!(prepared);
    fs::write(job, identity.to_string()).unwrap();
    let stat = source.metadata().unwrap();
    let meta = dir.join("recovery-meta.json");
    fs::write(&meta, serde_json::json!({
            "original_source_media":source, "size":stat.len(),
            "mtime_ns":stat.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64,
            "clip_range":{"start_ms":500,"end_ms":1500}, "has_audio":true
        }).to_string()).unwrap();
    let mut runtime = test_runtime(root.path());
    let script = r#"
import sys, shutil
from pathlib import Path
sys.path.insert(0, sys.argv[1])
import hinomo_ipc
session = hinomo_ipc.EngineSession()
spec = session.receive_run()
session.emit('ready')
params = spec['params']
assert spec['private_mode'] and params['sensitivity'] == 'high'
job = Path(params['resume_job_dir'])
assert (job / 'part001.hevc').read_bytes() == b'data'
assert Path(spec['source_media']).name == 'private-original.mkv'
assert spec['clip_range'] == {'start_ms':500,'end_ms':1500}
import subprocess
restored = job.parent / "restored.mp4"
shutil.copyfile(job.parent / "nvdec_input.mp4", restored)
shutil.rmtree(job)
subprocess.run(["ffmpeg","-v","error","-i",str(restored),"-c:v","ffv1",spec["output_path"]],check=True)
session.result(spec['output_path'])
"#;
    runtime.engine_command_overrides.insert(
        MOSAIC_KUKKIRI_LTX_ENGINE_ID.into(),
        EngineCommand {
            env: Default::default(),
            program: python_for_tests(),
            args: vec![
                "-c".into(),
                script.into(),
                test_engines_dir().join("sdk").into_os_string(),
            ],
        },
    );
    let encode = root.path().join("encode.cmd");
    let shim = root.path().join("encode.py");
    fs::write(
        &shim,
        r#"
import sys, subprocess
from pathlib import Path
args = sys.argv[1:]
assert Path(args[args.index("-ss")+5]).name == "private-original.mkv", args
assert float(args[args.index("-ss")+1]) == 0.5 and float(args[args.index("-t")+1]) == 1
args[args.index("hevc_nvenc")] = "libx265"
args[-1:-1] = ["-x265-params","pools=1:frame-threads=1:log-level=error"]
if Path(__file__).with_suffix(".drop").exists():
    args.insert(-1, "-an")
sys.exit(subprocess.call(["ffmpeg", *args]))
"#,
    )
    .unwrap();
    fs::write(
        &encode,
        format!(
            "@echo off\r\n\"{}\" \"{}\" %*\r\n",
            python_for_tests().display(),
            shim.display()
        ),
    )
    .unwrap();
    runtime.set_media_tools(MediaTools::new(&encode, "ffprobe"));
    if drop_audio {
        fs::write(shim.with_extension("drop"), []).unwrap();
        let failed = run_private_recovery(&runtime, &id).await;
        assert_eq!(failed.state, "failed");
        assert!(failed.outputs.is_empty());
        assert!(meta.is_file() && dir.join("restored.mp4").is_file());
        assert!(!dir.join("restored.mp4.kukkiri-job").exists());
        drop(runtime);
        runtime = test_runtime(root.path());
        runtime.set_media_tools(MediaTools::new(&encode, "ffprobe"));
        let list = runtime.list_recoverable_private_sessions().unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].can_resume && list[0].kind == "kukkiri_restored");
        fs::remove_file(shim.with_extension("drop")).unwrap();
    }
    let event = run_private_recovery(&runtime, &id).await;
    assert_eq!(event.state, "completed", "{:?}", event.failure);
    let output = &event.outputs[0].path;
    assert_eq!(output.extension().unwrap(), "mp4");
    let info = MediaTools::default().probe(output).unwrap();
    assert_eq!(info.audio_codecs, ["aac"]);
    assert!((info.duration_seconds - 1.0).abs() < 0.15);
    assert!(runtime.sqlite.list_jobs().unwrap().is_empty());
    assert!(!path.exists() && source.is_file());
}

#[cfg(windows)]
async fn run_private_recovery(runtime: &AppRuntime, id: &str) -> JobProgressEvent {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let summary = runtime
        .resume_private_recovery_session(id, None, None, move |event| {
            tx.send(event).unwrap();
        })
        .unwrap();
    assert!(summary.private_mode && summary.source_media == "[private]");
    assert_eq!(summary.output_directory, runtime.data_dir.join("outputs"));
    assert!(!serde_json::to_string(&summary)
        .unwrap()
        .contains("private-original"));
    loop {
        let event = tokio::time::timeout(Duration::from_secs(20), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(!serde_json::to_string(&event)
            .unwrap()
            .contains("private-original"));
        if event.state != "running" {
            return event;
        }
    }
}

#[test]
fn private_approval_is_origin_bound_and_consumed_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut runtime = test_runtime(dir.path());
    runtime.engine_command_overrides.insert(
        STT_KOTOBA_WHISPER_ENGINE_ID.into(),
        EngineCommand {
            env: Default::default(),
            program: "python".into(),
            args: vec![],
        },
    );
    runtime
        .save_translation_profile(SaveTranslationProfileInput {
            id: Some("remote".into()),
            name: "fixture".into(),
            base_url: "https://B.invalid:443/v1".into(),
            model: "fixture".into(),
            is_local: false,
            api_key: None,
            clear_api_key: false,
        })
        .unwrap();
    let mut input: SubtitleJobInput = serde_json::from_value(serde_json::json!({
        "stt_engine_id": STT_KOTOBA_WHISPER_ENGINE_ID, "remote_profile_id":"remote",
        "approve_private_remote":true, "private_remote_approval_id":Uuid::new_v4().to_string()
    }))
    .unwrap();
    for origin in [
        None,
        Some("https://a.invalid"),
        Some("https://b.invalid:444"),
    ] {
        input.approved_private_remote_origin = origin.map(str::to_owned);
        assert!(
            matches!(runtime.build_subtitle_job_spec("one",true,&input),Err(e) if e.contains("origin"))
        );
    }
    input.approved_private_remote_origin = Some("https://b.invalid".into());
    let first = runtime
        .build_subtitle_job_spec("one", true, &input)
        .unwrap();
    assert!(first.translation.unwrap().approval.is_some());
    assert!(
        matches!(runtime.build_subtitle_job_spec("two",true,&input),Err(e) if e.contains("consumed"))
    );
    input.approve_private_remote = false;
    assert!(runtime
        .build_subtitle_job_spec("two", true, &input)
        .unwrap()
        .translation
        .unwrap()
        .approval
        .is_none());
}

#[test]
fn power_checks_current_queue_success_and_global_activity() {
    let job = |id: &str, state: &str| JobSummary {
        id: id.into(),
        state: state.into(),
        source_media: String::new(),
        output_directory: PathBuf::new(),
        phase: String::new(),
        completed: 1,
        total: 1,
        message: None,
        outputs: vec![],
        untranslated_count: 0,
        private_mode: false,
        codec: None,
        failure: None,
        stage_order: vec![],
        completed_stages: vec![],
        resumable: false,
        run_generation: 1,
    };
    let ids = ["current".to_owned()];
    let mut jobs = [job("old", "failed"), job("current", "completed")];
    assert!(!queue_blocks_power(&jobs, &ids, true));
    for state in ["failed", "cancelled", "interrupted"] {
        jobs[1].state = state.into();
        assert!(queue_blocks_power(&jobs, &ids, true));
        assert!(!queue_blocks_power(&jobs, &ids, false));
    }
    jobs[0].state = "running".into();
    assert!(queue_blocks_power(&jobs, &ids, false));
}

#[tokio::test]
async fn countdown_delivery_failure_releases_reservation_without_executing() {
    use hinomo_runtime::power::RecordingPowerExecutor;
    let dir = tempfile::tempdir().unwrap();
    let runtime = Arc::new(test_runtime(dir.path()));
    let recorder = Arc::new(RecordingPowerExecutor::default());
    let request = |grace_seconds| SchedulePowerActionInput {
        action: PowerAction::Sleep,
        grace_seconds,
        only_if_all_succeeded: false,
        tracked_job_ids: vec![],
    };
    let result = runtime.schedule_with_executor(
        request(0),
        |_| Err("listener unavailable".into()),
        recorder.clone(),
    );
    assert!(matches!(result, Err(e) if e == "listener unavailable"));
    assert!(matches!(*runtime.lock_power().unwrap(), PowerState::Idle));
    assert!(recorder.0.lock().unwrap().is_empty());

    for grace in [60, 1] {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let scheduled = runtime
            .schedule_with_executor(
                request(grace),
                move |event| {
                    if event.status == "countdown" && event.remaining_seconds < grace {
                        return Err("delivery failed".into());
                    }
                    tx.send(event).map_err(|e| e.to_string())
                },
                recorder.clone(),
            )
            .unwrap();
        assert!(scheduled.scheduled);
        assert_eq!(rx.recv().await.unwrap().remaining_seconds, grace);
        let terminal = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(terminal.status, "skipped");
        assert_eq!(terminal.message.as_deref(), Some("delivery failed"));
        assert!(matches!(*runtime.lock_power().unwrap(), PowerState::Idle));
        assert!(recorder.0.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn power_guard_and_countdown_events() {
    use hinomo_runtime::power::RecordingPowerExecutor;
    let dir = tempfile::tempdir().unwrap();
    let runtime = Arc::new(test_runtime(dir.path()));
    let recorder = Arc::new(RecordingPowerExecutor::default());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let schedule = |seconds, action| {
        let tx = tx.clone();
        runtime
            .schedule_with_executor(
                SchedulePowerActionInput {
                    action,
                    grace_seconds: seconds,
                    only_if_all_succeeded: false,
                    tracked_job_ids: vec![],
                },
                move |event| tx.send(event.status).map_err(|e| e.to_string()),
                recorder.clone(),
            )
            .unwrap()
    };
    let defaults: SchedulePowerActionInput = serde_json::from_str(r#"{"action":"sleep"}"#).unwrap();
    assert!(defaults.only_if_all_succeeded);
    assert_eq!(defaults.grace_seconds, 60);
    let mut installing = false;
    let result = runtime
        .install_engine(WATERMARK_LAMA_ENGINE_ID.to_owned(), true, |_| {
            installing = true;
            assert!(!schedule(0, PowerAction::Sleep).scheduled);
        })
        .await;
    assert!(installing && result.is_err());
    assert_eq!(rx.recv().await.unwrap(), "skipped");
    assert!(recorder.0.lock().unwrap().is_empty());
    assert!(!schedule(0, PowerAction::None).scheduled);
    assert_eq!(rx.recv().await.unwrap(), "skipped");
    assert!(schedule(60, PowerAction::Shutdown).scheduled);
    assert_eq!(rx.recv().await.unwrap(), "countdown");
    assert!(runtime.cancel_power_action().unwrap());
    assert_eq!(rx.recv().await.unwrap(), "cancelled");
    assert!(!runtime.cancel_power_action().unwrap());
    assert!(schedule(0, PowerAction::Sleep).scheduled);
    assert_eq!(rx.recv().await.unwrap(), "countdown");
    assert_eq!(rx.recv().await.unwrap(), "executed");
    assert!(schedule(60, PowerAction::Shutdown).scheduled);
    assert_eq!(rx.recv().await.unwrap(), "countdown");
    drop(runtime.reserve_job_start().unwrap());
    assert_eq!(rx.recv().await.unwrap(), "cancelled");
    assert_eq!(*recorder.0.lock().unwrap(), [PowerAction::Sleep]);

    struct FailingPower;
    #[async_trait]
    impl PowerExecutor for FailingPower {
        async fn execute(&self, _: PowerAction) -> std::io::Result<()> {
            Err(std::io::Error::other("test failure"))
        }
    }
    runtime
        .schedule_with_executor(
            SchedulePowerActionInput {
                grace_seconds: 0,
                only_if_all_succeeded: false,
                ..defaults
            },
            move |event| tx.send(event.status).map_err(|e| e.to_string()),
            Arc::new(FailingPower),
        )
        .unwrap();
    assert_eq!(rx.recv().await.unwrap(), "countdown");
    assert_eq!(rx.recv().await.unwrap(), "failed");
}

#[test]
fn apple_kukkiri_honors_download_opt_out_in_preview_and_jobs() {
    use hinomo_runtime::catalog::{ComputeBackend, EngineCatalog};
    let dir = tempfile::tempdir().unwrap();
    let mut runtime = test_runtime(dir.path());
    for id in [
        MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID,
        MOSAIC_KUKKIRI_LTX_ENGINE_ID,
    ] {
        runtime.engine_command_overrides.insert(
            id.into(),
            EngineCommand {
                env: Default::default(),
                program: "python".into(),
                args: vec![],
            },
        );
        for backend in [ComputeBackend::Cuda, ComputeBackend::AppleMps] {
            runtime.catalog = EngineCatalog::for_backend(backend).unwrap();
            for requested in [None, Some(true), Some(false)] {
                let mut stage = serde_json::json!({"stage":"mosaic_restoration","engine_id":id});
                if let Some(allowed) = requested {
                    stage["allow_download"] = allowed.into();
                }
                let input: SubmitJobInput = serde_json::from_value(serde_json::json!({
                    "source_path":"input.mp4","output_directory":"out","stages":[stage]
                }))
                .unwrap();
                let (_, preview) = runtime.video_specs(input.stages.clone(), None).unwrap();
                let (_, job) = runtime.build_stage_specs(&input).unwrap();
                assert_eq!(preview[0].params, job[0].params);
                let expected = (backend == ComputeBackend::AppleMps && requested == Some(false))
                    .then_some(serde_json::Value::Bool(false));
                assert_eq!(
                    job[0].params.get("allow_download"),
                    expected.as_ref(),
                    "{id}"
                );
            }
        }
        for invalid in [serde_json::Value::Null, serde_json::json!("false")] {
            assert!(
                serde_json::from_value::<VideoStageInput>(serde_json::json!({
                    "stage":"mosaic_restoration","engine_id":id,"allow_download":invalid
                }))
                .is_err()
            );
        }
    }
}

#[test]
fn propainter_new_requests_force_fp32_only_on_mps() {
    use hinomo_runtime::catalog::{ComputeBackend, EngineCatalog};

    let dir = tempfile::tempdir().unwrap();
    let mut runtime = test_runtime(dir.path());
    runtime.engine_command_overrides.insert(
        WATERMARK_PROPAINTERX_ENGINE_ID.into(),
        EngineCommand {
            env: Default::default(),
            program: "python".into(),
            args: vec![],
        },
    );
    for backend in [ComputeBackend::Cuda, ComputeBackend::AppleMps] {
        runtime.catalog = EngineCatalog::for_backend(backend).unwrap();
        for requested in [None, Some(true), Some(false)] {
            let mut stage = serde_json::json!({
                "stage": "watermark_removal", "engine_id": WATERMARK_PROPAINTERX_ENGINE_ID,
                "mask_regions": [[0.1, 0.1, 0.2, 0.2]]
            });
            if let Some(fp16) = requested {
                stage["fp16"] = fp16.into();
            }
            let input: SubmitJobInput = serde_json::from_value(serde_json::json!({
                "source_path": "input.mp4", "output_directory": "out", "stages": [stage]
            }))
            .unwrap();
            let (_, stages) = runtime.build_stage_specs(&input).unwrap();
            let expected = match backend {
                ComputeBackend::Cuda => requested.unwrap_or(true),
                ComputeBackend::AppleMps => false,
            };
            assert_eq!(stages[0].params["fp16"], expected);
        }
    }
}

#[test]
fn propainter_auto_requires_targets_or_manual_mask() {
    let dir = tempfile::tempdir().unwrap();
    let mut runtime = test_runtime(dir.path());
    runtime.engine_command_overrides.insert(
        WATERMARK_PROPAINTERX_ENGINE_ID.into(),
        EngineCommand {
            env: Default::default(),
            program: "python".into(),
            args: vec![],
        },
    );
    for backend in [None, Some("auto"), Some("florence2")] {
        let check = |manual: bool, texts: Vec<&str>, prompts: Vec<&str>| {
            let mut cfg =
                serde_json::json!({"enabled":true,"target_texts":texts,"prompts":prompts});
            if let Some(name) = backend {
                cfg["backend"] = name.into();
            }
            let masks = if manual {
                vec![[0.1, 0.1, 0.2, 0.2]]
            } else {
                vec![]
            };
            let stages = serde_json::from_value(serde_json::json!([{
                "stage":"watermark_removal","engine_id":"watermark-propainterx",
                "auto_detect":cfg,"mask_regions":masks
            }]))
            .unwrap();
            runtime.video_specs(stages, None)
        };
        for empty in [vec![], vec!["  "]] {
            assert!(
                matches!(check(false,empty.clone(),empty),Err(e) if e.contains("INVALID_INPUT"))
            );
        }
        assert!(check(true, vec![], vec![]).is_ok());
        assert!(check(false, vec!["logo"], vec![]).is_ok());
        assert!(check(false, vec![], vec!["logo"]).is_ok());
    }
}

#[test]
fn audit_major_ocr_requires_explicit_text_targets() {
    let dir = tempfile::tempdir().unwrap();
    let mut runtime = test_runtime(dir.path());
    runtime.engine_command_overrides.insert(
        WATERMARK_PROPAINTERX_ENGINE_ID.into(),
        EngineCommand {
            env: Default::default(),
            program: "python".into(),
            args: vec![],
        },
    );
    for targets in [
        serde_json::json!([]),
        serde_json::json!([" "]),
        serde_json::json!(["logo"]),
    ] {
        let stages = serde_json::from_value(serde_json::json!([{
            "stage":"watermark_removal","engine_id":"watermark-propainterx",
            "auto_detect":{"enabled":true,"backend":"ocr","prompts":["logo"],"target_texts":targets}
        }]))
        .unwrap();
        let result = runtime.video_specs(stages, None);
        if targets == serde_json::json!(["logo"]) {
            assert!(result.is_ok());
        } else {
            assert!(matches!(result,Err(e) if e.contains("target_texts")));
        }
    }
}

#[test]
fn audit_major_preview_and_job_share_tier_params() {
    let dir = tempfile::tempdir().unwrap();
    let mut runtime = test_runtime(dir.path());
    for (id, tier, expected) in [
        (
            WATERMARK_PROPAINTERX_ENGINE_ID,
            HardwareTier::Gb8,
            serde_json::json!({"neighbor_length":6,"subvideo_length":40,"crop_padding":32}),
        ),
        (
            WATERMARK_DIFFUERASER_ENGINE_ID,
            HardwareTier::Gb12,
            serde_json::json!({"chunk_frames":12,"max_img_size":840}),
        ),
        (
            UPSCALE_FLASHVSR_PLUS_ENGINE_ID,
            HardwareTier::Gb8,
            serde_json::json!({"tile_size":256,"tile_overlap":64}),
        ),
        (
            MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID,
            HardwareTier::Gb8,
            serde_json::json!({"model":"kiyo-v4","sensitivity":"high"}),
        ),
    ] {
        runtime.engine_command_overrides.insert(
            id.into(),
            EngineCommand {
                env: Default::default(),
                program: "python".into(),
                args: vec![],
            },
        );
        let stage = runtime.catalog.get(id).unwrap().stage;
        let input: SubmitJobInput = serde_json::from_value(serde_json::json!({
            "source_path":"input.mp4","output_directory":"out","hardware_tier":tier,
            "stages":[{"stage":stage,"engine_id":id,"mask_regions":[[0.1,0.1,0.2,0.2]]}]
        }))
        .unwrap();
        let (_, preview) = runtime
            .video_specs(input.stages.clone(), Some(tier))
            .unwrap();
        let (stage_order, stages) = runtime.build_stage_specs(&input).unwrap();
        let job = build_video_pipeline_job(VideoPipelineJobSpec {
            job_id: "fixture".into(),
            source_media: SourceMedia::new(input.source_path).unwrap(),
            clip_range: None,
            stage_order,
            stages,
            output_directory: input.output_directory,
            private_mode: PrivateMode(false),
            hardware_tier: Some(tier),
            priority: 0,
        })
        .unwrap();
        assert_eq!(preview[0].params, job.stages[0].params, "{id}");
        for (key, value) in expected.as_object().unwrap() {
            assert_eq!(&preview[0].params[key], value, "{id}: {key}");
        }
    }
}

#[test]
fn saved_models_apply_to_preview_and_job_without_changing_the_command() {
    let dir = tempfile::tempdir().unwrap();
    let mut runtime = test_runtime(dir.path());
    let saved = dir.path().join("weights");
    fs::create_dir(&saved).unwrap();
    for id in [
        WATERMARK_DIFFUERASER_ENGINE_ID,
        WATERMARK_PROPAINTERX_ENGINE_ID,
    ] {
        runtime.engine_command_overrides.insert(
            id.into(),
            EngineCommand {
                env: Default::default(),
                program: "python".into(),
                args: vec![],
            },
        );
        runtime
            .save_engine_paths(
                id,
                hinomo_runtime::installer::EnginePaths {
                    custom_model_dir: Some(saved.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
        for explicit in [None, Some(""), Some("stage-model")] {
            let input: SubmitJobInput = serde_json::from_value(serde_json::json!({
                "source_path":"input.mp4","output_directory":"out","stages":[{
                "stage":"watermark_removal","engine_id":id,"model_path":explicit,
                "allow_download":false,"mask_regions":[[0.1,0.1,0.2,0.2]]
                }]
            }))
            .unwrap();
            let (_, preview) = runtime.video_specs(input.stages.clone(), None).unwrap();
            let (_, job) = runtime.build_stage_specs(&input).unwrap();
            assert_eq!(preview[0].params, job[0].params);
            assert_eq!(
                job[0].params["model_path"],
                explicit
                    .filter(|p| !p.is_empty())
                    .unwrap_or(saved.to_str().unwrap())
            );
            assert_eq!(job[0].engine_command.program, PathBuf::from("python"));
            if id == WATERMARK_PROPAINTERX_ENGINE_ID {
                assert_eq!(job[0].params["allow_download"], false);
            }
        }
    }
}

#[test]
fn new_stage_params_and_checkpoint_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let mut runtime = test_runtime(dir.path());
    for id in [
        WATERMARK_PROPAINTERX_ENGINE_ID,
        UPSCALE_FLASHVSR_PLUS_ENGINE_ID,
    ] {
        runtime.engine_command_overrides.insert(
            id.into(),
            EngineCommand {
                env: Default::default(),
                program: "python".into(),
                args: vec![],
            },
        );
    }
    let input:SubmitJobInput=serde_json::from_value(serde_json::json!({
 "source_path":"input.mp4","output_directory":"out",
 "stages":[{"stage":"watermark_removal","engine_id":"watermark-propainterx","auto_detect":{"enabled":true,"prompts":["logo"]},"keep_zones":[[0.1,0.1,0.2,0.2]],"neighbor_length":8,"fp16":false},
 {"stage":"upscaling","engine_id":"upscale-flashvsr-plus","mode":"tiny","sparse_ratio":1.5,"color_fix":false}]
 })).unwrap();
    assert_eq!(input.checkpoint_mode, CheckpointMode::LosslessFfv1);
    let (_, stages) = runtime.build_stage_specs(&input).unwrap();
    assert_eq!(stages[0].params["neighbor_length"], 8);
    assert_eq!(stages[0].params["fp16"], false);
    assert_eq!(stages[0].params["auto_detect"]["enabled"], true);
    assert_eq!(stages[0].params["keep_zones"][0][0], 0.1);
    assert_eq!(stages[1].params["sparse_ratio"], 1.5);
    assert_eq!(stages[1].params["color_fix"], false);
    for overlap in [64, 128] {
        let mut job = input.clone();
        job.hardware_tier = Some(HardwareTier::Gb8);
        job.stages = serde_json::from_value(serde_json::json!([{
            "stage":"upscaling","engine_id":"upscale-flashvsr-plus","tile_overlap":overlap
        }]))
        .unwrap();
        let preview = runtime.video_specs(job.stages.clone(), job.hardware_tier);
        let actual = runtime.build_stage_specs(&job);
        if overlap == 128 {
            assert!(preview.is_err() && actual.is_err());
        } else {
            let params = &preview.unwrap().1[0].params;
            assert_eq!(params, &actual.unwrap().1[0].params);
            assert_eq!(params["tile_size"], 256);
            assert_eq!(params["tile_overlap"], 64);
        }
    }
    for invalid in [
        serde_json::json!({"stage":"upscaling","engine_id":"upscale-flashvsr-plus","tile_size":128,"tile_overlap":64}),
        serde_json::json!({"stage":"upscaling","engine_id":"upscale-flashvsr-plus","mode":"bad"}),
        serde_json::json!({"stage":"watermark_removal","engine_id":"watermark-propainterx","auto_detect":{"enabled":true,"prompts":["logo"]},"neighbor_length":1}),
        serde_json::json!({"stage":"watermark_removal","engine_id":"watermark-propainterx","auto_detect":true}),
    ] {
        let mut request = input.clone();
        request.stages = vec![serde_json::from_value(invalid).unwrap()];
        assert!(runtime.build_stage_specs(&request).is_err());
    }
}

#[tokio::test]
async fn preview_and_supervisor_use_updated_tools_without_path() {
    const CHILD: &str = "HINOMO_PREVIEW_TOOLS_TEST";
    if let Some(root) = env::var_os(CHILD) {
        let root = PathBuf::from(root);
        assert!(MediaTools::discover(None, None).is_none());
        let runtime = test_runtime(&root);
        let tools = MediaTools::new(
            env::var_os("HINOMO_TEST_FFMPEG").unwrap(),
            env::var_os("HINOMO_TEST_FFPROBE").unwrap(),
        );
        runtime.set_media_tools(tools);
        let input = serde_json::from_value(serde_json::json!({
                "source_path": root.join("clip.mp4"), "start_ms": 0, "end_ms": 1000,
                "frame_samples": 2,
                "stages": [
                    {"stage":"watermark_removal","mask_regions":[[0.1,0.1,0.2,0.2]],"dry_run_inpaint":true},
                    {"stage":"upscaling","scale":2,"dry_run_upscale":true}
                ]
            })).unwrap();
        let preview = runtime.run_preview_sample(input).await.unwrap();
        assert_eq!((preview.width, preview.height), (320, 240));
        assert_eq!(preview.frames.len(), 2);
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let (tools, _) = MediaTools::discover(None, None).unwrap();
    make_test_video(&root.path().join("clip.mp4"), 2);
    let child = hinomo_core::background_command(env::current_exe().unwrap())
        .args([
            "--exact",
            "runtime::tests::preview_and_supervisor_use_updated_tools_without_path",
        ])
        .env(CHILD, root.path())
        .env("PATH", root.path())
        .env("HINOMO_TEST_FFMPEG", tools.ffmpeg_path())
        .env("HINOMO_FFMPEG_DIR", root.path())
        .env("HINOMO_TEST_FFPROBE", tools.ffprobe_path())
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
    assert!(String::from_utf8_lossy(&child.stdout).contains("1 passed"));
}

#[tokio::test]
async fn cancel_during_first_preview_frame_stops_further_extractions() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = test_runtime(dir.path());
    let source = dir.path().join("clip.mp4");
    make_test_video(&source, 2);
    let original = fs::read(&source).unwrap();
    compile_test_ffprobe(
        dir.path(),
        r#"
use std::{env, fs, io::Write, process::Command, thread, time::Duration};
fn main() {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.iter().any(|s| s == "image2pipe") {
        let path = env::current_exe().unwrap().with_extension("calls");
        let first = !path.exists();
        fs::OpenOptions::new().append(true).create(true).open(path).unwrap().write_all(b"x").unwrap();
        if first { thread::sleep(Duration::from_secs(4)); }
    }
    std::process::exit(Command::new("ffmpeg").args(args).status().unwrap().code().unwrap_or(1));
}
"#,
    );
    let wrapper = dir.path().join(format!("slow{}", env::consts::EXE_SUFFIX));
    fs::rename(
        dir.path()
            .join(format!("ffprobe{}", env::consts::EXE_SUFFIX)),
        &wrapper,
    )
    .unwrap();
    runtime.set_media_tools(MediaTools::new(&wrapper, "ffprobe"));
    let input = serde_json::from_value(serde_json::json!({
        "source_path":source,"start_ms":0,"end_ms":1500,"frame_samples":5,
        "mask_regions":[[0.1,0.1,0.2,0.2]],"dry_run_inpaint":true
    }))
    .unwrap();
    let calls = wrapper.with_extension("calls");
    let preview = runtime.run_preview_sample(input);
    tokio::pin!(preview);
    tokio::select! {
        result = &mut preview => panic!("no frame extraction: {result:?}"),
        _ = async { while !calls.exists() { tokio::time::sleep(Duration::from_millis(10)).await; } } => {},
        _ = tokio::time::sleep(Duration::from_secs(20)) => panic!("frame extraction timed out"),
    }
    runtime.cancel_preview_sample().unwrap();
    let started = std::time::Instant::now();
    assert!(preview.await.unwrap_err().contains("cancelled"));
    assert_eq!(fs::read(calls).unwrap(), b"x");
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(runtime.list_active_operations().is_empty());
    assert!(!fs::read_dir(dir.path().join("data/private"))
        .unwrap()
        .any(|e| e.unwrap().path().is_dir()));
    assert_eq!(fs::read(source).unwrap(), original);
}

#[tokio::test]
async fn preview_and_job_use_the_same_requested_upscale_output() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let mut runtime = test_runtime(dir.path());
    let source = dir.path().join("source.mp4");
    make_test_video(&source, 2);
    let tier = HardwareTier::Gb16;
    for (id, output, expected) in [
        (UPSCALE_TSPAN_ENGINE_ID, json!({"scale":1.5}), (240, 180)),
        (UPSCALE_SEEDVR2_3B_ENGINE_ID, json!({"scale":3}), (480, 360)),
        (
            UPSCALE_SEEDVR2_7B_ENGINE_ID,
            json!({"output_size":{"width":256,"height":192}}),
            (256, 192),
        ),
        (
            UPSCALE_FLASHVSR_PLUS_ENGINE_ID,
            json!({"output_size":{"width":384,"height":288}}),
            (384, 288),
        ),
    ] {
        runtime.engine_command_overrides.insert(
            id.into(),
            EngineCommand {
                env: Default::default(),
                program: python_for_tests(),
                args: vec![test_engines_dir()
                    .join(id)
                    .join("entrypoint.py")
                    .into_os_string()],
            },
        );
        let mut stage = json!({"stage":"upscaling", "engine_id":id, "dry_run_upscale":true});
        stage
            .as_object_mut()
            .unwrap()
            .extend(output.as_object().unwrap().clone());
        let input = serde_json::from_value(json!({
            "source_path":source, "output_directory":"out", "hardware_tier":tier, "stages":[stage]
        }))
        .unwrap();
        let (_, specs) = runtime.build_stage_specs(&input).unwrap();
        for (key, value) in output.as_object().unwrap() {
            assert_eq!(&specs[0].params[key], value, "{id} {key}");
        }
        let preview = runtime
            .run_preview_sample(
                serde_json::from_value(json!({
                    "source_path":source, "start_ms":0, "end_ms":1000, "frame_samples":1,
                    "hardware_tier":tier, "stages":[stage]
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!((preview.width, preview.height), expected, "{id}");
    }
}

#[tokio::test]
async fn preview_applies_clip_once_and_runs_both_stages() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = Arc::new(test_runtime(dir.path()));
    let source = dir.path().join("clip.mp4");
    make_test_video(&source, 3);
    let input:PreviewSampleInput=serde_json::from_value(serde_json::json!({
 "source_path":source,"start_ms":1500,"end_ms":2500,"frame_samples":2,
 "stages":[{"stage":"watermark_removal","mask_regions":[[0.1,0.1,0.2,0.2]],"dry_run_inpaint":true},
 {"stage":"upscaling","scale":2,"dry_run_upscale":true}]
 })).unwrap();
    let recorder = Arc::new(hinomo_runtime::power::RecordingPowerExecutor::default());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let schedule = |seconds| {
        let tx = tx.clone();
        runtime
            .schedule_with_executor(
                SchedulePowerActionInput {
                    action: PowerAction::Sleep,
                    grace_seconds: seconds,
                    only_if_all_succeeded: false,
                    tracked_job_ids: vec![],
                },
                move |event| tx.send(event.status).map_err(|e| e.to_string()),
                recorder.clone(),
            )
            .unwrap()
    };
    assert!(schedule(60).scheduled);
    assert_eq!(rx.recv().await.unwrap(), "countdown");
    let mut progress = Vec::new();
    let preview = {
        let preview = runtime.run_preview_sample_with_progress(input, |event| {
            if event.state == OperationState::Running {
                if let Some(percent) = event.percent {
                    progress.push((event.engine_id, percent));
                }
            }
        });
        tokio::pin!(preview);
        tokio::select! {
            biased;
            result = &mut preview => panic!("preview finished synchronously: {result:?}"),
            _ = std::future::ready(()) => {}
        }
        assert_eq!(rx.recv().await.unwrap(), "cancelled");
        assert!(!schedule(0).scheduled);
        assert_eq!(rx.recv().await.unwrap(), "skipped");
        preview.await.unwrap()
    };
    assert!(progress.windows(2).all(|pair| pair[0].1 <= pair[1].1));
    assert!(progress
        .iter()
        .any(|(id, p)| id == WATERMARK_LAMA_ENGINE_ID && *p <= 50.0));
    assert!(progress
        .iter()
        .any(|(id, p)| id == UPSCALE_TSPAN_ENGINE_ID && *p > 50.0));
    assert!(recorder.0.lock().unwrap().is_empty());
    assert_eq!((preview.width, preview.height), (320, 240));
    assert_eq!(preview.frames.len(), 2);
    assert_eq!(preview.frames[0].timestamp_ms, 1500);
    for frame in preview.frames {
        assert!(frame.before_data_url.starts_with("data:image/png;base64,"));
        assert!(frame.after_data_url.starts_with("data:image/png;base64,"));
    }
}

#[tokio::test]
async fn detect_hardware_tier_returns_presets_and_safe_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = AppRuntime::new(
        dir.path().join("data-ok"),
        test_engines_dir(),
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
    )
    .unwrap();
    let detected = runtime.detect_hardware_tier().await;
    let resources = runtime.get_system_resources().await;
    assert!(serde_json::to_value(&resources)
        .unwrap()
        .get("mac_hardware")
        .is_none());
    assert_eq!(resources.total_vram_mb, 16384);
    assert_eq!(resources.tier, HardwareTier::Gb16);
    assert!(resources.total_ram_gb > 0);
    assert!(detected.detected);
    assert_eq!(detected.tier, HardwareTier::Gb16);
    assert_eq!(detected.tier_key, "tier_16gb");
    assert_eq!(detected.total_vram_mb, 16384);
    assert_eq!(
        detected.recommended_params[WATERMARK_LAMA_ENGINE_ID]["crop_padding"],
        64
    );
    assert_eq!(
        detected.recommended_params[UPSCALE_TSPAN_ENGINE_ID]["tile_size"],
        512
    );
    assert_eq!(
        detected.recommended_params["upscale-seedvr2-3b"]["batch_size"],
        5
    );

    let fallback_runtime = AppRuntime::new(
        dir.path().join("data-fail"),
        test_engines_dir(),
        Arc::new(FailingGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
    )
    .unwrap();
    let fallback = fallback_runtime.detect_hardware_tier().await;
    assert!(!fallback.detected);
    assert_eq!(fallback.tier, HardwareTier::Below8Gb);
    assert_eq!(
        fallback.recommended_params[UPSCALE_TSPAN_ENGINE_ID]["tile_size"],
        256
    );
}

#[tokio::test]
async fn multistage_submit_job_runs_default_and_custom_stage_orders() {
    if !lama_deps_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.mp4");
    let output_dir = dir.path().join("outputs");
    fs::create_dir(&output_dir).unwrap();
    make_test_video(&source, 2);

    let engines_dir = test_engines_dir();
    let runtime = AppRuntime::new(
        dir.path().join("data"),
        engines_dir.clone(),
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
    )
    .unwrap()
    .with_engine_command_overrides(all_engine_overrides(&engines_dir));

    // 1) Default 3-stage order: Watermark -> Mosaic -> Upscale (2x => 320x240)
    let (tx1, mut rx1) = mpsc::unbounded_channel();
    let submitted1 = runtime
        .submit_job(
            SubmitJobInput {
                checkpoint_mode: Default::default(),
                source_path: source.clone(),
                output_directory: output_dir.clone(),
                clip_range: Some(ClipRangeInput {
                    start_ms: 0,
                    end_ms: 1000,
                }),
                stages: vec![
                    VideoStageInput::WatermarkRemoval {
                        allow_download: true,
                        keep_zones: Default::default(),
                        auto_detect: Default::default(),
                        neighbor_length: Default::default(),
                        ref_stride: Default::default(),
                        subvideo_length: Default::default(),
                        raft_iter: Default::default(),
                        mask_dilation: Default::default(),
                        fp16: Default::default(),
                        engine_id: WATERMARK_LAMA_ENGINE_ID.into(),
                        mask_regions: vec![[0.5, 0.5, 0.3, 0.2]],
                        crop_padding: Some(16),
                        chunk_frames: None,
                        max_img_size: None,
                        num_inference_steps: None,
                        model_path: None,
                        dry_run_inpaint: true,
                    },
                    VideoStageInput::MosaicRestoration {
                        engine_id: MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID.into(),
                        model: Some("kiyo-v4".into()),
                        sensitivity: Some("high".into()),
                        staged_mode: None,
                        staged_passes: None,
                        min_free_vram_mb: None,
                        skip_check: false,
                        allow_download: true,
                        dry_run_restore: true,
                    },
                    VideoStageInput::Upscaling {
                        mode: Default::default(),
                        sparse_ratio: Default::default(),
                        local_range: Default::default(),
                        color_fix: Default::default(),
                        engine_id: UPSCALE_TSPAN_ENGINE_ID.into(),
                        scale: Some(2.0),
                        output_size: None,
                        tile_size: Some(512),
                        tile_overlap: Some(32),
                        precision: None,
                        attention: None,
                        color_correction: None,
                        vae_encode_tile_size: None,
                        vae_decode_tile_size: None,
                        vae_overlap: None,
                        batch_size: None,
                        blocks_to_swap: None,
                        model_path: None,
                        dry_run_upscale: true,
                    },
                ],
                hardware_tier: Some(HardwareTier::Gb16),
                mask_regions: Vec::new(),
                crop_padding: 64,
                codec: NvencCodec::Hevc,
                private_mode: false,
                dry_run_inpaint: false,
                subtitle: None,
            },
            move |event| {
                let _ = tx1.send(event);
            },
        )
        .unwrap();
    assert_eq!(
        submitted1.stage_order,
        vec![
            Stage::WatermarkRemoval,
            Stage::MosaicRestoration,
            Stage::Upscaling
        ]
    );

    let mut events1 = Vec::new();
    while let Some(event) = tokio::time::timeout(Duration::from_secs(60), rx1.recv())
        .await
        .expect("timed out waiting for 3-stage job")
    {
        events1.push(event);
    }
    let terminal1 = events1.last().unwrap();
    assert_eq!(terminal1.state, "completed", "{terminal1:?}");
    assert_eq!(terminal1.completed_stages, submitted1.stage_order);
    assert!(!terminal1.resumable);
    let mut verified = 0;
    for event in events1.iter().filter(|event| event.state == "running") {
        if event.phase == "checkpoint_saved" {
            verified += 1;
        }
        if event.phase == "final_encode" {
            assert_eq!(verified, submitted1.stage_order.len());
        }
        assert_eq!(event.completed_stages, submitted1.stage_order[..verified]);
    }
    assert_eq!(verified, submitted1.stage_order.len());
    let info1 = MediaTools::default()
        .probe(&terminal1.outputs[0].path)
        .unwrap();
    assert_eq!((info1.width, info1.height), (320, 240));
    assert_eq!(info1.audio_codecs, vec!["aac"]);

    // 2) Custom 2-stage order: Upscale -> Mosaic (no watermark stage)
    let (tx2, mut rx2) = mpsc::unbounded_channel();
    let submitted2 = runtime
        .submit_job(
            SubmitJobInput {
                checkpoint_mode: Default::default(),
                source_path: source,
                output_directory: output_dir,
                clip_range: Some(ClipRangeInput {
                    start_ms: 0,
                    end_ms: 1000,
                }),
                stages: vec![
                    VideoStageInput::Upscaling {
                        mode: Default::default(),
                        sparse_ratio: Default::default(),
                        local_range: Default::default(),
                        color_fix: Default::default(),
                        engine_id: UPSCALE_TSPAN_ENGINE_ID.into(),
                        scale: Some(2.0),
                        output_size: None,
                        tile_size: Some(256),
                        tile_overlap: Some(32),
                        precision: None,
                        attention: None,
                        color_correction: None,
                        vae_encode_tile_size: None,
                        vae_decode_tile_size: None,
                        vae_overlap: None,
                        batch_size: None,
                        blocks_to_swap: None,
                        model_path: None,
                        dry_run_upscale: true,
                    },
                    VideoStageInput::MosaicRestoration {
                        engine_id: MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID.into(),
                        model: Some("kiyo-v4".into()),
                        sensitivity: Some("medium".into()),
                        staged_mode: None,
                        staged_passes: None,
                        min_free_vram_mb: None,
                        skip_check: false,
                        allow_download: true,
                        dry_run_restore: true,
                    },
                ],
                hardware_tier: Some(HardwareTier::Gb8),
                mask_regions: Vec::new(),
                crop_padding: 32,
                codec: NvencCodec::Hevc,
                private_mode: false,
                dry_run_inpaint: false,
                subtitle: None,
            },
            move |event| {
                let _ = tx2.send(event);
            },
        )
        .unwrap();
    assert_eq!(
        submitted2.stage_order,
        vec![Stage::Upscaling, Stage::MosaicRestoration]
    );
    let mut stage_ids = Vec::new();
    let mut terminal2 = None;
    while let Some(event) = tokio::time::timeout(Duration::from_secs(60), rx2.recv())
        .await
        .expect("timed out waiting for custom order job")
    {
        if event.phase == "stage" && stage_ids.last() != Some(&event.stage_id) {
            assert_eq!(
                event.completed_stages,
                submitted2.stage_order[..stage_ids.len()]
            );
            stage_ids.push(event.stage_id.clone());
        }
        if event.state != "running" {
            terminal2 = Some(event);
        }
    }
    assert_eq!(stage_ids, vec!["upscaling", "mosaic-restoration"]);
    let terminal2 = terminal2.unwrap();
    assert_eq!(terminal2.state, "completed");
    let info2 = MediaTools::default()
        .probe(&terminal2.outputs[0].path)
        .unwrap();
    assert_eq!((info2.width, info2.height), (320, 240));
}

#[tokio::test]
async fn resume_job_skips_completed_stage_one_and_drains_progress() {
    verify_resume_checkpoint(CheckpointMode::LosslessFfv1, "ffv1", true).await;
    verify_resume_checkpoint(CheckpointMode::LosslessFfv1, "ffv1", false).await;
}
#[tokio::test]
#[cfg_attr(
    target_os = "macos",
    ignore = "this test requires an NVENC HEVC constant-QP checkpoint"
)]
async fn resume_reuses_nvenc_checkpoint() {
    verify_resume_checkpoint(CheckpointMode::NearLosslessNvenc, "hevc", false).await;
}

async fn verify_resume_checkpoint(checkpoint_mode: CheckpointMode, codec: &str, corrupt: bool) {
    if !lama_deps_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.mp4");
    let output_dir = dir.path().join("outputs");
    fs::create_dir(&output_dir).unwrap();
    make_test_video(&source, 2);

    let engines_dir = test_engines_dir();
    let stage1_log = dir.path().join("stage1_calls.log");
    let stage1_wrapper = dir.path().join("stage1_wrapper.py");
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
            target = engines_dir
                .join("watermark-lama")
                .join("entrypoint.py")
                .to_string_lossy(),
        ),
    )
    .unwrap();

    let stage2_flag = dir.path().join("fail_stage2.flag");
    fs::write(&stage2_flag, b"fail-once").unwrap();
    let stage2_wrapper = dir.path().join("stage2_wrapper.py");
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
runpy.run_path({target:?}, run_name="__main__")
"#,
            flag = stage2_flag.to_string_lossy(),
            sdk = engines_dir.join("sdk").to_string_lossy(),
            target = engines_dir
                .join("mosaic-kukkiri-kiyo-v4")
                .join("entrypoint.py")
                .to_string_lossy(),
        ),
    )
    .unwrap();

    let mut overrides = all_engine_overrides(&engines_dir);
    overrides.insert(
        WATERMARK_LAMA_ENGINE_ID.into(),
        EngineCommand {
            env: Default::default(),
            program: python_for_tests(),
            args: vec![stage1_wrapper.into_os_string()],
        },
    );
    overrides.insert(
        MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID.into(),
        EngineCommand {
            env: Default::default(),
            program: python_for_tests(),
            args: vec![stage2_wrapper.into_os_string()],
        },
    );

    let runtime = AppRuntime::new(
        dir.path().join("data"),
        engines_dir,
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
    )
    .unwrap()
    .with_engine_command_overrides(overrides);

    // First run: Stage 1 completes, Stage 2 fails.
    let (tx1, mut rx1) = mpsc::unbounded_channel();
    let submitted = runtime
        .submit_job(
            SubmitJobInput {
                checkpoint_mode,
                source_path: source,
                output_directory: output_dir,
                clip_range: Some(ClipRangeInput {
                    start_ms: 0,
                    end_ms: 1000,
                }),
                stages: vec![
                    VideoStageInput::WatermarkRemoval {
                        allow_download: true,
                        keep_zones: Default::default(),
                        auto_detect: Default::default(),
                        neighbor_length: Default::default(),
                        ref_stride: Default::default(),
                        subvideo_length: Default::default(),
                        raft_iter: Default::default(),
                        mask_dilation: Default::default(),
                        fp16: Default::default(),
                        engine_id: WATERMARK_LAMA_ENGINE_ID.into(),
                        mask_regions: vec![[0.5, 0.5, 0.3, 0.2]],
                        crop_padding: Some(16),
                        chunk_frames: None,
                        max_img_size: None,
                        num_inference_steps: None,
                        model_path: None,
                        dry_run_inpaint: true,
                    },
                    VideoStageInput::MosaicRestoration {
                        engine_id: MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID.into(),
                        model: Some("kiyo-v4".into()),
                        sensitivity: Some("high".into()),
                        staged_mode: None,
                        staged_passes: None,
                        min_free_vram_mb: None,
                        skip_check: false,
                        allow_download: true,
                        dry_run_restore: true,
                    },
                    VideoStageInput::Upscaling {
                        mode: Default::default(),
                        sparse_ratio: Default::default(),
                        local_range: Default::default(),
                        color_fix: Default::default(),
                        engine_id: UPSCALE_TSPAN_ENGINE_ID.into(),
                        scale: Some(2.0),
                        output_size: None,
                        tile_size: Some(512),
                        tile_overlap: Some(32),
                        precision: None,
                        attention: None,
                        color_correction: None,
                        vae_encode_tile_size: None,
                        vae_decode_tile_size: None,
                        vae_overlap: None,
                        batch_size: None,
                        blocks_to_swap: None,
                        model_path: None,
                        dry_run_upscale: true,
                    },
                ],
                hardware_tier: Some(HardwareTier::Gb16),
                mask_regions: Vec::new(),
                crop_padding: 64,
                codec: NvencCodec::Hevc,
                private_mode: false,
                dry_run_inpaint: false,
                subtitle: None,
            },
            move |event| {
                let _ = tx1.send(event);
            },
        )
        .unwrap();
    assert_eq!(submitted.run_generation, 1);

    let mut first_events = Vec::new();
    while let Some(event) = tokio::time::timeout(Duration::from_secs(60), rx1.recv())
        .await
        .expect("timed out waiting for failed job")
    {
        first_events.push(event);
    }
    let first_terminal = first_events.last().unwrap();
    assert_eq!(first_terminal.state, "failed");
    assert_eq!(
        first_terminal.completed_stages,
        vec![Stage::WatermarkRemoval]
    );
    assert!(first_terminal.resumable);
    assert_eq!(
        first_events
            .iter()
            .filter(|e| e.phase == "checkpoint_saved")
            .count(),
        1
    );
    assert_eq!(fs::read_to_string(&stage1_log).unwrap().lines().count(), 1);

    let checkpoints = runtime.sqlite.checkpoints(&submitted.id).unwrap();
    assert_eq!(
        MediaTools::default()
            .probe(&checkpoints[0].path)
            .unwrap()
            .video_codec,
        codec
    );
    assert!(runtime
        .power_blocked(true, std::slice::from_ref(&submitted.id))
        .unwrap());
    assert!(!runtime.power_blocked(false, &[]).unwrap());
    let listed_failed = runtime.list_jobs().unwrap();
    let failed_summary = listed_failed
        .iter()
        .find(|job| job.id == submitted.id)
        .unwrap();
    assert_eq!(failed_summary.state, "failed");
    assert!(failed_summary.resumable);
    assert_eq!(
        failed_summary.completed_stages,
        vec![Stage::WatermarkRemoval]
    );

    if corrupt {
        // The saved file still exists but cannot be reused after media validation.
        fs::write(&checkpoints[0].path, b"damaged checkpoint").unwrap();
    }
    // Clear Stage 2 sentinel and resume via AppRuntime::resume_job.
    fs::remove_file(&stage2_flag).unwrap();
    let (tx2, mut rx2) = mpsc::unbounded_channel();
    let resumed_summary = runtime
        .resume_job(&submitted.id, move |event| {
            let _ = tx2.send(event);
        })
        .unwrap();
    assert_eq!(resumed_summary.id, submitted.id);
    assert_eq!(resumed_summary.state, "running");
    assert_eq!(resumed_summary.run_generation, 2);

    let mut resumed_events = Vec::new();
    while let Some(event) = tokio::time::timeout(Duration::from_secs(60), rx2.recv())
        .await
        .expect("timed out waiting for resumed job")
    {
        resumed_events.push(event);
    }
    assert!(resumed_events.iter().all(|event| event.run_generation == 2));
    let terminal_idx = resumed_events
        .iter()
        .position(|event| event.state != "running")
        .expect("expected terminal event after resume");
    assert_eq!(
        terminal_idx,
        resumed_events.len() - 1,
        "progress events must fully drain before terminal event: {resumed_events:?}"
    );
    let reused = resumed_events
        .iter()
        .any(|event| event.phase == "checkpoint_reused" && event.stage_id == "watermark-removal");
    assert_eq!(reused, !corrupt);
    if corrupt {
        let retry = resumed_events
            .iter()
            .find(|event| event.phase == "stage" && event.stage_id == "watermark-removal")
            .unwrap();
        assert!(retry.completed_stages.is_empty(), "{retry:?}");
    }
    assert!(resumed_summary.completed_stages.is_empty());

    let encoding = resumed_events
        .iter()
        .find(|e| e.phase == "final_encode")
        .unwrap();
    assert_eq!(encoding.completed_stages, submitted.stage_order);
    let terminal = &resumed_events[terminal_idx];
    assert_eq!(terminal.state, "completed");
    assert!(!terminal.resumable);
    assert_eq!(terminal.outputs.len(), 1);
    assert_eq!(
        fs::read_to_string(&stage1_log).unwrap().lines().count(),
        if corrupt { 2 } else { 1 },
        "Only a damaged checkpoint should trigger a new first stage"
    );

    let info = MediaTools::default()
        .probe(&terminal.outputs[0].path)
        .unwrap();
    assert_eq!((info.width, info.height), (320, 240));
    assert_eq!(info.audio_codecs, vec!["aac"]);

    let listed_done = runtime.list_jobs().unwrap();
    let done_summary = listed_done
        .iter()
        .find(|job| job.id == submitted.id)
        .unwrap();
    assert_eq!(done_summary.state, "completed");
    assert!(!done_summary.resumable);

    // Completed or unknown jobs cannot be resumed.
    assert!(runtime.resume_job(&submitted.id, |_| {}).is_err());
    assert!(runtime.resume_job("nonexistent-job", |_| {}).is_err());
}

#[tokio::test]
async fn major_1_app_runtime_concurrent_double_resume_prevents_state_corruption_and_keeps_cancel_working(
) {
    if !lama_deps_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("long.mp4");
    let output_dir = dir.path().join("outputs");
    fs::create_dir(&output_dir).unwrap();
    make_test_video(&source, 15);

    let engines_dir = test_engines_dir();
    let stage2_flag = dir.path().join("fail_stage2.flag");
    fs::write(&stage2_flag, b"fail").unwrap();
    let stage2_wrapper = dir.path().join("stage2_race_wrapper.py");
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
runpy.run_path({target:?}, run_name="__main__")
"#,
            flag = stage2_flag.to_string_lossy(),
            sdk = engines_dir.join("sdk").to_string_lossy(),
            target = engines_dir
                .join("mosaic-kukkiri-kiyo-v4")
                .join("entrypoint.py")
                .to_string_lossy(),
        ),
    )
    .unwrap();

    let mut overrides = all_engine_overrides(&engines_dir);
    overrides.insert(
        MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID.into(),
        EngineCommand {
            env: Default::default(),
            program: python_for_tests(),
            args: vec![stage2_wrapper.into_os_string()],
        },
    );

    let runtime = Arc::new(
        AppRuntime::new(
            dir.path().join("data"),
            engines_dir,
            Arc::new(ReadyGpu),
            Arc::new(StubUv),
            MediaTools::default(),
            None,
        )
        .unwrap()
        .with_engine_command_overrides(overrides),
    );

    let (tx1, mut rx1) = mpsc::unbounded_channel();
    let submitted = runtime
        .submit_job(
            SubmitJobInput {
                checkpoint_mode: Default::default(),
                source_path: source,
                output_directory: output_dir,
                clip_range: None,
                stages: vec![
                    VideoStageInput::WatermarkRemoval {
                        allow_download: true,
                        keep_zones: Default::default(),
                        auto_detect: Default::default(),
                        neighbor_length: Default::default(),
                        ref_stride: Default::default(),
                        subvideo_length: Default::default(),
                        raft_iter: Default::default(),
                        mask_dilation: Default::default(),
                        fp16: Default::default(),
                        engine_id: WATERMARK_LAMA_ENGINE_ID.into(),
                        mask_regions: vec![[0.5, 0.5, 0.3, 0.2]],
                        crop_padding: Some(16),
                        chunk_frames: None,
                        max_img_size: None,
                        num_inference_steps: None,
                        model_path: None,
                        dry_run_inpaint: true,
                    },
                    VideoStageInput::MosaicRestoration {
                        engine_id: MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID.into(),
                        model: Some("kiyo-v4".into()),
                        sensitivity: Some("high".into()),
                        staged_mode: None,
                        staged_passes: None,
                        min_free_vram_mb: None,
                        skip_check: false,
                        allow_download: true,
                        dry_run_restore: true,
                    },
                ],
                hardware_tier: Some(HardwareTier::Gb16),
                mask_regions: Vec::new(),
                crop_padding: 64,
                codec: NvencCodec::Hevc,
                private_mode: false,
                dry_run_inpaint: false,
                subtitle: None,
            },
            move |event| {
                let _ = tx1.send(event);
            },
        )
        .unwrap();

    while let Some(event) = tokio::time::timeout(Duration::from_secs(60), rx1.recv())
        .await
        .expect("timed out waiting for initial failure")
    {
        if event.state != "running" {
            assert_eq!(event.state, "failed");
            break;
        }
    }

    fs::remove_file(&stage2_flag).unwrap();

    // Race two OS threads calling AppRuntime::resume_job simultaneously at a Barrier.
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let rt_handle = tokio::runtime::Handle::current();
    let mut threads = Vec::new();
    for _ in 0..2 {
        let rt = runtime.clone();
        let job_id = submitted.id.clone();
        let b = barrier.clone();
        let handle = rt_handle.clone();
        threads.push(std::thread::spawn(move || {
            let _guard = handle.enter();
            let (tx, rx) = mpsc::unbounded_channel();
            b.wait();
            let res = rt.resume_job(&job_id, move |event| {
                let _ = tx.send(event);
            });
            (res, rx)
        }));
    }

    let (res_a, rx_a) = threads.pop().unwrap().join().unwrap();
    let (res_b, rx_b) = threads.pop().unwrap().join().unwrap();
    let (winner_summary, mut winner_rx, loser_err) = match (res_a, res_b) {
        (Ok(summary), Err(err)) => (summary, rx_a, err),
        (Err(err), Ok(summary)) => (summary, rx_b, err),
        (Ok(_), Ok(_)) => panic!("both concurrent resume_job calls succeeded"),
        (Err(e1), Err(e2)) => panic!("both concurrent resume_job calls failed: {e1}; {e2}"),
    };
    assert_eq!(winner_summary.state, "running");
    assert_eq!(winner_summary.run_generation, 2);
    assert!(
        loser_err.contains("already running") || loser_err.contains("already active"),
        "unexpected loser error: {loser_err}"
    );

    // Wait for at least one running progress event, verify state was not corrupted, then cancel.
    let mut cancelled = false;
    let mut terminal = None;
    while let Some(event) = tokio::time::timeout(Duration::from_secs(60), winner_rx.recv())
        .await
        .expect("timed out waiting for winner events")
    {
        if !cancelled && event.state == "running" && event.completed > 0 {
            assert!(runtime.power_blocked(false, &[]).unwrap());
            let listed = runtime.list_jobs().unwrap();
            let current = listed.iter().find(|j| j.id == submitted.id).unwrap();
            assert_eq!(
                current.state, "running",
                "losing resume corrupted winning job state"
            );
            assert!(
                runtime.cancel_job(&submitted.id).unwrap(),
                "cancel_job must return Ok(true) on active resumed job"
            );
            cancelled = true;
        }
        if event.state != "running" {
            terminal = Some(event);
            break;
        }
    }
    assert!(cancelled, "job finished before cancel could be exercised");
    assert_eq!(terminal.unwrap().state, "cancelled");
}

#[tokio::test]
async fn minor_1_hardware_tier_presets_apply_when_stage_params_omitted() {
    if !lama_deps_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("short.mp4");
    let output_dir = dir.path().join("outputs");
    fs::create_dir(&output_dir).unwrap();
    make_test_video(&source, 1);

    let engines_dir = test_engines_dir();
    let params_log = dir.path().join("tspan_received_params.json");
    let spy_wrapper = dir.path().join("tspan_spy.py");
    fs::write(
        &spy_wrapper,
        format!(
            r#"
import importlib.util, json, sys
from pathlib import Path
sys.path.insert(0, {sdk:?})
import hinomo_ipc
session = hinomo_ipc.EngineSession()
spec = session.receive_run()
session.emit("ready")
Path({log:?}).write_text(json.dumps(spec["params"]), encoding="utf-8")
loader = importlib.util.spec_from_file_location("tspan_entry", {target:?})
mod = importlib.util.module_from_spec(loader)
loader.loader.exec_module(mod)
raise SystemExit(mod.run(session, mod.parse_request(spec)))
"#,
            sdk = engines_dir.join("sdk").to_string_lossy(),
            log = params_log.to_string_lossy(),
            target = engines_dir
                .join("upscale-tspan")
                .join("entrypoint.py")
                .to_string_lossy(),
        ),
    )
    .unwrap();

    let mut overrides = all_engine_overrides(&engines_dir);
    overrides.insert(
        UPSCALE_TSPAN_ENGINE_ID.into(),
        EngineCommand {
            env: Default::default(),
            program: python_for_tests(),
            args: vec![spy_wrapper.into_os_string()],
        },
    );

    let runtime = AppRuntime::new(
        dir.path().join("data"),
        engines_dir,
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
    )
    .unwrap()
    .with_engine_command_overrides(overrides);

    let (tx, mut rx) = mpsc::unbounded_channel();
    runtime
        .submit_job(
            SubmitJobInput {
                checkpoint_mode: Default::default(),
                source_path: source,
                output_directory: output_dir,
                clip_range: None,
                stages: vec![VideoStageInput::Upscaling {
                    mode: Default::default(),
                    sparse_ratio: Default::default(),
                    local_range: Default::default(),
                    color_fix: Default::default(),
                    engine_id: UPSCALE_TSPAN_ENGINE_ID.into(),
                    scale: None,
                    output_size: None,
                    tile_size: None,
                    tile_overlap: None,
                    precision: None,
                    attention: None,
                    color_correction: None,
                    vae_encode_tile_size: None,
                    vae_decode_tile_size: None,
                    vae_overlap: None,
                    batch_size: None,
                    blocks_to_swap: None,
                    model_path: None,
                    dry_run_upscale: true,
                }],
                hardware_tier: Some(HardwareTier::Gb8),
                mask_regions: Vec::new(),
                crop_padding: 64,
                codec: NvencCodec::Hevc,
                private_mode: false,
                dry_run_inpaint: false,
                subtitle: None,
            },
            move |event| {
                let _ = tx.send(event);
            },
        )
        .unwrap();

    let mut terminal = None;
    while let Some(event) = tokio::time::timeout(Duration::from_secs(60), rx.recv())
        .await
        .expect("timed out waiting for tier preset job")
    {
        if event.state != "running" {
            terminal = Some(event);
            break;
        }
    }
    assert_eq!(terminal.unwrap().state, "completed");

    let received: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&params_log).unwrap()).unwrap();
    assert_eq!(
        received["tile_size"], 256,
        "Gb8 HardwareTier preset must set tile_size=256 when omitted: {received}"
    );
    assert_eq!(received["scale"], 2);
    assert_eq!(received["tile_overlap"], 32);
}

#[tokio::test]
async fn minor_2_restart_resume_preserves_original_nvenc_codec() {
    if !lama_deps_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let source = dir.path().join("short.mp4");
    let output_dir = dir.path().join("outputs");
    fs::create_dir(&output_dir).unwrap();
    make_test_video(&source, 1);

    let engines_dir = test_engines_dir();
    let stage2_flag = dir.path().join("fail_stage2.flag");
    fs::write(&stage2_flag, b"fail").unwrap();
    let stage2_wrapper = dir.path().join("stage2_codec_wrapper.py");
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
runpy.run_path({target:?}, run_name="__main__")
"#,
            flag = stage2_flag.to_string_lossy(),
            sdk = engines_dir.join("sdk").to_string_lossy(),
            target = engines_dir
                .join("mosaic-kukkiri-kiyo-v4")
                .join("entrypoint.py")
                .to_string_lossy(),
        ),
    )
    .unwrap();

    let make_overrides = || {
        let mut overrides = all_engine_overrides(&engines_dir);
        overrides.insert(
            MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID.into(),
            EngineCommand {
                env: Default::default(),
                program: python_for_tests(),
                args: vec![stage2_wrapper.clone().into_os_string()],
            },
        );
        overrides
    };

    // Run 1: submit with NvencCodec::H264, fail at Stage 2, then drop AppRuntime (simulate restart).
    let job_id = {
        let runtime = AppRuntime::new(
            data_dir.clone(),
            engines_dir.clone(),
            Arc::new(ReadyGpu),
            Arc::new(StubUv),
            MediaTools::default(),
            None,
        )
        .unwrap()
        .with_engine_command_overrides(make_overrides());

        let (tx, mut rx) = mpsc::unbounded_channel();
        let submitted = runtime
            .submit_job(
                SubmitJobInput {
                    checkpoint_mode: Default::default(),
                    source_path: source,
                    output_directory: output_dir,
                    clip_range: None,
                    stages: vec![
                        VideoStageInput::WatermarkRemoval {
                            allow_download: true,
                            keep_zones: Default::default(),
                            auto_detect: Default::default(),
                            neighbor_length: Default::default(),
                            ref_stride: Default::default(),
                            subvideo_length: Default::default(),
                            raft_iter: Default::default(),
                            mask_dilation: Default::default(),
                            fp16: Default::default(),
                            engine_id: WATERMARK_LAMA_ENGINE_ID.into(),
                            mask_regions: vec![[0.5, 0.5, 0.3, 0.2]],
                            crop_padding: Some(16),
                            chunk_frames: None,
                            max_img_size: None,
                            num_inference_steps: None,
                            model_path: None,
                            dry_run_inpaint: true,
                        },
                        VideoStageInput::MosaicRestoration {
                            engine_id: MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID.into(),
                            model: None,
                            sensitivity: None,
                            staged_mode: None,
                            staged_passes: None,
                            min_free_vram_mb: None,
                            skip_check: false,
                            allow_download: true,
                            dry_run_restore: true,
                        },
                    ],
                    hardware_tier: Some(HardwareTier::Gb16),
                    mask_regions: Vec::new(),
                    crop_padding: 64,
                    codec: NvencCodec::H264,
                    private_mode: false,
                    dry_run_inpaint: false,
                    subtitle: None,
                },
                move |event| {
                    let _ = tx.send(event);
                },
            )
            .unwrap();
        while let Some(event) = tokio::time::timeout(Duration::from_secs(60), rx.recv())
            .await
            .expect("timed out waiting for stage 2 failure")
        {
            if event.state != "running" {
                assert_eq!(event.state, "failed");
                break;
            }
        }
        submitted.id
    };

    // Run 2: brand new AppRuntime after simulated restart -> resume_job must preserve H264 codec.
    fs::remove_file(&stage2_flag).unwrap();
    let restarted = AppRuntime::new(
        data_dir,
        engines_dir.clone(),
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
    )
    .unwrap()
    .with_engine_command_overrides(make_overrides());

    let listed_before = restarted.list_jobs().unwrap();
    let stored_entry = listed_before.iter().find(|j| j.id == job_id).unwrap();
    assert_eq!(stored_entry.codec, Some(NvencCodec::H264));
    assert!(stored_entry.resumable);

    let (tx, mut rx) = mpsc::unbounded_channel();
    let resumed = restarted
        .resume_job(&job_id, move |event| {
            let _ = tx.send(event);
        })
        .unwrap();
    assert_eq!(resumed.codec, Some(NvencCodec::H264));

    let mut terminal = None;
    while let Some(event) = tokio::time::timeout(Duration::from_secs(60), rx.recv())
        .await
        .expect("timed out waiting for restarted resume completion")
    {
        if event.state != "running" {
            terminal = Some(event);
            break;
        }
    }
    let terminal = terminal.unwrap();
    assert_eq!(terminal.state, "completed");
    let info = MediaTools::default()
        .probe(&terminal.outputs[0].path)
        .unwrap();
    assert_eq!(
        info.video_codec, "h264",
        "resumed job after restart must preserve original H264 codec"
    );
}

#[tokio::test]
async fn minor_4_list_jobs_preserves_deterministic_newest_first_order() {
    if !lama_deps_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let source = dir.path().join("short.mp4");
    let output_dir = dir.path().join("outputs");
    fs::create_dir(&output_dir).unwrap();
    make_test_video(&source, 1);

    let engines_dir = test_engines_dir();
    let mut submitted_ids = Vec::new();
    {
        let runtime = AppRuntime::new(
            data_dir.clone(),
            engines_dir.clone(),
            Arc::new(ReadyGpu),
            Arc::new(StubUv),
            MediaTools::default(),
            None,
        )
        .unwrap()
        .with_engine_command_overrides(all_engine_overrides(&engines_dir));

        for _ in 0..3 {
            let (tx, mut rx) = mpsc::unbounded_channel();
            let summary = runtime
                .submit_job(
                    SubmitJobInput {
                        checkpoint_mode: Default::default(),
                        source_path: source.clone(),
                        output_directory: output_dir.clone(),
                        clip_range: None,
                        stages: vec![VideoStageInput::MosaicRestoration {
                            engine_id: MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID.into(),
                            model: None,
                            sensitivity: None,
                            staged_mode: None,
                            staged_passes: None,
                            min_free_vram_mb: None,
                            skip_check: false,
                            allow_download: true,
                            dry_run_restore: true,
                        }],
                        hardware_tier: Some(HardwareTier::Gb16),
                        mask_regions: Vec::new(),
                        crop_padding: 64,
                        codec: NvencCodec::Hevc,
                        private_mode: false,
                        dry_run_inpaint: false,
                        subtitle: None,
                    },
                    move |event| {
                        let _ = tx.send(event);
                    },
                )
                .unwrap();
            submitted_ids.push(summary.id);
            while let Some(event) = tokio::time::timeout(Duration::from_secs(60), rx.recv())
                .await
                .expect("timed out")
            {
                if event.state != "running" {
                    assert_eq!(event.state, "completed");
                    break;
                }
            }
        }

        let in_memory_ids: Vec<String> = runtime
            .list_jobs()
            .unwrap()
            .into_iter()
            .map(|j| j.id)
            .collect();
        let expected: Vec<String> = submitted_ids.iter().rev().cloned().collect();
        assert_eq!(in_memory_ids, expected);
    }

    // After restart, SQLite ORDER BY rowid DESC order must also remain deterministic newest-first.
    let restarted = AppRuntime::new(
        data_dir,
        engines_dir,
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
    )
    .unwrap();
    let expected: Vec<String> = submitted_ids.iter().rev().cloned().collect();
    for _ in 0..5 {
        let persisted_ids: Vec<String> = restarted
            .list_jobs()
            .unwrap()
            .into_iter()
            .map(|j| j.id)
            .collect();
        assert_eq!(persisted_ids, expected);
    }
}

struct StubM3bTransport {
    remote_calls: std::sync::atomic::AtomicUsize,
    local_calls: std::sync::atomic::AtomicUsize,
    saw_dict: std::sync::atomic::AtomicBool,
    refuse_first_and_fail_local_second: bool,
}

#[async_trait]
impl TranslationTransport for StubM3bTransport {
    async fn complete(
        &self,
        request: TranslationRequest<'_>,
    ) -> Result<TranslationResponse, TranslateError> {
        if request
            .dictionary
            .instruction()
            .contains("\"星の名前\" => \"별의 이름\"")
        {
            self.saw_dict
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
        match request.endpoint.location() {
            TranslationLocation::Remote => {
                self.remote_calls
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if self.refuse_first_and_fail_local_second && request.chunk.start_index == 0 {
                    return Ok(TranslationResponse {
                        text: None,
                        explicit_refusal: true,
                    });
                }
                if self.refuse_first_and_fail_local_second && request.chunk.start_index > 0 {
                    return Err(TranslateError::Transport);
                }
                let lines: Vec<String> = request
                    .chunk
                    .lines
                    .iter()
                    .enumerate()
                    .map(|(i, _)| format!("원격 {}", request.chunk.start_index + i))
                    .collect();
                Ok(TranslationResponse {
                    text: Some(lines.join("\n")),
                    explicit_refusal: false,
                })
            }
            TranslationLocation::Local => {
                self.local_calls
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if self.refuse_first_and_fail_local_second && request.chunk.start_index > 0 {
                    return Err(TranslateError::Transport);
                }
                let lines: Vec<String> = request
                    .chunk
                    .lines
                    .iter()
                    .enumerate()
                    .map(|(i, _)| format!("로컬폴백 {}", request.chunk.start_index + i))
                    .collect();
                Ok(TranslationResponse {
                    text: Some(lines.join("\n")),
                    explicit_refusal: false,
                })
            }
        }
    }
}

fn make_m3b_av_source(path: &Path, seconds: u32) {
    let output = std::process::Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-n",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x120:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-t",
            &seconds.to_string(),
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
        ])
        .arg(path)
        .output()
        .unwrap();
    assert!(output.status.success());
}

#[test]
fn m3b_translation_profile_and_keyring_secret_isolation_crud() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let secrets = Arc::new(MemorySecretStore::default());
    let transport = Arc::new(DisabledTranslationTransport);
    let runtime = AppRuntime::new_with_services(
        data_dir.clone(),
        test_engines_dir(),
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
        secrets.clone(),
        transport,
    )
    .unwrap();

    let plaintext_key = "sk-hinomo-secret-key-must-never-touch-sqlite";
    let saved = runtime
        .save_translation_profile(SaveTranslationProfileInput {
            id: Some("deepseek-main".into()),
            name: "DeepSeek Main".into(),
            base_url: "https://api.deepseek.com/v1/chat/completions".into(),
            model: "deepseek-chat".into(),
            is_local: false,
            api_key: Some(plaintext_key.into()),
            clear_api_key: false,
        })
        .unwrap();
    assert_eq!(saved.id, "deepseek-main");
    assert!(saved.has_credential);

    // SecretStore holds the credential while SQLite raw bytes contain zero plaintext secret.
    let stored_profile = runtime
        .sqlite
        .load_translation_profile("deepseek-main")
        .unwrap()
        .unwrap();
    let cid = stored_profile
        .credential_id
        .clone()
        .expect("credential_id set");
    assert_eq!(secrets.get(&cid).unwrap().as_deref(), Some(plaintext_key));
    let db_bytes = fs::read(data_dir.join("hinomo.sqlite")).unwrap();
    assert!(
        !db_bytes
            .windows(plaintext_key.len())
            .any(|w| w == plaintext_key.as_bytes()),
        "plaintext API key leaked into SQLite"
    );

    // Update without api_key preserves existing Keyring entry.
    let updated = runtime
        .save_translation_profile(SaveTranslationProfileInput {
            id: Some("deepseek-main".into()),
            name: "DeepSeek Updated".into(),
            base_url: "https://api.deepseek.com/v1/chat/completions".into(),
            model: "deepseek-reasoner".into(),
            is_local: false,
            api_key: None,
            clear_api_key: false,
        })
        .unwrap();
    assert!(updated.has_credential);
    assert_eq!(updated.name, "DeepSeek Updated");
    assert_eq!(secrets.get(&cid).unwrap().as_deref(), Some(plaintext_key));

    // Reject spoofed local flag and insecure HTTP remote.
    assert!(runtime
        .save_translation_profile(SaveTranslationProfileInput {
            id: None,
            name: "Bad".into(),
            base_url: "http://api.deepseek.com/v1/chat/completions".into(),
            model: "deepseek-chat".into(),
            is_local: false,
            api_key: None,
            clear_api_key: false,
        })
        .is_err());

    // Clear API key deletes secret from Keyring.
    let cleared = runtime
        .save_translation_profile(SaveTranslationProfileInput {
            id: Some("deepseek-main".into()),
            name: "DeepSeek Updated".into(),
            base_url: "https://api.deepseek.com/v1/chat/completions".into(),
            model: "deepseek-reasoner".into(),
            is_local: false,
            api_key: None,
            clear_api_key: true,
        })
        .unwrap();
    assert!(!cleared.has_credential);
    assert_eq!(secrets.get(&cid).unwrap(), None);

    // Re-save with key then delete profile: Keyring secret must be removed too.
    runtime
        .save_translation_profile(SaveTranslationProfileInput {
            id: Some("deepseek-main".into()),
            name: "DeepSeek Updated".into(),
            base_url: "https://api.deepseek.com/v1/chat/completions".into(),
            model: "deepseek-reasoner".into(),
            is_local: false,
            api_key: Some(plaintext_key.into()),
            clear_api_key: false,
        })
        .unwrap();
    let new_cid = runtime
        .sqlite
        .load_translation_profile("deepseek-main")
        .unwrap()
        .unwrap()
        .credential_id
        .unwrap();
    assert!(runtime.delete_translation_profile("deepseek-main").unwrap());
    assert!(runtime.list_translation_profiles().unwrap().is_empty());
    assert_eq!(secrets.get(&new_cid).unwrap(), None);
}

#[test]
fn m3b_term_dictionary_crud() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = AppRuntime::new(
        dir.path().join("data"),
        test_engines_dir(),
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
    )
    .unwrap();

    let saved = runtime
        .save_term_dictionary(SaveTermDictionaryInput {
            name: "anime-terms".into(),
            entries: vec![TermEntry {
                source: "星の名前".into(),
                target: "별의 이름".into(),
            }],
        })
        .unwrap();
    assert_eq!(saved.name, "anime-terms");
    assert_eq!(runtime.list_term_dictionaries().unwrap().len(), 1);
    assert!(runtime
        .save_term_dictionary(SaveTermDictionaryInput {
            name: " ".into(),
            entries: Vec::new(),
        })
        .is_err());
    assert!(runtime.delete_term_dictionary("anime-terms").unwrap());
    assert!(runtime.list_term_dictionaries().unwrap().is_empty());
}

#[tokio::test]
async fn m3b_submit_job_video_stt_dual_translation_soft_mux_and_untranslated_warning() {
    let py = env::var_os("HINOMO_PYTHON")
        .map(PathBuf::from)
        .unwrap_or_else(|| "python".into());
    let py_ok = std::process::Command::new(&py)
        .args(["-c", "import av, cv2, numpy"])
        .output()
        .is_ok_and(|o| o.status.success());
    let ff_ok = std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success());
    assert!(
        py_ok && ff_ok,
        "requires ffmpeg and HINOMO_PYTHON with av, cv2, numpy"
    );

    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("clip_m3b.mp4");
    let output_dir = dir.path().join("outputs");
    fs::create_dir(&output_dir).unwrap();
    make_m3b_av_source(&source, 6);

    let engines_dir = test_engines_dir();
    let mut overrides = HashMap::new();
    overrides.insert(
        WATERMARK_LAMA_ENGINE_ID.to_owned(),
        EngineCommand {
            env: Default::default(),
            program: py.clone(),
            args: vec![engines_dir
                .join("watermark-lama/entrypoint.py")
                .into_os_string()],
        },
    );
    overrides.insert(
        STT_KOTOBA_WHISPER_ENGINE_ID.to_owned(),
        EngineCommand {
            env: Default::default(),
            program: py,
            args: vec![engines_dir
                .join("stt-kotoba-whisper/entrypoint.py")
                .into_os_string()],
        },
    );

    let secrets = Arc::new(MemorySecretStore::default());
    let transport = Arc::new(StubM3bTransport {
        remote_calls: std::sync::atomic::AtomicUsize::new(0),
        local_calls: std::sync::atomic::AtomicUsize::new(0),
        saw_dict: std::sync::atomic::AtomicBool::new(false),
        refuse_first_and_fail_local_second: true,
    });
    let runtime = AppRuntime::new_with_services(
        dir.path().join("data"),
        engines_dir,
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
        secrets,
        transport.clone(),
    )
    .unwrap()
    .with_engine_command_overrides(overrides);

    runtime
        .save_translation_profile(SaveTranslationProfileInput {
            id: Some("remote-ds".into()),
            name: "DeepSeek".into(),
            base_url: "https://api.deepseek.example/v1/chat/completions".into(),
            model: "deepseek-chat".into(),
            is_local: false,
            api_key: Some("sk-test-m3b".into()),
            clear_api_key: false,
        })
        .unwrap();
    runtime
        .save_translation_profile(SaveTranslationProfileInput {
            id: Some("local-basalt".into()),
            name: "Basalt Local".into(),
            base_url: "http://127.0.0.1:11434/v1/chat/completions".into(),
            model: "basalt-local".into(),
            is_local: true,
            api_key: None,
            clear_api_key: false,
        })
        .unwrap();
    runtime
        .save_term_dictionary(SaveTermDictionaryInput {
            name: "show".into(),
            entries: vec![TermEntry {
                source: "星の名前".into(),
                target: "별의 이름".into(),
            }],
        })
        .unwrap();

    let (tx, mut rx) = mpsc::unbounded_channel();
    let submitted = runtime
        .submit_job(
            SubmitJobInput {
                checkpoint_mode: Default::default(),
                source_path: source,
                output_directory: output_dir.clone(),
                clip_range: Some(ClipRangeInput {
                    start_ms: 0,
                    end_ms: 5200,
                }),
                stages: vec![VideoStageInput::WatermarkRemoval {
                    allow_download: true,
                    keep_zones: Default::default(),
                    auto_detect: Default::default(),
                    neighbor_length: Default::default(),
                    ref_stride: Default::default(),
                    subvideo_length: Default::default(),
                    raft_iter: Default::default(),
                    mask_dilation: Default::default(),
                    fp16: Default::default(),
                    engine_id: WATERMARK_LAMA_ENGINE_ID.into(),
                    mask_regions: vec![[0.5, 0.5, 0.3, 0.2]],
                    crop_padding: Some(16),
                    chunk_frames: None,
                    max_img_size: None,
                    num_inference_steps: None,
                    model_path: None,
                    dry_run_inpaint: true,
                }],
                hardware_tier: None,
                mask_regions: vec![[0.5, 0.5, 0.3, 0.2]],
                crop_padding: 16,
                codec: NvencCodec::Hevc,
                private_mode: false,
                dry_run_inpaint: true,
                subtitle: Some(SubtitleJobInput {
                    stt_engine_id: STT_KOTOBA_WHISPER_ENGINE_ID.into(),
                    source_language: "ja".into(),
                    target_language: "ko".into(),
                    dry_run_stt: true,
                    remote_profile_id: Some("remote-ds".into()),
                    local_profile_id: Some("local-basalt".into()),
                    local_only: false,
                    local_required_vram_mb: 2048,
                    dictionary_name: Some("show".into()),
                    write_srt: true,
                    dual_subtitles: true,
                    soft_mux: true,
                    approve_private_remote: false,
                    approved_private_remote_origin: None,
                    private_remote_approval_id: None,
                    chunk_lines: Some(2),
                }),
            },
            move |event| {
                let _ = tx.send(event);
            },
        )
        .unwrap();

    let mut terminal = None;
    while let Some(event) = tokio::time::timeout(Duration::from_secs(60), rx.recv())
        .await
        .unwrap()
    {
        if event.state != "running" {
            terminal = Some(event);
            break;
        }
    }
    let terminal = terminal.expect("missing terminal event");
    assert_eq!(terminal.state, "completed", "{:?}", terminal.failure);
    assert!(terminal.untranslated_count > 0);
    assert!(transport.saw_dict.load(std::sync::atomic::Ordering::SeqCst));
    assert!(output_dir.join("clip_m3b.ko.srt").is_file());
    assert!(output_dir.join("clip_m3b.dual.srt").is_file());

    let video_out = terminal
        .outputs
        .iter()
        .find(|a| a.kind == hinomo_core::domain::OutputArtifactKind::Video)
        .unwrap();
    let probe = MediaTools::default().probe(&video_out.path).unwrap();
    assert_eq!(probe.subtitle_codecs, vec!["mov_text"]);

    let summary = runtime
        .list_jobs()
        .unwrap()
        .into_iter()
        .find(|j| j.id == submitted.id)
        .unwrap();
    assert_eq!(summary.untranslated_count, terminal.untranslated_count);
}

#[tokio::test]
async fn m3b_submit_job_private_mode_blocks_remote_without_approval() {
    let py = env::var_os("HINOMO_PYTHON")
        .map(PathBuf::from)
        .unwrap_or_else(|| "python".into());
    let py_ok = std::process::Command::new(&py)
        .args(["-c", "import av, numpy"])
        .output()
        .is_ok_and(|o| o.status.success());
    let ff_ok = std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success());
    assert!(
        py_ok && ff_ok,
        "requires ffmpeg and HINOMO_PYTHON with av, numpy"
    );

    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("priv_sub.mp4");
    let output_dir = dir.path().join("outputs");
    fs::create_dir(&output_dir).unwrap();
    make_m3b_av_source(&source, 3);

    let engines_dir = test_engines_dir();
    let mut overrides = HashMap::new();
    overrides.insert(
        STT_KOTOBA_WHISPER_ENGINE_ID.to_owned(),
        EngineCommand {
            env: Default::default(),
            program: py,
            args: vec![engines_dir
                .join("stt-kotoba-whisper/entrypoint.py")
                .into_os_string()],
        },
    );

    let transport = Arc::new(StubM3bTransport {
        remote_calls: std::sync::atomic::AtomicUsize::new(0),
        local_calls: std::sync::atomic::AtomicUsize::new(0),
        saw_dict: std::sync::atomic::AtomicBool::new(false),
        refuse_first_and_fail_local_second: false,
    });
    let runtime = AppRuntime::new_with_services(
        dir.path().join("data"),
        engines_dir,
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
        Arc::new(MemorySecretStore::default()),
        transport.clone(),
    )
    .unwrap()
    .with_engine_command_overrides(overrides);

    runtime
        .save_translation_profile(SaveTranslationProfileInput {
            id: Some("remote-ds".into()),
            name: "DeepSeek".into(),
            base_url: "https://api.deepseek.example/v1/chat/completions".into(),
            model: "deepseek-chat".into(),
            is_local: false,
            api_key: None,
            clear_api_key: false,
        })
        .unwrap();

    let (tx, mut rx) = mpsc::unbounded_channel();
    runtime
        .submit_job(
            SubmitJobInput {
                checkpoint_mode: Default::default(),
                source_path: source,
                output_directory: output_dir,
                clip_range: None,
                stages: Vec::new(),
                hardware_tier: None,
                mask_regions: Vec::new(),
                crop_padding: 64,
                codec: NvencCodec::Hevc,
                private_mode: true,
                dry_run_inpaint: false,
                subtitle: Some(SubtitleJobInput {
                    stt_engine_id: STT_KOTOBA_WHISPER_ENGINE_ID.into(),
                    source_language: "ja".into(),
                    target_language: "ko".into(),
                    dry_run_stt: true,
                    remote_profile_id: Some("remote-ds".into()),
                    local_profile_id: None,
                    local_only: false,
                    local_required_vram_mb: 0,
                    dictionary_name: None,
                    write_srt: false,
                    dual_subtitles: false,
                    soft_mux: false,
                    approve_private_remote: false,
                    approved_private_remote_origin: None,
                    private_remote_approval_id: None,
                    chunk_lines: None,
                }),
            },
            move |event| {
                let _ = tx.send(event);
            },
        )
        .unwrap();

    let mut terminal = None;
    while let Some(event) = tokio::time::timeout(Duration::from_secs(60), rx.recv())
        .await
        .unwrap()
    {
        if event.state != "running" {
            terminal = Some(event);
            break;
        }
    }
    let terminal = terminal.expect("missing terminal event");
    assert_eq!(terminal.state, "completed", "{:?}", terminal.failure);
    assert_eq!(
        transport
            .remote_calls
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    assert!(terminal.untranslated_count > 0);
    assert_eq!(runtime.sqlite_job_count().unwrap(), 0);
}

struct ToggleFailDeleteSecretStore {
    inner: MemorySecretStore,
    fail_delete: std::sync::atomic::AtomicBool,
}

impl SecretStore for ToggleFailDeleteSecretStore {
    fn set(&self, id: &str, value: &str) -> Result<(), hinomo_runtime::keyring::SecretError> {
        self.inner.set(id, value)
    }
    fn get(&self, id: &str) -> Result<Option<String>, hinomo_runtime::keyring::SecretError> {
        self.inner.get(id)
    }
    fn delete(&self, id: &str) -> Result<(), hinomo_runtime::keyring::SecretError> {
        if self.fail_delete.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(hinomo_runtime::keyring::SecretError);
        }
        self.inner.delete(id)
    }
}

#[test]
fn m3b_major2_and_minor1_cow_keyring_swap_rollback_and_origin_guard() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let secrets = Arc::new(ToggleFailDeleteSecretStore {
        inner: MemorySecretStore::default(),
        fail_delete: std::sync::atomic::AtomicBool::new(false),
    });
    let runtime = AppRuntime::new_with_services(
        data_dir.clone(),
        test_engines_dir(),
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
        secrets.clone(),
        Arc::new(DisabledTranslationTransport),
    )
    .unwrap();

    let key_v1 = "sk-v1-original-secret";
    let key_v2 = "sk-v2-rotated-secret";

    runtime
        .save_translation_profile(SaveTranslationProfileInput {
            id: Some("ds".into()),
            name: "DeepSeek".into(),
            base_url: "https://api.deepseek.com/v1/chat/completions".into(),
            model: "deepseek-chat".into(),
            is_local: false,
            api_key: Some(key_v1.into()),
            clear_api_key: false,
        })
        .unwrap();
    let cid_v1 = runtime
        .sqlite
        .load_translation_profile("ds")
        .unwrap()
        .unwrap()
        .credential_id
        .unwrap();
    assert_eq!(secrets.get(&cid_v1).unwrap().as_deref(), Some(key_v1));

    // MINOR-1: changing origin without supplying a new API key or clear_api_key must fail.
    assert!(runtime
        .save_translation_profile(SaveTranslationProfileInput {
            id: Some("ds".into()),
            name: "DeepSeek Moved".into(),
            base_url: "https://evil.example.com/v1/chat/completions".into(),
            model: "deepseek-chat".into(),
            is_local: false,
            api_key: None,
            clear_api_key: false,
        })
        .is_err());
    // MINOR-1: changing is_local without supplying a new key or clear_api_key must fail.
    assert!(runtime
        .save_translation_profile(SaveTranslationProfileInput {
            id: Some("ds".into()),
            name: "DeepSeek Local".into(),
            base_url: "http://127.0.0.1:11434/v1/chat/completions".into(),
            model: "qwen".into(),
            is_local: true,
            api_key: None,
            clear_api_key: false,
        })
        .is_err());
    assert_eq!(secrets.get(&cid_v1).unwrap().as_deref(), Some(key_v1));

    // (a) Rotating API key allocates a NEW UUID and deletes the old UUID after SQLite commit.
    runtime
        .save_translation_profile(SaveTranslationProfileInput {
            id: Some("ds".into()),
            name: "DeepSeek".into(),
            base_url: "https://api.deepseek.com/v1/chat/completions".into(),
            model: "deepseek-chat".into(),
            is_local: false,
            api_key: Some(key_v2.into()),
            clear_api_key: false,
        })
        .unwrap();
    let cid_v2 = runtime
        .sqlite
        .load_translation_profile("ds")
        .unwrap()
        .unwrap()
        .credential_id
        .unwrap();
    assert_ne!(cid_v1, cid_v2);
    assert_eq!(secrets.get(&cid_v1).unwrap(), None);
    assert_eq!(secrets.get(&cid_v2).unwrap().as_deref(), Some(key_v2));

    // (b) Inject SQLite write failure via trigger: both key rotation and clear_api_key must preserve cid_v2 / key_v2.
    let conn = rusqlite::Connection::open(data_dir.join("hinomo.sqlite")).unwrap();
    conn.execute_batch(
            "CREATE TRIGGER fail_profile_insert BEFORE INSERT ON translation_profiles BEGIN SELECT RAISE(ABORT, 'injected sqlite error'); END;",
        )
        .unwrap();

    assert!(runtime
        .save_translation_profile(SaveTranslationProfileInput {
            id: Some("ds".into()),
            name: "DeepSeek".into(),
            base_url: "https://api.deepseek.com/v1/chat/completions".into(),
            model: "deepseek-chat".into(),
            is_local: false,
            api_key: Some("sk-v3-aborted".into()),
            clear_api_key: false,
        })
        .is_err());
    assert_eq!(
        runtime
            .sqlite
            .load_translation_profile("ds")
            .unwrap()
            .unwrap()
            .credential_id
            .as_deref(),
        Some(cid_v2.as_str())
    );
    assert_eq!(secrets.get(&cid_v2).unwrap().as_deref(), Some(key_v2));

    assert!(runtime
        .save_translation_profile(SaveTranslationProfileInput {
            id: Some("ds".into()),
            name: "DeepSeek".into(),
            base_url: "https://api.deepseek.com/v1/chat/completions".into(),
            model: "deepseek-chat".into(),
            is_local: false,
            api_key: None,
            clear_api_key: true,
        })
        .is_err());
    assert_eq!(
        runtime
            .sqlite
            .load_translation_profile("ds")
            .unwrap()
            .unwrap()
            .credential_id
            .as_deref(),
        Some(cid_v2.as_str())
    );
    assert_eq!(secrets.get(&cid_v2).unwrap().as_deref(), Some(key_v2));
    conn.execute_batch("DROP TRIGGER fail_profile_insert;")
        .unwrap();

    // (c) delete_translation_profile keeps SQLite row when SecretStore::delete fails; succeeds on retry.
    secrets
        .fail_delete
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(runtime.delete_translation_profile("ds").is_err());
    assert!(runtime
        .sqlite
        .load_translation_profile("ds")
        .unwrap()
        .is_some());
    assert_eq!(secrets.get(&cid_v2).unwrap().as_deref(), Some(key_v2));

    secrets
        .fail_delete
        .store(false, std::sync::atomic::Ordering::SeqCst);
    assert!(runtime.delete_translation_profile("ds").unwrap());
    assert!(runtime
        .sqlite
        .load_translation_profile("ds")
        .unwrap()
        .is_none());
    assert_eq!(secrets.get(&cid_v2).unwrap(), None);
}

#[tokio::test]
async fn m3b_major1_app_runtime_resume_rejects_video_plus_subtitle_job_and_preserves_checkpoint() {
    let py = env::var_os("HINOMO_PYTHON")
        .map(PathBuf::from)
        .unwrap_or_else(|| "python".into());
    let py_ok = std::process::Command::new(&py)
        .args(["-c", "import av, cv2, numpy"])
        .output()
        .is_ok_and(|o| o.status.success());
    let ff_ok = std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success());
    assert!(
        py_ok && ff_ok,
        "requires ffmpeg and HINOMO_PYTHON with av, cv2, numpy"
    );

    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("app_major1.mp4");
    let output_dir = dir.path().join("outputs");
    fs::create_dir(&output_dir).unwrap();
    make_m3b_av_source(&source, 3);

    let engines_dir = test_engines_dir();
    let mut overrides = HashMap::new();
    overrides.insert(
        WATERMARK_LAMA_ENGINE_ID.to_owned(),
        EngineCommand {
            env: Default::default(),
            program: py.clone(),
            args: vec![engines_dir
                .join("watermark-lama/entrypoint.py")
                .into_os_string()],
        },
    );
    overrides.insert(
        MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID.to_owned(),
        EngineCommand {
            env: Default::default(),
            program: py.clone(),
            args: vec![engines_dir
                .join("mosaic-kukkiri-kiyo-v4/entrypoint.py")
                .into_os_string()],
        },
    );
    overrides.insert(
        STT_KOTOBA_WHISPER_ENGINE_ID.to_owned(),
        EngineCommand {
            env: Default::default(),
            program: py,
            args: vec![engines_dir
                .join("stt-kotoba-whisper/entrypoint.py")
                .into_os_string()],
        },
    );

    let runtime = AppRuntime::new_with_services(
        dir.path().join("data"),
        engines_dir,
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
        Arc::new(MemorySecretStore::default()),
        Arc::new(DisabledTranslationTransport),
    )
    .unwrap()
    .with_engine_command_overrides(overrides);

    let (tx, mut rx) = mpsc::unbounded_channel();
    let submitted = runtime
        .submit_job(
            SubmitJobInput {
                checkpoint_mode: Default::default(),
                source_path: source,
                output_directory: output_dir,
                clip_range: Some(ClipRangeInput {
                    start_ms: 0,
                    end_ms: 1200,
                }),
                stages: vec![
                    VideoStageInput::WatermarkRemoval {
                        allow_download: true,
                        keep_zones: Default::default(),
                        auto_detect: Default::default(),
                        neighbor_length: Default::default(),
                        ref_stride: Default::default(),
                        subvideo_length: Default::default(),
                        raft_iter: Default::default(),
                        mask_dilation: Default::default(),
                        fp16: Default::default(),
                        engine_id: WATERMARK_LAMA_ENGINE_ID.into(),
                        mask_regions: vec![[0.5, 0.5, 0.3, 0.2]],
                        crop_padding: Some(16),
                        chunk_frames: None,
                        max_img_size: None,
                        num_inference_steps: None,
                        model_path: None,
                        dry_run_inpaint: true,
                    },
                    VideoStageInput::MosaicRestoration {
                        engine_id: MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID.into(),
                        model: Some("kiyo-v4".into()),
                        sensitivity: Some("high".into()),
                        staged_mode: None,
                        staged_passes: None,
                        min_free_vram_mb: None,
                        skip_check: false,
                        allow_download: true,
                        dry_run_restore: false,
                    },
                ],
                hardware_tier: None,
                mask_regions: vec![[0.5, 0.5, 0.3, 0.2]],
                crop_padding: 16,
                codec: NvencCodec::Hevc,
                private_mode: false,
                dry_run_inpaint: true,
                subtitle: Some(SubtitleJobInput {
                    stt_engine_id: STT_KOTOBA_WHISPER_ENGINE_ID.into(),
                    source_language: "ja".into(),
                    target_language: "ko".into(),
                    dry_run_stt: true,
                    remote_profile_id: None,
                    local_profile_id: None,
                    local_only: false,
                    local_required_vram_mb: 0,
                    dictionary_name: None,
                    write_srt: true,
                    dual_subtitles: true,
                    soft_mux: true,
                    approve_private_remote: false,
                    approved_private_remote_origin: None,
                    private_remote_approval_id: None,
                    chunk_lines: None,
                }),
            },
            move |event| {
                let _ = tx.send(event);
            },
        )
        .unwrap();

    let mut terminal = None;
    while let Some(event) = tokio::time::timeout(Duration::from_secs(60), rx.recv())
        .await
        .unwrap()
    {
        if event.state != "running" {
            terminal = Some(event);
            break;
        }
    }
    let terminal = terminal.expect("missing terminal event");
    assert_eq!(terminal.state, "failed");
    assert!(!terminal.resumable);

    let cp_before = runtime.sqlite.checkpoints(&submitted.id).unwrap();
    assert_eq!(cp_before.len(), 1);
    assert_eq!(cp_before[0].stage_id, "watermark-removal");

    let listed = runtime
        .list_jobs()
        .unwrap()
        .into_iter()
        .find(|j| j.id == submitted.id)
        .unwrap();
    assert!(!listed.resumable);

    let err = runtime.resume_job(&submitted.id, |_| {}).unwrap_err();
    assert!(err.contains("not resumable"), "unexpected error: {err}");
    assert_eq!(
        runtime.sqlite.checkpoints(&submitted.id).unwrap(),
        cp_before
    );
}

#[tokio::test]
async fn m4_detect_hardware_tier_returns_all_nine_video_engine_presets() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = AppRuntime::new(
        dir.path().join("data"),
        test_engines_dir(),
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
    )
    .unwrap();
    let detected = runtime.detect_hardware_tier().await;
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
        assert!(
            detected.recommended_params.contains_key(engine_id),
            "missing preset for {engine_id}"
        );
        assert!(
            !detected.recommended_params[engine_id].is_empty(),
            "empty preset for {engine_id}"
        );
    }
    assert_eq!(
        detected.recommended_params[WATERMARK_DIFFUERASER_ENGINE_ID]["chunk_frames"],
        16
    );
    assert_eq!(
        detected.recommended_params[MOSAIC_KUKKIRI_LTX_ENGINE_ID]["model"],
        "kiyo-ltx-v1.2"
    );
    assert_eq!(
        detected.recommended_params[UPSCALE_SEEDVR2_7B_ENGINE_ID]["blocks_to_swap"],
        16
    );
}

#[test]
fn m4_build_stage_specs_validates_diffusion_engines_and_4n_plus_1_batch_size() {
    let dir = tempfile::tempdir().unwrap();
    let engines_dir = test_engines_dir();
    let py = python_for_tests();
    let mut overrides = HashMap::new();
    for id in [
        WATERMARK_DIFFUERASER_ENGINE_ID,
        MOSAIC_KUKKIRI_LTX_ENGINE_ID,
        UPSCALE_SEEDVR2_3B_ENGINE_ID,
        UPSCALE_SEEDVR2_7B_ENGINE_ID,
    ] {
        overrides.insert(
            id.to_owned(),
            EngineCommand {
                env: Default::default(),
                program: py.clone(),
                args: vec![engines_dir.join(id).join("entrypoint.py").into_os_string()],
            },
        );
    }
    let runtime = AppRuntime::new(
        dir.path().join("data"),
        engines_dir,
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
    )
    .unwrap()
    .with_engine_command_overrides(overrides);

    let base_input = |stages: Vec<VideoStageInput>| SubmitJobInput {
        checkpoint_mode: Default::default(),
        source_path: dir.path().join("src.mp4"),
        output_directory: dir.path().join("out"),
        clip_range: None,
        stages,
        hardware_tier: Some(HardwareTier::Gb16),
        mask_regions: Vec::new(),
        crop_padding: 64,
        codec: NvencCodec::Hevc,
        private_mode: false,
        dry_run_inpaint: false,
        subtitle: None,
    };

    let (_, specs_3b) = runtime
        .build_stage_specs(&base_input(vec![
            VideoStageInput::WatermarkRemoval {
                allow_download: true,
                keep_zones: Default::default(),
                auto_detect: Default::default(),
                neighbor_length: Default::default(),
                ref_stride: Default::default(),
                subvideo_length: Default::default(),
                raft_iter: Default::default(),
                mask_dilation: Default::default(),
                fp16: Default::default(),
                engine_id: WATERMARK_DIFFUERASER_ENGINE_ID.into(),
                mask_regions: vec![[0.1, 0.1, 0.2, 0.2]],
                crop_padding: Some(32),
                chunk_frames: Some(12),
                max_img_size: Some(720),
                num_inference_steps: Some(4),
                model_path: None,
                dry_run_inpaint: true,
            },
            VideoStageInput::MosaicRestoration {
                engine_id: MOSAIC_KUKKIRI_LTX_ENGINE_ID.into(),
                model: None,
                sensitivity: Some("medium".into()),
                staged_mode: Some("staged".into()),
                staged_passes: Some(3),
                min_free_vram_mb: Some(7680),
                skip_check: true,
                allow_download: true,
                dry_run_restore: true,
            },
            VideoStageInput::Upscaling {
                mode: Default::default(),
                sparse_ratio: Default::default(),
                local_range: Default::default(),
                color_fix: Default::default(),
                engine_id: UPSCALE_SEEDVR2_3B_ENGINE_ID.into(),
                scale: Some(2.0),
                output_size: None,
                tile_size: None,
                tile_overlap: None,
                precision: Some("fp8".into()),
                attention: Some("sdpa".into()),
                color_correction: Some("lab".into()),
                vae_encode_tile_size: Some(512),
                vae_decode_tile_size: Some(512),
                vae_overlap: Some(64),
                batch_size: Some(5),
                blocks_to_swap: Some(0),
                model_path: None,
                dry_run_upscale: true,
            },
        ]))
        .unwrap();
    assert_eq!(
        specs_3b[0].artifact_name,
        Some(PathBuf::from("watermark-diffueraser.mkv"))
    );
    assert_eq!(
        specs_3b[1].artifact_name,
        Some(PathBuf::from("mosaic-kukkiri-kiyo-ltx-v12.mkv"))
    );
    assert_eq!(specs_3b[1].params["model"], "kiyo-ltx-v1.2");
    assert_eq!(specs_3b[1].params["skip_check"], true);
    assert_eq!(
        specs_3b[2].artifact_name,
        Some(PathBuf::from("upscale-seedvr2-3b.mkv"))
    );

    let (_, specs_7b) = runtime
        .build_stage_specs(&base_input(vec![VideoStageInput::Upscaling {
            mode: Default::default(),
            sparse_ratio: Default::default(),
            local_range: Default::default(),
            color_fix: Default::default(),
            engine_id: UPSCALE_SEEDVR2_7B_ENGINE_ID.into(),
            scale: Some(2.0),
            output_size: None,
            tile_size: None,
            tile_overlap: None,
            precision: None,
            attention: None,
            color_correction: None,
            vae_encode_tile_size: Some(512),
            vae_decode_tile_size: Some(512),
            vae_overlap: Some(64),
            batch_size: Some(1),
            blocks_to_swap: Some(16),
            model_path: None,
            dry_run_upscale: true,
        }]))
        .unwrap();
    assert_eq!(
        specs_7b[0].artifact_name,
        Some(PathBuf::from("upscale-seedvr2-7b.mkv"))
    );

    // Reject invalid 4n+1 batch sizes for both SeedVR2 3B and 7B.
    for engine_id in [UPSCALE_SEEDVR2_3B_ENGINE_ID, UPSCALE_SEEDVR2_7B_ENGINE_ID] {
        let err = runtime
            .build_stage_specs(&base_input(vec![VideoStageInput::Upscaling {
                mode: Default::default(),
                sparse_ratio: Default::default(),
                local_range: Default::default(),
                color_fix: Default::default(),
                engine_id: engine_id.into(),
                scale: Some(2.0),
                output_size: None,
                tile_size: None,
                tile_overlap: None,
                precision: None,
                attention: None,
                color_correction: None,
                vae_encode_tile_size: Some(512),
                vae_decode_tile_size: Some(512),
                vae_overlap: Some(64),
                batch_size: Some(4),
                blocks_to_swap: Some(0),
                model_path: None,
                dry_run_upscale: true,
            }]))
            .unwrap_err();
        assert!(err.contains("4n+1"), "expected 4n+1 error, got: {err}");
    }

    // Legacy JSON payloads without new optional fields still deserialize cleanly.
    let legacy: VideoStageInput = serde_json::from_str(
        r#"{"stage":"upscaling","engine_id":"upscale-tspan","scale":2,"dry_run_upscale":true}"#,
    )
    .unwrap();
    assert!(matches!(legacy, VideoStageInput::Upscaling { .. }));
    let legacy_mosaic: VideoStageInput = serde_json::from_str(
            r#"{"stage":"mosaic_restoration","engine_id":"mosaic-kukkiri-kiyo-v4","dry_run_restore":true}"#,
        )
        .unwrap();
    assert!(matches!(
        legacy_mosaic,
        VideoStageInput::MosaicRestoration {
            skip_check: false,
            allow_download: true,
            ..
        }
    ));
}

#[tokio::test]
async fn m4_submit_job_dry_run_e2e_diffueraser_ltx_seedvr2() {
    if !lama_deps_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("m4_source.mp4");
    let output_dir = dir.path().join("outputs");
    fs::create_dir(&output_dir).unwrap();
    make_test_video(&source, 1);

    let engines_dir = test_engines_dir();
    let py = python_for_tests();
    let mut overrides = HashMap::new();
    for id in [
        WATERMARK_DIFFUERASER_ENGINE_ID,
        MOSAIC_KUKKIRI_LTX_ENGINE_ID,
        UPSCALE_SEEDVR2_3B_ENGINE_ID,
        UPSCALE_SEEDVR2_7B_ENGINE_ID,
    ] {
        overrides.insert(
            id.to_owned(),
            EngineCommand {
                env: Default::default(),
                program: py.clone(),
                args: vec![engines_dir.join(id).join("entrypoint.py").into_os_string()],
            },
        );
    }
    let runtime = AppRuntime::new(
        dir.path().join("data"),
        engines_dir,
        Arc::new(ReadyGpu),
        Arc::new(StubUv),
        MediaTools::default(),
        None,
    )
    .unwrap()
    .with_engine_command_overrides(overrides);

    let (tx, mut rx) = mpsc::unbounded_channel();
    runtime
        .submit_job(
            SubmitJobInput {
                checkpoint_mode: Default::default(),
                source_path: source,
                output_directory: output_dir,
                clip_range: Some(ClipRangeInput {
                    start_ms: 0,
                    end_ms: 600,
                }),
                stages: vec![
                    VideoStageInput::WatermarkRemoval {
                        allow_download: true,
                        keep_zones: Default::default(),
                        auto_detect: Default::default(),
                        neighbor_length: Default::default(),
                        ref_stride: Default::default(),
                        subvideo_length: Default::default(),
                        raft_iter: Default::default(),
                        mask_dilation: Default::default(),
                        fp16: Default::default(),
                        engine_id: WATERMARK_DIFFUERASER_ENGINE_ID.into(),
                        mask_regions: vec![[0.5, 0.5, 0.3, 0.2]],
                        crop_padding: Some(16),
                        chunk_frames: Some(4),
                        max_img_size: Some(512),
                        num_inference_steps: Some(2),
                        model_path: None,
                        dry_run_inpaint: true,
                    },
                    VideoStageInput::MosaicRestoration {
                        engine_id: MOSAIC_KUKKIRI_LTX_ENGINE_ID.into(),
                        model: Some("kiyo-ltx-v1.2".into()),
                        sensitivity: Some("high".into()),
                        staged_mode: Some("staged".into()),
                        staged_passes: Some(3),
                        min_free_vram_mb: Some(7680),
                        skip_check: true,
                        allow_download: true,
                        dry_run_restore: true,
                    },
                    VideoStageInput::Upscaling {
                        mode: Default::default(),
                        sparse_ratio: Default::default(),
                        local_range: Default::default(),
                        color_fix: Default::default(),
                        engine_id: UPSCALE_SEEDVR2_3B_ENGINE_ID.into(),
                        scale: Some(2.0),
                        output_size: None,
                        tile_size: None,
                        tile_overlap: None,
                        precision: Some("fp8".into()),
                        attention: Some("sdpa".into()),
                        color_correction: Some("lab".into()),
                        vae_encode_tile_size: Some(512),
                        vae_decode_tile_size: Some(512),
                        vae_overlap: Some(64),
                        batch_size: Some(5),
                        blocks_to_swap: Some(0),
                        model_path: None,
                        dry_run_upscale: true,
                    },
                ],
                hardware_tier: Some(HardwareTier::Gb16),
                mask_regions: Vec::new(),
                crop_padding: 64,
                codec: NvencCodec::Hevc,
                private_mode: false,
                dry_run_inpaint: false,
                subtitle: None,
            },
            move |event| {
                let _ = tx.send(event);
            },
        )
        .unwrap();

    let mut terminal = None;
    while let Some(event) = tokio::time::timeout(Duration::from_secs(60), rx.recv())
        .await
        .expect("timed out waiting for M4 dry-run E2E job")
    {
        if event.state != "running" {
            terminal = Some(event);
            break;
        }
    }
    let terminal = terminal.expect("missing terminal event");
    assert_eq!(terminal.state, "completed", "{terminal:?}");
    let info = MediaTools::default()
        .probe(&terminal.outputs[0].path)
        .unwrap();
    assert_eq!((info.width, info.height), (320, 240));
    assert_eq!(info.audio_codecs, vec!["aac"]);
}

#[test]
fn update_reservation_excludes_work_and_power() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = test_runtime(dir.path());
    let work = runtime.begin_protected_work().unwrap();
    assert!(runtime.reserve_update().is_err());
    drop(work);
    *runtime.lock_power().unwrap() =
        PowerState::Countdown(tokio_util::sync::CancellationToken::new());
    assert!(runtime.reserve_update().is_err());
    *runtime.lock_power().unwrap() = PowerState::Idle;
    let update = runtime.reserve_update().unwrap();
    assert!(runtime.reserve_update().is_err());
    assert!(runtime.reserve_job_start().is_err());
    assert!(runtime.begin_protected_work().is_err());
    drop(update);
    assert!(runtime.reserve_job_start().is_ok());
}

mod apple_subtitles;
