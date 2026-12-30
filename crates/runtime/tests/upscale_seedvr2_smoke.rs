use async_trait::async_trait;
use hinomo_core::{
    domain::{ClipRange, PrivateMode, SourceMedia},
    ipc::{EngineErrorCode, EventBody, RunSpec},
};
use hinomo_runtime::supervisor::{
    ArtifactValidation, AttemptDisposition, AttemptRequest, EngineCommand, GpuMonitor,
    RecoveryError, Supervisor, SupervisorConfig,
};
use serde_json::{json, Map, Value};
use std::{
    fs,
    num::NonZeroU32,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};
use tokio::{sync::broadcast, time};
use tokio_util::sync::CancellationToken;

struct ReadyGpu;
#[async_trait]
impl GpuMonitor for ReadyGpu {
    async fn available_vram_mb(&self) -> Result<u64, RecoveryError> {
        Ok(24576)
    }
}

fn supervisor() -> Supervisor {
    Supervisor::new(
        Arc::new(ReadyGpu),
        SupervisorConfig {
            cancel_grace: Duration::from_secs(5),
            io_timeout: Duration::from_secs(10),
            recovery_timeout: Duration::from_millis(180),
            recovery_interval: Duration::from_millis(20),
            attempt_timeout: Some(Duration::from_secs(120)),
            stderr_capacity: 16 * 1024,
        },
    )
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

fn engine_command(engine_id: &str) -> EngineCommand {
    EngineCommand {
        env: Default::default(),
        program: python(),
        args: vec![repository_path(&format!("engines/{engine_id}/entrypoint.py")).into_os_string()],
    }
}

fn run_tool(arguments: &[&str]) -> std::process::Output {
    Command::new(python())
        .arg(repository_path("tests/fixtures/lama_video_tool.py"))
        .args(arguments)
        .output()
        .unwrap()
}

fn video_dependencies_available() -> bool {
    video_dependencies::available(false)
}

fn make_source(directory: &Path, frames: u32) -> PathBuf {
    let source = directory.join("source.mkv");
    let output = run_tool(&["make", source.to_str().unwrap(), &frames.to_string()]);
    assert!(output.status.success(), "{output:?}");
    source
}

fn request(
    engine_id: &str,
    work_root: &Path,
    source: &Path,
    output_name: &str,
    clip_range: Option<ClipRange>,
    params: Value,
) -> AttemptRequest {
    AttemptRequest {
        command: engine_command(engine_id),
        job_id: "seedvr2-job".into(),
        stage_id: "upscaling".into(),
        spec: RunSpec {
            engine_id: engine_id.into(),
            attempt: NonZeroU32::MIN,
            source_media: SourceMedia::new(source).unwrap(),
            output_path: output_name.into(),
            clip_range,
            private_mode: PrivateMode(false),
            params: params.as_object().unwrap().clone(),
        },
        work_root: work_root.into(),
        required_vram_mb: if engine_id == "upscale-seedvr2-7b" {
            16384
        } else {
            8192
        },
        validation: ArtifactValidation::NonEmptyFile,
    }
}

fn dry_run_params(scale: u32, batch_size: u32) -> Value {
    json!({
        "scale": scale,
        "precision": "fp8",
        "attention": "sdpa",
        "color_correction": "lab",
        "vae_encode_tile_size": 512,
        "vae_decode_tile_size": 512,
        "vae_overlap": 64,
        "batch_size": batch_size,
        "blocks_to_swap": 0,
        "dry_run_upscale": true
    })
}

fn contains_file(root: &Path, name: &str) -> bool {
    fs::read_dir(root).unwrap().any(|entry| {
        let path = entry.unwrap().path();
        path.file_name().is_some_and(|value| value == name)
            || (path.is_dir() && contains_file(&path, name))
    })
}

fn verify_upscaled_video(
    output: &Path,
    expected_codec: &str,
    expected_width: u32,
    expected_height: u32,
    expected_frames: u32,
) {
    let script = r#"
import av, sys
path, codec, w, h, frames = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4]), int(sys.argv[5])
with av.open(path) as container:
    stream = container.streams.video[0]
    assert stream.codec_context.name == codec, stream.codec_context.name
    assert (stream.codec_context.width, stream.codec_context.height) == (w, h), (stream.codec_context.width, stream.codec_context.height)
    count = sum(1 for _ in container.decode(stream))
assert count == frames, (count, frames)
"#;
    let check = Command::new(python())
        .args([
            "-c",
            script,
            output.to_str().unwrap(),
            expected_codec,
            &expected_width.to_string(),
            &expected_height.to_string(),
            &expected_frames.to_string(),
        ])
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "verification failed: {}",
        String::from_utf8_lossy(&check.stderr)
    );
}

#[tokio::test]
async fn rejects_non_4n_plus_1_batch_size_and_invalid_params() {
    let root = tempfile::tempdir().unwrap();
    let file_source = root.path().join("not-a-video.mkv");
    fs::write(&file_source, b"not a video").unwrap();
    let cases: Vec<(&str, &str, PathBuf, Value)> = vec![
        (
            "upscale-seedvr2-3b",
            "out.mkv",
            file_source.clone(),
            json!({"batch_size": 2, "dry_run_upscale": true}),
        ),
        (
            "upscale-seedvr2-3b",
            "out.mkv",
            file_source.clone(),
            json!({"batch_size": 4, "dry_run_upscale": true}),
        ),
        (
            "upscale-seedvr2-7b",
            "out.mkv",
            file_source.clone(),
            json!({"batch_size": 0, "dry_run_upscale": true}),
        ),
        (
            "upscale-seedvr2-7b",
            "out.mkv",
            file_source.clone(),
            json!({"batch_size": 3, "dry_run_upscale": true}),
        ),
        (
            "upscale-seedvr2-3b",
            "out.mkv",
            file_source.clone(),
            json!({"vae_encode_tile_size": 256, "vae_decode_tile_size": 512, "vae_overlap": 128}),
        ),
        (
            "upscale-seedvr2-3b",
            "out.mkv",
            file_source.clone(),
            json!({"vae_encode_tile_size": 64}),
        ),
        (
            "upscale-seedvr2-3b",
            "out.mkv",
            file_source.clone(),
            json!({"vae_decode_tile_size": 513}),
        ),
        (
            "upscale-seedvr2-7b",
            "out.mkv",
            file_source.clone(),
            json!({"allow_download": 1}),
        ),
        (
            "upscale-seedvr2-3b",
            "out.mkv",
            file_source.clone(),
            json!({"scale": 2.5}),
        ),
        (
            "upscale-seedvr2-3b",
            "out.mkv",
            file_source.clone(),
            json!({"precision": "int4"}),
        ),
        (
            "upscale-seedvr2-3b",
            "out.mkv",
            file_source.clone(),
            json!({"attention": "xformers"}),
        ),
        (
            "upscale-seedvr2-3b",
            "out.mkv",
            file_source.clone(),
            json!({"color_correction": "wavelet"}),
        ),
        (
            "upscale-seedvr2-3b",
            "out.avi",
            file_source.clone(),
            dry_run_params(2, 5),
        ),
        (
            "upscale-seedvr2-3b",
            "out.mkv",
            root.path().to_path_buf(),
            dry_run_params(2, 5),
        ),
    ];
    for (engine_id, output, source, params) in cases {
        let report = supervisor()
            .execute(
                request(
                    engine_id,
                    root.path(),
                    &source,
                    output,
                    None,
                    params.clone(),
                ),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(
            matches!(
                &report.disposition,
                AttemptDisposition::Failed {
                    code: EngineErrorCode::InvalidInput,
                    ..
                }
            ),
            "{engine_id} {params}: {:?}",
            report.disposition
        );
    }
}

#[tokio::test]
async fn native_worker_exit_restarts_once_in_a_clean_directory() {
    if !video_dependencies_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let source = make_source(root.path(), 5);
    let mut req = request(
        "upscale-seedvr2-3b",
        root.path(),
        &source,
        "retry.mkv",
        None,
        dry_run_params(2, 5),
    );
    let launcher = r#"
import os, runpy, sys
from pathlib import Path
sys.path.insert(0, str(Path(sys.argv[1]).parents[1] / 'sdk'))
import hinomo_ipc, seedvr2_runner
out = Path.cwd() / 'retry.mkv'
if os.getenv('HINOMO_SEEDVR2_RETRY_2D') != '1':
    with seedvr2_runner._native_inference_marker({'output': out}, True):
        out.write_bytes(b'partial')
        os._exit(33)
assert not out.exists()
runpy.run_path(sys.argv[1], run_name='__main__')
"#;
    req.command
        .args
        .splice(0..0, ["-c".into(), launcher.into()]);
    let report = supervisor()
        .execute(req, CancellationToken::new())
        .await
        .unwrap();
    assert!(matches!(
        report.disposition,
        AttemptDisposition::Completed(_)
    ));
    assert!(!contains_file(root.path(), ".seedvr2-native-active"));
    let workers: Vec<_> = fs::read_dir(root.path())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir())
        .collect();
    assert_eq!(workers.len(), 2);
    assert_eq!(
        workers
            .iter()
            .filter(|dir| dir.join("retry.mkv").exists())
            .count(),
        1
    );
}

#[tokio::test]
async fn dry_run_upscale_3b_and_7b_write_exact_output_sizes() {
    if !video_dependencies_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    // lama_video_tool creates 160x96 @ 24fps.
    let source = make_source(root.path(), 15);
    let three = "upscale-seedvr2-3b";
    let seven = "upscale-seedvr2-7b";
    let mut fractional = dry_run_params(2, 5);
    fractional["scale"] = json!(1.5);
    let mut custom = dry_run_params(2, 5);
    custom["output_size"] = json!({"width": 272, "height": 164});
    for (engine_id, name, codec, params, expected_w, expected_h) in [
        (three, "s3b_2x.mkv", "ffv1", dry_run_params(2, 5), 320, 192),
        (three, "s3b_2x.mp4", "h264", dry_run_params(2, 5), 320, 192),
        (seven, "s7b_4x.mkv", "ffv1", dry_run_params(4, 1), 640, 384),
        (seven, "s7b_2x.mp4", "h264", dry_run_params(2, 5), 320, 192),
        (three, "s3b_15x.mkv", "ffv1", fractional, 240, 144),
        (seven, "s7b_3x.mp4", "h264", dry_run_params(3, 5), 480, 288),
        (three, "s3b_size.mkv", "ffv1", custom, 272, 164),
    ] {
        let report = supervisor()
            .execute(
                request(engine_id, root.path(), &source, name, None, params),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let AttemptDisposition::Completed(artifact) = &report.disposition else {
            panic!(
                "{engine_id}/{name}: {:?}\n{}",
                report.disposition,
                String::from_utf8_lossy(&report.stderr_tail)
            );
        };
        let progress: Vec<(u64, u64)> = report
            .events
            .iter()
            .filter_map(|event| match &event.body {
                EventBody::Progress { report } => Some((report.completed(), report.total().get())),
                _ => None,
            })
            .collect();
        assert_eq!(progress.last(), Some(&(15, 15)), "{progress:?}");
        assert!(progress.windows(2).all(|pair| pair[0].0 <= pair[1].0));
        verify_upscaled_video(artifact.path(), codec, expected_w, expected_h, 15);
    }
}

#[tokio::test]
async fn dry_run_upscale_honours_clip_range() {
    if !video_dependencies_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let source = make_source(root.path(), 24);
    let clip = Some(ClipRange::new(250, 750).unwrap());
    let report = supervisor()
        .execute(
            request(
                "upscale-seedvr2-3b",
                root.path(),
                &source,
                "clip.mkv",
                clip,
                dry_run_params(2, 5),
            ),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let AttemptDisposition::Completed(artifact) = &report.disposition else {
        panic!("{:?}", report.disposition);
    };
    verify_upscaled_video(artifact.path(), "ffv1", 320, 192, 12);
}

#[tokio::test]
async fn cancel_stops_batch_loop_and_removes_partial_output() {
    if !video_dependencies_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let source = make_source(root.path(), 1500);
    let (events, mut receiver) = broadcast::channel(256);
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let attempt = request(
        "upscale-seedvr2-3b",
        root.path(),
        &source,
        "cancelled.mkv",
        None,
        dry_run_params(2, 5),
    );
    let worker = tokio::spawn(async move {
        supervisor()
            .execute_with_events(attempt, token, Some(events))
            .await
    });
    time::timeout(Duration::from_secs(60), async {
        loop {
            let event = receiver.recv().await.unwrap();
            if let EventBody::Progress { report } = event.body {
                if report.completed() > 0 {
                    break;
                }
            }
        }
    })
    .await
    .unwrap();
    cancel.cancel();
    let report = time::timeout(Duration::from_secs(60), worker)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(report.disposition, AttemptDisposition::Cancelled);
    assert!(report.tree_terminated);
    assert!(report
        .events
        .iter()
        .any(|event| matches!(event.body, EventBody::Cancelled)));
    assert!(!contains_file(root.path(), "cancelled.mkv"));
}

#[tokio::test]
async fn missing_or_corrupt_weights_are_rejected_before_imports() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source.mkv");
    fs::write(&source, b"placeholder").unwrap();
    for engine_id in ["upscale-seedvr2-3b", "upscale-seedvr2-7b"] {
        let models = root.path().join("models").join(engine_id);
        fs::create_dir_all(&models).unwrap();
        for (private, allow) in [(true, true), (false, false)] {
            let mut attempt = request(
                engine_id,
                root.path(),
                &source,
                "out.mkv",
                None,
                json!({"allow_download": allow}),
            );
            attempt.spec.private_mode = PrivateMode(private);
            let entrypoint = attempt.command.args.pop().unwrap();
            attempt.command.args = vec![
                "-S".into(),
                "-c".into(),
                "import os, runpy, sys; os.environ['HINOMO_DATA_DIR'] = sys.argv[1]; runpy.run_path(sys.argv[2], run_name='__main__')".into(),
                root.path().as_os_str().to_owned(),
                entrypoint,
            ];
            let report = supervisor()
                .execute(attempt, CancellationToken::new())
                .await
                .unwrap();
            assert!(
                matches!(
                    report.disposition,
                    AttemptDisposition::Failed {
                        code: EngineErrorCode::ModelMissing,
                        ..
                    }
                ),
                "{engine_id}: {:?}",
                report.disposition
            );
            let name = if engine_id.ends_with("3b") {
                "seedvr2_ema_3b_fp8_e4m3fn.safetensors"
            } else {
                "seedvr2_ema_7b_fp8_e4m3fn_mixed_block35_fp16.safetensors"
            };
            fs::write(models.join(name), b"corrupt").unwrap();
        }
    }
}

#[test]
fn catalog_defaults_match_seedvr2_3b_and_7b_engines() {
    let catalog = hinomo_runtime::catalog::EngineCatalog::builtin().unwrap();
    let s3b = catalog.get("upscale-seedvr2-3b").unwrap();
    assert_eq!(
        s3b.entrypoint.as_deref(),
        Some("engines/upscale-seedvr2-3b/entrypoint.py")
    );
    let d3b: Map<String, Value> = s3b
        .default_params
        .iter()
        .map(|(k, v)| (k.clone(), serde_json::to_value(v).unwrap()))
        .collect();
    assert_eq!(d3b["batch_size"], 5);
    assert_eq!(d3b["blocks_to_swap"], 0);
    assert_eq!(d3b["color_correction"], "lab");
    assert_eq!(d3b["dry_run_upscale"], false);

    let s7b = catalog.get("upscale-seedvr2-7b").unwrap();
    assert_eq!(
        s7b.entrypoint.as_deref(),
        Some("engines/upscale-seedvr2-7b/entrypoint.py")
    );
    let d7b: Map<String, Value> = s7b
        .default_params
        .iter()
        .map(|(k, v)| (k.clone(), serde_json::to_value(v).unwrap()))
        .collect();
    assert_eq!(d7b["batch_size"], 1);
    assert_eq!(d7b["blocks_to_swap"], 16);
    assert_eq!(d7b["color_correction"], "lab");
    assert_eq!(d7b["dry_run_upscale"], false);
}
