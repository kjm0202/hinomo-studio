use async_trait::async_trait;
use hinomo_core::domain::{CheckpointMode, HardwareTier};
use hinomo_desktop::operations::OperationState;
use hinomo_desktop::runtime::{AppRuntime, PreviewSampleInput, SubmitJobInput, VideoStageInput};
use hinomo_media::{MediaTools, NvencCodec};
use hinomo_runtime::{
    catalog::EngineCatalog,
    installer::{EngineInstaller, EnginePaths, InstallPhase, InstallerError, UvProvider},
    supervisor::{EngineCommand, GpuMonitor, RecoveryError},
};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};

struct ReadyGpu;
#[async_trait]
impl GpuMonitor for ReadyGpu {
    async fn available_vram_mb(&self) -> Result<u64, RecoveryError> {
        Ok(16384)
    }
}

struct MissingUv(PathBuf);
#[async_trait]
impl UvProvider for MissingUv {
    fn find_on_path(&self) -> Option<PathBuf> {
        Some(self.0.clone())
    }
    async fn download(&self, _: &Path) -> Result<(), InstallerError> {
        panic!("unexpected download")
    }
}

fn engines() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../engines")
        .canonicalize()
        .unwrap()
}

fn runtime(root: &Path) -> AppRuntime {
    let command = EngineCommand {
        env: Default::default(),
        program: std::env::var_os("HINOMO_PYTHON")
            .unwrap_or_else(|| "python".into())
            .into(),
        args: vec![engines()
            .join("watermark-lama/entrypoint.py")
            .into_os_string()],
    };
    AppRuntime::new(
        root.join("data"),
        engines(),
        Arc::new(ReadyGpu),
        Arc::new(MissingUv(root.join("missing-uv"))),
        MediaTools::default(),
        Some(command),
    )
    .unwrap()
}

#[test]
fn submit_and_preview_accept_desktop_payloads() {
    let stage = json!({"stage":"watermark_removal","engine_id":"watermark-lama","chunk_frames":7});
    let input: SubmitJobInput = serde_json::from_value(json!({
        "source_path": "movie.mp4", "output_directory": "out",
        "clip_range": {"start_ms": 12, "end_ms": 900},
        "stages": [stage], "checkpoint_mode": "near_lossless_nvenc", "hardware_tier": "gb16",
        "private_mode": true, "dry_run_inpaint": true, "codec": "h264", "crop_padding": 17,
        "mask_regions": [[0.5, 0.5, 0.2, 0.3]],
        "subtitle": {
            "stt_engine_id": "stt-whisperx", "target_language": "en", "dual_subtitles": true
        }
    }))
    .unwrap();
    assert_eq!(input.source_path, Path::new("movie.mp4"));
    assert_eq!(input.output_directory, Path::new("out"));
    let clip = input.clip_range.unwrap();
    assert_eq!((clip.start_ms, clip.end_ms), (12, 900));
    assert_eq!(input.checkpoint_mode, CheckpointMode::NearLosslessNvenc);
    assert_eq!(input.hardware_tier, Some(HardwareTier::Gb16));
    assert_eq!(input.codec, NvencCodec::H264);
    assert_eq!(input.crop_padding, 17);
    assert_eq!(input.mask_regions, [[0.5, 0.5, 0.2, 0.3]]);
    assert!(input.private_mode && input.dry_run_inpaint);
    assert!(matches!(
        &input.stages[..],
        [VideoStageInput::WatermarkRemoval { engine_id, chunk_frames: Some(7), .. }]
            if engine_id == "watermark-lama"
    ));
    let subtitle = input.subtitle.unwrap();
    assert_eq!(subtitle.stt_engine_id, "stt-whisperx");
    assert!(subtitle.dual_subtitles && subtitle.target_language == "en");

    let preview: PreviewSampleInput = serde_json::from_value(json!({
        "source_path":"movie.mp4","start_ms":100,"end_ms":600,"frame_samples":5,
        "private_mode":true,"dry_run_inpaint":true,"stages":[stage],"hardware_tier":"gb12",
        "mask_regions":[[0.2,0.3,0.4,0.5]],"crop_padding":23
    }))
    .unwrap();
    assert_eq!(preview.source_path, input.source_path);
    assert_eq!(
        (preview.start_ms, preview.end_ms, preview.frame_samples),
        (100, 600, 5)
    );
    assert!(preview.private_mode && preview.dry_run_inpaint);
    assert_eq!(preview.hardware_tier, Some(HardwareTier::Gb12));
    assert_eq!(preview.mask_regions, [[0.2, 0.3, 0.4, 0.5]]);
    assert_eq!(preview.crop_padding, 23);
    assert!(matches!(
        &preview.stages[..],
        [VideoStageInput::WatermarkRemoval { .. }]
    ));
}

#[tokio::test]
async fn legacy_install_upgrades_to_v2_and_survives_failed_source_refresh() {
    if std::env::var_os("HINOMO_PROPAINTERX_DIR").is_some() {
        let status = Command::new(std::env::current_exe().unwrap())
            .env_remove("HINOMO_PROPAINTERX_DIR")
            .args([
                "--exact",
                "legacy_install_upgrades_to_v2_and_survives_failed_source_refresh",
            ])
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data/engines-env");
    let installer = EngineInstaller::new(
        &data,
        engines(),
        EngineCatalog::builtin().unwrap(),
        Arc::new(MissingUv(root.path().join("missing-uv"))),
    );
    let id = "watermark-propainterx";
    let external = root.path().join("checkout");
    fs::create_dir(&external).unwrap();
    let entry = external.join("inference_propainter.py");
    fs::write(&entry, b"external").unwrap();
    installer
        .save_paths(
            id,
            EnginePaths {
                external_source_dir: Some(external.clone()),
                ..Default::default()
            },
        )
        .unwrap();
    let directory = data.join("envs").join(id);
    let relative = if cfg!(windows) {
        ".venv/Scripts/python.exe"
    } else {
        ".venv/bin/python"
    };
    let python = directory.join(relative);
    fs::create_dir_all(python.parent().unwrap()).unwrap();
    fs::write(&python, b"working environment").unwrap();
    let marker = directory.join(".hinomo-installed.json");
    let mut legacy = json!({
        "engine_id": id, "version": "1", "installed_at_unix_secs": 1,
        "accepted_license": true, "python_relative": relative, "python_absolute": python
    });
    fs::write(&marker, legacy.to_string()).unwrap();
    assert!(installer.status(id).unwrap().installed);
    legacy["schema_version"] = json!(1);
    fs::write(&marker, legacy.to_string()).unwrap();
    assert_eq!(
        installer.resolve_engine_command(id).unwrap().program,
        python
    );
    assert!(installer.install(id, true, |_| {}).await.unwrap().installed);
    let upgraded = fs::read(&marker).unwrap();
    let v2: Value = serde_json::from_slice(&upgraded).unwrap();
    assert_eq!(v2["schema_version"], 2);
    assert_eq!(v2["source_origin"], "external");
    assert_eq!(v2["verification_status"], "unverified");
    let detached = external.join("offline.py");
    fs::rename(&entry, &detached).unwrap();
    assert!(matches!(
        installer.install(id, true, |_| {}).await,
        Err(InstallerError::EngineSourceMissing(
            "inference_propainter.py"
        ))
    ));
    assert_eq!(fs::read(&detached).unwrap(), b"external");
    fs::rename(&detached, &entry).unwrap();
    let mut phases = Vec::new();
    let error = installer
        .install("watermark-lama", true, |p| phases.push(p.phase))
        .await
        .unwrap_err();
    assert!(
        matches!(error, InstallerError::Io(ref err) if err.kind() == std::io::ErrorKind::NotFound),
        "{error:?}"
    );
    assert!(phases.contains(&InstallPhase::CreatingEnvironment));
    assert!(!data.join("envs/watermark-lama").exists());
    assert_eq!(fs::read(&marker).unwrap(), upgraded);
    assert_eq!(fs::read(&python).unwrap(), b"working environment");
    assert_eq!(fs::read(&entry).unwrap(), b"external");
    assert_eq!(
        installer.resolve_engine_command(id).unwrap().program,
        python
    );
}

const SOURCE_DIR: &str = "confidential-folder";
const SOURCE_NAME: &str = "sensitive-recording";

fn assert_anonymous(bytes: &[u8]) {
    for token in [SOURCE_DIR, SOURCE_NAME] {
        assert!(
            !bytes
                .windows(token.len())
                .any(|window| window == token.as_bytes()),
            "source identifier leaked"
        );
    }
}

fn check_persisted_files(directory: &Path) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        assert_anonymous(path.to_string_lossy().as_bytes());
        if path.is_dir() {
            check_persisted_files(&path);
        } else {
            assert_anonymous(&fs::read(path).unwrap());
        }
    }
}

#[test]
fn recovery_lists_only_anonymous_progress_and_discards_only_the_session() {
    let root = tempfile::tempdir().unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let source = root.path().join(format!("{SOURCE_NAME}.mp4"));
    fs::write(&source, b"original").unwrap();
    let session = root.path().join("data/private").join(&id);
    let parts = session.join("attempt/.kukkiri-ltx-old/restored.mp4.kukkiri-job");
    fs::create_dir_all(&parts).unwrap();
    fs::write(
        session.join(".hinomo-private-session"),
        b"hinomo-private-session-v1\n",
    )
    .unwrap();
    fs::write(session.join(".active"), []).unwrap();
    let job = json!({
        "identity": {
            "source": source,
            "config": {"version": "ltx-v1.2", "sensitivity": "high", "codec": "hevc"}
        },
        "parts": [[0, 10], [10, 20]]
    });
    fs::write(parts.join("job.json"), job.to_string()).unwrap();
    fs::write(parts.join("part000.json"), br#"{"output_bytes":4}"#).unwrap();
    fs::write(parts.join("part000.hevc"), b"data").unwrap();
    let app = runtime(root.path());
    let sessions = app.list_recoverable_private_sessions().unwrap();
    assert_eq!(sessions.len(), 1);
    let view = &sessions[0];
    assert!(view.total_bytes > 4 && view.updated_epoch_s > 0);
    assert_eq!(
        serde_json::to_value(view).unwrap(),
        json!({
            "session_id":id,"kind":"kukkiri_parts","completed_parts":1,"total_parts":2,
            "total_bytes":view.total_bytes,"updated_epoch_s":view.updated_epoch_s,
            "can_resume":true,"model_label":"kiyo-ltx-v1.2"
        })
    );
    assert!(app
        .discard_private_recovery_session(&format!("../{id}"))
        .is_err());
    assert!(app.discard_private_recovery_session(&id).unwrap());
    assert!(!session.exists());
    assert!(!app.discard_private_recovery_session(&id).unwrap());
    assert_eq!(fs::read(source).unwrap(), b"original");
    drop(app);
    check_persisted_files(&root.path().join("data"));
}

#[tokio::test]
async fn private_completion_and_cancellation_keep_summary_events_and_storage_anonymous() {
    verify_private_events(|_, _| {}).await;
}

#[cfg(windows)]
#[tokio::test]
async fn private_ipc_contract_with_software_hevc() {
    verify_private_events(|app, root| {
        let encoder = root.join("encode.cmd");
        let python = std::env::var_os("HINOMO_PYTHON").unwrap_or_else(|| "python".into());
        fs::write(
            &encoder,
            format!(
                "@echo off\r\n\"{}\" -c \"import subprocess,sys; a=sys.argv[1:]; a=['libx265' if v=='hevc_nvenc' else v for v in a]; sys.exit(subprocess.call(['ffmpeg',*a]))\" %*\r\n",
                Path::new(&python).display()
            ),
        )
        .unwrap();
        app.set_media_tools(MediaTools::new(encoder, "ffprobe"));
    })
    .await;
}

async fn verify_private_events(configure: impl Fn(&AppRuntime, &Path)) {
    for cancel in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let source_dir = root.path().join(SOURCE_DIR);
        fs::create_dir(&source_dir).unwrap();
        let source = source_dir.join(format!("{SOURCE_NAME}.mp4"));
        let out = root.path().join("out");
        fs::create_dir(&out).unwrap();
        let generated = Command::new("ffmpeg")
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
                if cancel { "30" } else { "1" },
                "-c:v",
                "libx264",
            ])
            .arg(&source)
            .output()
            .unwrap();
        assert!(generated.status.success(), "{generated:?}");
        let app = runtime(root.path());
        configure(&app, root.path());
        let input = serde_json::from_value(json!({
            "source_path":source,"output_directory":out,"private_mode":true,
            "mask_regions":[[0.5,0.5,0.3,0.2]],"dry_run_inpaint":true
        }))
        .unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let initial = app.submit_job(input, move |e| tx.send(e).unwrap()).unwrap();
        assert_eq!(
            serde_json::to_value(&initial).unwrap(),
            json!({
                "id":initial.id,"source_media":"[private]","output_directory":out,"state":"running","phase":"queued",
                "completed":0,"total":1,"message":null,"outputs":[],"untranslated_count":0,"private_mode":true,
                "codec":if cfg!(target_os = "macos") { "h264" } else { "hevc" },"failure":null,"stage_order":["watermark_removal"],"completed_stages":[],"resumable":false,"run_generation":1
            })
        );
        let mut requested = false;
        let mut events = Vec::new();
        tokio::time::timeout(Duration::from_secs(60), async {
            while let Some(event) = rx.recv().await {
                assert_eq!(event.job_id, initial.id);
                assert!(event.private_mode);
                assert_anonymous(&serde_json::to_vec(&event).unwrap());
                if cancel && !requested && event.state == "running" && event.completed > 0 {
                    assert!(app.cancel_job(&initial.id).unwrap());
                    requested = true;
                }
                events.push(event);
            }
        })
        .await
        .unwrap();
        assert_eq!(requested, cancel);
        assert!(events.len() >= 2);
        let (terminal, running) = events.split_last().unwrap();
        assert!(running.iter().all(|e| e.state == "running"));
        let (state, failure) = if cancel {
            ("cancelled", Some("Job cancelled"))
        } else {
            ("completed", None)
        };
        assert_eq!(terminal.state, state, "{terminal:?}");
        assert_eq!(terminal.outputs.len(), usize::from(!cancel));
        for output in &terminal.outputs {
            assert!(output.path.is_file());
            assert_eq!(
                serde_json::to_value(output).unwrap(),
                json!({"kind": "video", "path": output.path})
            );
        }
        assert_eq!(fs::read_dir(&out).unwrap().count(), terminal.outputs.len());
        let completed_stages = if cancel {
            json!([])
        } else {
            json!(["watermark_removal"])
        };
        assert_eq!(
            serde_json::to_value(terminal).unwrap(),
            json!({
                "job_id":initial.id,"stage_id":state,"state":state,"phase":state,"completed":1,"total":1,
                "message":null,"outputs":terminal.outputs,"untranslated_count":0,"failure":failure,"private_mode":true,
                "stage_order":["watermark_removal"],"completed_stages":completed_stages,"resumable":false,"run_generation":1
            })
        );
        let jobs = app.list_jobs().unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].state, state);
        assert_anonymous(&serde_json::to_vec(&jobs).unwrap());
        assert_eq!(app.sqlite_job_count().unwrap(), 0);
        assert!(app.list_recoverable_private_sessions().unwrap().is_empty());
        let data = root.path().join("data");
        assert!(data.join("hinomo.sqlite").is_file());
        for entry in fs::read_dir(data.join("private")).unwrap() {
            assert_eq!(entry.unwrap().file_name(), ".workspace-lock");
        }
        drop(app);
        check_persisted_files(&data);
        assert!(runtime(root.path()).list_jobs().unwrap().is_empty());
        check_persisted_files(&data);
        assert!(source.is_file());
    }
}

#[tokio::test]
async fn preview_forwards_download_and_cancels_the_entire_tree() {
    use std::{io::Read, net::TcpListener};
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source.mp4");
    fs::write(&source, b"mock").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let script = r#"
import socket, subprocess, sys, time
sys.path.insert(0, sys.argv[1])
from hinomo_ipc import EngineSession
from cli_progress import parse_cli_progress
session = EngineSession()
session.receive_run()
session.emit("ready")
port = int(sys.argv[2])
parent = socket.create_connection(("127.0.0.1", port))
child = subprocess.Popen([sys.executable, "-c", """
import socket, sys, time
client = socket.create_connection(('127.0.0.1', int(sys.argv[1])))
print('ready', flush=True)
time.sleep(30)
""", str(port)], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE)
assert child.stdout.readline().strip() == b"ready"
done, label = parse_cli_progress("Downloading model.bin: 25%", 10, (0, ""))
session.progress(done, 100, label)
time.sleep(30)
"#;
    let data = root.path().join("data");
    let command = EngineCommand {
        program: std::env::var_os("HINOMO_PYTHON")
            .unwrap_or_else(|| "python".into())
            .into(),
        args: vec![
            "-B".into(),
            "-c".into(),
            script.into(),
            engines().join("sdk").into_os_string(),
            listener.local_addr().unwrap().port().to_string().into(),
        ],
        env: Default::default(),
    };
    let app = AppRuntime::new(
        data.clone(),
        engines(),
        Arc::new(ReadyGpu),
        Arc::new(MissingUv(root.path().join("unused"))),
        MediaTools::default(),
        Some(command),
    )
    .unwrap();
    let input = serde_json::from_value(json!({
        "source_path": source, "start_ms": 0, "end_ms": 1500,
        "mask_regions": [[0.1,0.1,0.3,0.3]]
    }))
    .unwrap();
    let mut events = Vec::new();
    let mut sockets = Vec::new();
    let preview = app.run_preview_sample_with_progress(input, |event| {
        if event.phase == "downloading" && event.state == OperationState::Running {
            assert!(event.message.contains("model.bin"));
            assert_eq!(event.stage.as_deref(), Some("watermark_removal"));
            assert!(app
                .clear_engine_weights("watermark-lama".into())
                .unwrap_err()
                .contains("active"));
            assert!(app.uninstall_engine("watermark-lama").is_err());
            sockets.push(listener.accept().unwrap().0);
            sockets.push(listener.accept().unwrap().0);
            app.cancel_preview_sample().unwrap();
            let snapshot = app.list_active_operations().pop().unwrap();
            assert_eq!(snapshot.state, OperationState::Cancelling);
            assert!(snapshot.revision > event.revision);
        }
        events.push(event);
    });
    let error = tokio::time::timeout(Duration::from_secs(12), preview)
        .await
        .unwrap()
        .unwrap_err();
    assert!(error.contains("cancelled"), "{error}");
    assert_eq!(events.last().unwrap().state, OperationState::Cancelled);
    assert!(events
        .windows(2)
        .all(|pair| pair[0].revision < pair[1].revision));
    assert_eq!(sockets.len(), 2);
    for mut socket in sockets {
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        match socket.read(&mut [0]) {
            Ok(0) => (),
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => (),
            other => panic!("preview process still connected: {other:?}"),
        }
    }
    assert!(app.list_active_operations().is_empty());
    assert!(!fs::read_dir(data.join("private"))
        .unwrap()
        .any(|entry| entry.unwrap().path().is_dir()));
}

#[tokio::test]
async fn active_install_blocks_clear_and_cancels_before_provisioning() {
    let root = tempfile::tempdir().unwrap();
    let app = runtime(root.path());
    let id = "watermark-lama";
    let result = app
        .install_engine(id.into(), true, |progress| {
            let snapshot = app.list_active_operations().pop().unwrap();
            assert_eq!(snapshot.step_index, progress.step_index);
            assert_eq!(snapshot.step_total, Some(4));
            assert!(app
                .clear_engine_weights(id.into())
                .unwrap_err()
                .contains("active"));
            app.cancel_engine_install(id.into()).unwrap();
            assert_eq!(
                app.list_active_operations()[0].state,
                OperationState::Cancelling
            );
        })
        .await;
    assert!(result.unwrap_err().to_lowercase().contains("cancel"));
    assert!(app.list_active_operations().is_empty());
    assert!(!root
        .path()
        .join("data/engines-env/envs/watermark-lama")
        .exists());
}

#[test]
fn clear_removes_only_managed_weights_and_reports_bytes() {
    let root = tempfile::tempdir().unwrap();
    let app = runtime(root.path());
    let id = "upscale-seedvr2-3b";
    let weight = "ema_vae_fp16.safetensors";
    let managed = root.path().join("data/models").join(id);
    let external = root.path().join("external");
    for dir in [&managed, &external] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(weight), b"weights").unwrap();
    }
    app.save_engine_paths(
        id,
        EnginePaths {
            custom_model_dir: Some(external.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(app.clear_engine_weights(id.into()).is_err());
    assert_eq!(fs::read(external.join(weight)).unwrap(), b"weights");
    app.save_engine_paths(id, EnginePaths::default()).unwrap();
    let item = app
        .list_engines()
        .unwrap()
        .into_iter()
        .find(|e| e.id == id)
        .unwrap();
    assert!(item.weights_managed);
    assert_eq!(item.estimated_runtime_gb, Some(3.0));
    assert_eq!(app.clear_engine_weights(id.into()).unwrap(), 7);
    assert!(!managed.exists());
    assert!(external.join(weight).exists());
}

#[test]
fn open_folder_rejects_unknown_missing_and_injected_targets() {
    let root = tempfile::tempdir().unwrap();
    let app = runtime(root.path());
    for (id, target) in [
        ("unknown", "weights"),
        ("../", "runtime"),
        ("watermark-lama", "runtime"),
        ("watermark-lama", "../weights"),
        ("watermark-lama", "weights /select,"),
    ] {
        assert!(app.open_engine_folder(id.into(), target.into()).is_err());
    }
}
