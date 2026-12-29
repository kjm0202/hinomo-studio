use async_trait::async_trait;
use hinomo_core::{
    domain::{ClipRange, PrivateMode, SourceMedia},
    ipc::{EngineErrorCode, EventBody, RunSpec},
};
use hinomo_runtime::supervisor::{
    ArtifactValidation, AttemptDisposition, AttemptRequest, EngineCommand, GpuMonitor,
    RecoveryError, Supervisor, SupervisorConfig,
};
use serde_json::{json, Value};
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
        Ok(16384)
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

fn engine_command() -> EngineCommand {
    EngineCommand {
        env: Default::default(),
        program: python(),
        args: vec![repository_path("engines/watermark-propainterx/entrypoint.py").into_os_string()],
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
    work_root: &Path,
    source: &Path,
    output_name: &str,
    clip_range: Option<ClipRange>,
    params: Value,
) -> AttemptRequest {
    AttemptRequest {
        command: engine_command(),
        job_id: "propainterx-job".into(),
        stage_id: "watermark-removal".into(),
        spec: RunSpec {
            engine_id: "watermark-propainterx".into(),
            attempt: NonZeroU32::MIN,
            source_media: SourceMedia::new(source).unwrap(),
            output_path: output_name.into(),
            clip_range,
            private_mode: PrivateMode(false),
            params: params.as_object().unwrap().clone(),
        },
        work_root: work_root.into(),
        required_vram_mb: 12288,
        validation: ArtifactValidation::NonEmptyFile,
    }
}

fn dry_run_params(chunk: u32) -> Value {
    json!({
        "mask_regions": [[0.2, 0.2, 0.3, 0.25]],
        "keep_zones": [[0.25, 0.25, 0.1, 0.1]],
        "subvideo_length": chunk,
        "dry_run_inpaint": true,
        "auto_detect": {
            "enabled": true, "backend": "dry_run", "sample_interval_frames": 4,
            "target_texts": ["stamp"],
            "dry_run_detections": {
                "0": [{"box":[0.55,0.5,0.08,0.1],"text":"stamp"}],
                "4": [{"box":[0.75,0.5,0.08,0.1],"text":"stamp"}]
            }
        }
    })
}

fn contains_file(root: &Path, name: &str) -> bool {
    fs::read_dir(root).unwrap().any(|entry| {
        let path = entry.unwrap().path();
        path.file_name().is_some_and(|value| value == name)
            || (path.is_dir() && contains_file(&path, name))
    })
}

fn verify_output(source: &Path, output: &Path, expected_codec: &str, expected_frames: u32) {
    let script = r#"
import av, numpy, sys
src_path, out_path, codec, frames = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
with av.open(src_path) as s:
    sv = s.streams.video[0]
    src_dims = (sv.codec_context.width, sv.codec_context.height)
    src_frames = [f.to_ndarray(format="rgb24") for f in s.decode(sv)]
    src_frame = src_frames[0]
with av.open(out_path) as o:
    ov = o.streams.video[0]
    assert ov.codec_context.name == codec, ov.codec_context.name
    assert (ov.codec_context.width, ov.codec_context.height) == src_dims
    out_frames = [f.to_ndarray(format="rgb24") for f in o.decode(ov)]
assert len(out_frames) == frames, (len(out_frames), frames)
h, w = src_frame.shape[:2]
diff = numpy.abs(
    src_frame[int(h*0.2):int(h*0.45), int(w*0.2):int(w*0.5)].astype(int)
    - out_frames[0][int(h*0.2):int(h*0.45), int(w*0.2):int(w*0.5)].astype(int)
).mean()
assert diff > 0.1, f"expected ROI to be modified (mean delta {diff})"
for a, b in zip(src_frames, out_frames):
    assert numpy.array_equal(a[24:34,40:56], b[24:34,40:56])
assert numpy.any(src_frames[2][48:57,105:116] != out_frames[2][48:57,105:116])
assert numpy.array_equal(src_frames[2][48:57,88:96], out_frames[2][48:57,88:96])
assert numpy.array_equal(src_frames[5][48:57,105:116], out_frames[5][48:57,105:116])
"#;
    let check = Command::new(python())
        .args([
            "-c",
            script,
            source.to_str().unwrap(),
            output.to_str().unwrap(),
            expected_codec,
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
async fn invalid_input_and_offline_guards_precede_video_decode() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("dummy.mkv");
    fs::write(&source, b"undecodable").unwrap();
    let missing = root.path().join("absent");
    for patch in [
        json!({"mask_regions": []}),
        json!({"mask_regions": [], "auto_detect": {"enabled": false}}),
        json!({"mask_regions": [[0.9,0.2,0.2,0.1]]}),
        json!({"keep_zones": [[0,0,0,1]]}),
        json!({"auto_detect": {"enabled":true,"backend":"unknown"}}),
        json!({"neighbor_length":1}),
        json!({"ref_stride":0}),
        json!({"subvideo_length":0}),
        json!({"raft_iter":false}),
        json!({"crop_padding":-1}),
        json!({"mask_dilation":-1}),
        json!({"fp16":"true"}),
        json!({"model_path":42}),
        json!({"dry_run_inpaint":1}),
        json!({"allow_download":0}),
    ] {
        let mut params = json!({"mask_regions":[[0,0,1,1]]});
        params
            .as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        let report = supervisor()
            .execute(
                request(root.path(), &source, "out.mkv", None, params),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(
            matches!(
                report.disposition,
                AttemptDisposition::Failed {
                    code: EngineErrorCode::InvalidInput,
                    ..
                }
            ),
            "{patch}: {:?}",
            report.disposition
        );
    }
    for private in [true, false] {
        for detection in [true, false] {
            let params = json!({
                "mask_regions":[[0,0,1,1]], "model_path":missing,
                "allow_download":private, "dry_run_inpaint":detection,
                "auto_detect":{"enabled":detection,"backend":"florence2","model_id":missing}
            });
            let mut attempt = request(root.path(), &source, "out.mkv", None, params);
            attempt.spec.private_mode = PrivateMode(private);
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
                "{:?}",
                report.disposition
            );
        }
    }
}

#[tokio::test]
async fn dry_run_inpaint_writes_ffv1_and_mp4_with_chunk_progress() {
    if !video_dependencies_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let source = make_source(root.path(), 20);
    for (name, codec) in [("out.mkv", "ffv1"), ("out.mp4", "h264")] {
        let report = supervisor()
            .execute(
                request(root.path(), &source, name, None, dry_run_params(6)),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let AttemptDisposition::Completed(artifact) = &report.disposition else {
            panic!(
                "{name}: {:?}\n{}",
                report.disposition,
                String::from_utf8_lossy(&report.stderr_tail)
            );
        };
        let progress: Vec<(u64, u64, Option<String>)> = report
            .events
            .iter()
            .filter_map(|event| match &event.body {
                EventBody::Progress { report } => Some((
                    report.completed(),
                    report.total().get(),
                    report.message().map(str::to_owned),
                )),
                _ => None,
            })
            .collect();
        assert_eq!(progress.last().map(|p| (p.0, p.1)), Some((20, 20)));
        assert!(progress.windows(2).all(|pair| pair[0].0 <= pair[1].0));
        assert!(progress
            .iter()
            .any(|p| p.2.as_deref().is_some_and(|m| m.contains("inpaint chunk"))));
        verify_output(&source, artifact.path(), codec, 20);
    }
}

#[tokio::test]
#[ignore = "requires HINOMO_PYTHON with ROCm, local ProPainterX sources and weights"]
async fn real_rocm_reuses_models_across_a_full_chunk_and_a_short_tail() {
    let root = tempfile::tempdir().unwrap();
    let source = make_source(root.path(), 85);
    let mut attempt = request(
        root.path(),
        &source,
        "restored.mkv",
        None,
        json!({
            "mask_regions": [[0.6, 0.7, 0.3, 0.2]],
            "allow_download": false,
            "mask_dilation": 0,
            "subvideo_length": 80
        }),
    );
    attempt
        .command
        .env
        .insert("HINOMO_COMPUTE_BACKEND".into(), "rocm".into());
    let report = supervisor()
        .execute(attempt, CancellationToken::new())
        .await
        .unwrap();
    let AttemptDisposition::Completed(artifact) = &report.disposition else {
        panic!(
            "{:?}\n{}",
            report.disposition,
            String::from_utf8_lossy(&report.stderr_tail)
        );
    };
    let mut transformer = false;
    let mut reused = false;
    let mut complete = false;
    let mut previous = 0;
    for event in &report.events {
        if let EventBody::Progress { report } = &event.body {
            let message = report.message().unwrap_or_default();
            println!("{} / {} {message}", report.completed(), report.total());
            assert!(report.completed() >= previous);
            previous = report.completed();
            if (1..80).contains(&report.completed()) && message.contains("ROCm · transformer ") {
                transformer = true;
            }
            if report.completed() == 80 && message.contains("ROCm · reusing models") {
                reused = true;
            }
            if report.completed() == 85 && report.total().get() == 85 {
                complete = true;
            }
        }
    }
    assert!(transformer && reused && complete);
    let check = run_tool(&[
        "verify",
        source.to_str().unwrap(),
        artifact.path().to_str().unwrap(),
        "0.6",
        "0.7",
        "0.3",
        "0.2",
        "1",
        "ffv1",
        "85",
    ]);
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
}

#[tokio::test]
async fn dry_run_inpaint_honours_clip_range() {
    if !video_dependencies_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let source = make_source(root.path(), 24);
    let clip = Some(ClipRange::new(250, 750).unwrap());
    let report = supervisor()
        .execute(
            request(
                root.path(),
                &source,
                "clip.mkv",
                clip,
                json!({"dry_run_inpaint":true,"auto_detect":{"enabled":true,"backend":"dry_run"}}),
            ),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let AttemptDisposition::Completed(artifact) = &report.disposition else {
        panic!("{:?}", report.disposition);
    };
    let counted = run_tool(&["count", artifact.path().to_str().unwrap()]);
    assert_eq!(String::from_utf8_lossy(&counted.stdout).trim(), "12");
}

#[tokio::test]
async fn cancel_stops_chunk_loop_and_removes_partial_output() {
    if !video_dependencies_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let source = make_source(root.path(), 1500);
    let (events, mut receiver) = broadcast::channel(256);
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let attempt = request(
        root.path(),
        &source,
        "cancelled.mkv",
        None,
        dry_run_params(4),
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
