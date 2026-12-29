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
        args: vec![
            repository_path("engines/mosaic-kukkiri-kiyo-ltx-v12/entrypoint.py").into_os_string(),
        ],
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
        job_id: "kukkiri-ltx-job".into(),
        stage_id: "mosaic-restoration".into(),
        spec: RunSpec {
            engine_id: "mosaic-kukkiri-kiyo-ltx-v12".into(),
            attempt: NonZeroU32::MIN,
            source_media: SourceMedia::new(source).unwrap(),
            output_path: output_name.into(),
            clip_range,
            private_mode: PrivateMode(false),
            params: params.as_object().unwrap().clone(),
        },
        work_root: work_root.into(),
        required_vram_mb: 7680,
        validation: ArtifactValidation::NonEmptyFile,
    }
}

fn dry_run_params(staged_mode: &str) -> Value {
    json!({
        "model": "kiyo-ltx-v1.2",
        "sensitivity": "high",
        "staged_mode": staged_mode,
        "staged_passes": 3,
        "dry_run_restore": true
    })
}

fn contains_file(root: &Path, name: &str) -> bool {
    fs::read_dir(root).unwrap().any(|entry| {
        let path = entry.unwrap().path();
        path.file_name().is_some_and(|value| value == name)
            || (path.is_dir() && contains_file(&path, name))
    })
}

fn verify_restored_video(source: &Path, output: &Path, expected_codec: &str, expected_frames: u32) {
    let script = r#"
import av, numpy, sys
src_path, out_path, codec, frames = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
with av.open(src_path) as s:
    sv = s.streams.video[0]
    src_dims = (sv.codec_context.width, sv.codec_context.height)
    src_frame = next(s.decode(sv)).to_ndarray(format="rgb24")
with av.open(out_path) as o:
    ov = o.streams.video[0]
    assert ov.codec_context.name == codec, ov.codec_context.name
    assert (ov.codec_context.width, ov.codec_context.height) == src_dims
    out_frames = [f.to_ndarray(format="rgb24") for f in o.decode(ov)]
assert len(out_frames) == frames, (len(out_frames), frames)
diff = numpy.abs(src_frame.astype(int) - out_frames[0].astype(int)).mean()
assert diff > 0.1, f"expected restoration filter to modify pixels (mean delta {diff})"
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
async fn invalid_payloads_are_rejected_with_invalid_input() {
    let root = tempfile::tempdir().unwrap();
    let file_source = root.path().join("not-a-video.mkv");
    fs::write(&file_source, b"not a video").unwrap();
    let cases: Vec<(&str, PathBuf, Value)> = vec![
        ("out.mkv", file_source.clone(), json!({"model": "kiyo-v4"})),
        (
            "out.mkv",
            file_source.clone(),
            json!({"sensitivity": "ultra"}),
        ),
        (
            "out.mkv",
            file_source.clone(),
            json!({"staged_mode": "double"}),
        ),
        ("out.mkv", file_source.clone(), json!({"staged_mode": 3})),
        ("out.mkv", file_source.clone(), json!({"staged_passes": 0})),
        ("out.mkv", file_source.clone(), json!({"staged_passes": 9})),
        (
            "out.mkv",
            file_source.clone(),
            json!({"min_free_vram_mb": -1}),
        ),
        ("out.mkv", file_source.clone(), json!({"device": "tpu"})),
        (
            "out.mkv",
            file_source.clone(),
            json!({"dry_run_restore": "yes"}),
        ),
        ("out.mkv", file_source.clone(), json!({"skip_check": "yes"})),
        ("out.mkv", file_source.clone(), json!({"skip_check": 1})),
        ("out.avi", file_source.clone(), dry_run_params("staged")),
        (
            "out.mkv",
            root.path().to_path_buf(),
            dry_run_params("staged"),
        ),
    ];
    for (output, source, params) in cases {
        let report = supervisor()
            .execute(
                request(root.path(), &source, output, None, params.clone()),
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
            "{params}: {:?}",
            report.disposition
        );
    }
}

#[tokio::test]
async fn dry_run_restore_executes_three_staged_passes_for_ffv1_and_mp4() {
    if !video_dependencies_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let source = make_source(root.path(), 16);
    for (name, codec) in [("out.mkv", "ffv1"), ("out.mp4", "h264")] {
        let report = supervisor()
            .execute(
                request(root.path(), &source, name, None, dry_run_params("staged")),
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
        let messages: Vec<String> = report
            .events
            .iter()
            .filter_map(|event| match &event.body {
                EventBody::Progress { report } => report.message().map(str::to_owned),
                _ => None,
            })
            .collect();
        for pass in 1..=3 {
            assert!(
                messages
                    .iter()
                    .any(|m| m.contains(&format!("restore pass {pass}/3"))),
                "missing pass {pass}/3 in {messages:?}"
            );
        }
        verify_restored_video(&source, artifact.path(), codec, 16);
    }
}

#[tokio::test]
async fn dry_run_restore_honours_clip_range_and_single_mode() {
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
                dry_run_params("single"),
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
    let has_pass_1_of_1 = report.events.iter().any(|event| match &event.body {
        EventBody::Progress { report } => report
            .message()
            .is_some_and(|m| m.contains("restore pass 1/1")),
        _ => false,
    });
    assert!(has_pass_1_of_1);
}

#[tokio::test]
async fn cancel_stops_staged_restore_and_removes_partial_output() {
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
        dry_run_params("staged"),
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
async fn non_dry_run_without_kukkiri_reports_model_missing() {
    if !video_dependencies_available() {
        return;
    }
    let has_kukkiri = Command::new(python())
        .args([
            "-c",
            "import importlib.util, sys; sys.exit(0 if importlib.util.find_spec('kukkiri') else 1)",
        ])
        .output()
        .is_ok_and(|output| output.status.success());
    if has_kukkiri {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let source = make_source(root.path(), 4);
    let report = supervisor()
        .execute(
            request(
                root.path(),
                &source,
                "out.mkv",
                None,
                json!({
                    "model": "kiyo-ltx-v1.2",
                    "sensitivity": "high",
                    "staged_mode": "auto",
                    "dry_run_restore": false
                }),
            ),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(
        matches!(
            &report.disposition,
            AttemptDisposition::Failed {
                code: EngineErrorCode::ModelMissing,
                ..
            }
        ),
        "{:?}",
        report.disposition
    );
}

#[test]
fn catalog_defaults_match_kukkiri_ltx_engine() {
    let catalog = hinomo_runtime::catalog::EngineCatalog::builtin().unwrap();
    let entry = catalog.get("mosaic-kukkiri-kiyo-ltx-v12").unwrap();
    assert_eq!(
        entry.entrypoint.as_deref(),
        Some("engines/mosaic-kukkiri-kiyo-ltx-v12/entrypoint.py")
    );
    let defaults: Map<String, Value> = entry
        .default_params
        .iter()
        .map(|(k, v)| (k.clone(), serde_json::to_value(v).unwrap()))
        .collect();
    assert_eq!(defaults["model"], "kiyo-ltx-v1.2");
    assert_eq!(defaults["sensitivity"], "high");
    assert_eq!(defaults["staged_passes"], 3);
    assert_eq!(defaults["staged_mode"], "auto");
    assert_eq!(defaults["weights_download_gb"], 17);
    assert_eq!(defaults["min_free_vram_mb"], 7680);
    assert_eq!(defaults["dry_run_restore"], false);
}

#[test]
fn ltx_skip_check_is_parsed_and_skipped_output_reports_invalid_input() {
    if !video_dependencies_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let source = make_source(root.path(), 4);
    let entry = repository_path("engines/mosaic-kukkiri-kiyo-ltx-v12/entrypoint.py");
    let script = r#"
import importlib.util, io, sys, threading
entry_path, src_path, out_path = sys.argv[1], sys.argv[2], sys.argv[3]
spec = importlib.util.spec_from_file_location("kukkiri_ltx_skip", entry_path)
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)

base = {"source_media": src_path, "output_path": out_path, "params": {}}
assert mod.parse_request(base)["skip_check"] is False
assert mod.parse_request({**base, "params": {"skip_check": True}})["skip_check"] is True

captured = []
class FakeProc:
    returncode = 0
    def __init__(self, cmd, **_kw):
        assert _kw["creationflags"] == getattr(mod.subprocess, "CREATE_NO_WINDOW", 0)
        captured.append(list(cmd))
        self.stdout = io.StringIO("skipped: already uncensored or restored. Use --skip-check to restore anyway.\n")
    def poll(self):
        return 0
    def wait(self, timeout=None):
        return 0

class DummySession:
    def __init__(self):
        self.cancelled = threading.Event()
    def progress(self, *_a): pass
    def emit(self, *_a): pass

import av
orig_find = mod.importlib.util.find_spec
orig_popen = mod.subprocess.Popen
mod.importlib.util.find_spec = lambda name: object() if name == "kukkiri" else orig_find(name)
mod.subprocess.Popen = FakeProc
try:
    req = mod.parse_request({**base, "params": {"skip_check": True}})
    try:
        mod.run_kukkiri_ltx_cli(DummySession(), req, (av, None, None))
        raise AssertionError("expected EngineFailure")
    except mod.EngineFailure as exc:
        assert exc.code == "INVALID_INPUT", exc.code
        assert "skip pre-check" in str(exc).lower(), str(exc)
    assert "--skip-check" in captured[0], captured[0]

    req_default = mod.parse_request(base)
    try:
        mod.run_kukkiri_ltx_cli(DummySession(), req_default, (av, None, None))
        raise AssertionError("expected EngineFailure")
    except mod.EngineFailure as exc:
        assert exc.code == "INVALID_INPUT", exc.code
    assert "--skip-check" not in captured[1], captured[1]
    from pathlib import Path
    assert Path(captured[1][captured[1].index("-o")+1]) == Path(out_path).parent / ".kukkiri-ltx-job/restored.mp4"
    for bad in [None, False, "", "relative", src_path]:
        try:
            mod.parse_request({**base, "params": {"resume_job_dir": bad}})
            raise AssertionError("invalid resume directory accepted")
        except mod.EngineFailure as exc:
            assert exc.code == "INVALID_INPUT"
    job = Path(out_path).parent / ".kukkiri-ltx-legacy/restored.mp4.kukkiri-job"
    job.mkdir(parents=True)
    import json
    (job / "job.json").write_text(json.dumps({"identity": {"source": src_path}}))
    (job.parent / "restored.mp4").write_bytes(b"partial")
    (job / "part000.json").write_text("{}")
    req = mod.parse_request({**base, "private_mode": True, "params": {"resume_job_dir": str(job)}})
    mod.needs_nvdec_transcode = lambda *_: (_ for _ in ()).throw(AssertionError("source changed"))
    try:
        mod.run_kukkiri_ltx_cli(DummySession(), req, (av, None, None))
        raise AssertionError("expected simulated skip")
    except mod.EngineFailure as exc:
        assert exc.code == "INVALID_INPUT"
    assert Path(captured[2][captured[2].index("-o")+1]) == job.parent / "restored.mp4"
    assert not (job.parent / "restored.mp4").exists()
    assert (job / "part000.json").read_text() == "{}"
finally:
    mod.importlib.util.find_spec = orig_find
    mod.subprocess.Popen = orig_popen
"#;
    let output = Command::new(python())
        .args([
            "-c",
            script,
            entry.to_str().unwrap(),
            source.to_str().unwrap(),
            root.path().join("out.mkv").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "ltx skip_check test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn ltx_ffv1_mkv_triggers_nvdec_transcode_and_prepares_h264_mp4() {
    if !video_dependencies_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let ffv1_mkv = make_source(root.path(), 12);
    let entry = repository_path("engines/mosaic-kukkiri-kiyo-ltx-v12/entrypoint.py");
    let mp4_out = root.path().join("ltx_prepared.mp4");
    let script = r#"
import importlib.util, pathlib, sys, threading
import av

entry_path, mkv_path, mp4_path = sys.argv[1], sys.argv[2], sys.argv[3]
spec = importlib.util.spec_from_file_location("kukkiri_ltx_entry", entry_path)
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)

assert mod.needs_nvdec_transcode(mkv_path, av) is True

class DummySession:
    def __init__(self, cancelled=False):
        self.cancelled = threading.Event()
        if cancelled:
            self.cancelled.set()

assert mod._prepare_nvdec_input(DummySession(cancelled=False), mkv_path, mp4_path, None, av) is True
assert pathlib.Path(mp4_path).is_file()
assert mod.needs_nvdec_transcode(mp4_path, av) is False

with av.open(mp4_path) as c:
    st = c.streams.video[0]
    assert st.codec_context.name == "h264", st.codec_context.name
    assert st.codec_context.pix_fmt == "yuv420p", st.codec_context.pix_fmt
    frames = sum(1 for _ in c.decode(st))
assert frames == 12, frames

cancelled_mp4 = pathlib.Path(mp4_path).with_name("cancelled.mp4")
assert mod._prepare_nvdec_input(DummySession(cancelled=True), mkv_path, cancelled_mp4, None, av) is False
"#;
    let output = Command::new(python())
        .args([
            "-c",
            script,
            entry.to_str().unwrap(),
            ffv1_mkv.to_str().unwrap(),
            mp4_out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "ltx nvdec helper check failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn ltx_rocm_invokes_hinomo_device_shim_without_pynvvideocodec() {
    if !video_dependencies_available() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let source = make_source(root.path(), 4);
    let entry = repository_path("engines/mosaic-kukkiri-kiyo-ltx-v12/entrypoint.py");
    let script = r#"
import importlib.util, io, pathlib, sys, threading, types
entry_path, src_path, out_path = sys.argv[1], sys.argv[2], sys.argv[3]
spec = importlib.util.spec_from_file_location("kukkiri_ltx_rocm", entry_path)
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)

captured = []
class FakeProc:
    returncode = 0
    def __init__(self, cmd, **_kw):
        captured.append(list(cmd))
        self.stdout = io.StringIO("skipped: already uncensored or restored.\n")
    def poll(self): return 0
    def wait(self, timeout=None): return 0

class DummySession:
    def __init__(self):
        self.cancelled = threading.Event()
    def progress(self, *_a): pass
    def emit(self, *_a): pass

import av
gib = 1024 ** 3
fake_torch = types.SimpleNamespace(
    version=types.SimpleNamespace(hip="7.17"),
    cuda=types.SimpleNamespace(
        is_available=lambda: True,
        mem_get_info=lambda: (16 * gib, 16 * gib),
        empty_cache=lambda: None,
    ),
)
orig_find = mod.importlib.util.find_spec
orig_popen = mod.subprocess.Popen
orig_torch = sys.modules.get("torch")
mod.importlib.util.find_spec = lambda name: None if name == "PyNvVideoCodec" else (object() if name == "kukkiri" else orig_find(name))
mod.subprocess.Popen = FakeProc
sys.modules["torch"] = fake_torch
try:
    req = mod.parse_request({"source_media": src_path, "output_path": out_path, "params": {"device": "rocm", "sensitivity": "medium"}})
    try:
        mod.run_kukkiri_ltx_cli(DummySession(), req, (av, None, None))
        raise AssertionError("expected simulated skip")
    except mod.EngineFailure as exc:
        assert exc.code == "INVALID_INPUT", (exc.code, str(exc))
    cmd = captured[0]
    assert pathlib.Path(cmd[2]).name == "hinomo_device.py", cmd
    assert cmd[3] == "--kukkiri-cli", cmd
    assert cmd[4] == "restore", cmd
    assert cmd[cmd.index("--sensitivity") + 1] == "normal", cmd
finally:
    mod.importlib.util.find_spec = orig_find
    mod.subprocess.Popen = orig_popen
    if orig_torch is None:
        sys.modules.pop("torch", None)
    else:
        sys.modules["torch"] = orig_torch
"#;
    let output = Command::new(python())
        .args([
            "-c",
            script,
            entry.to_str().unwrap(),
            source.to_str().unwrap(),
            root.path().join("out.mkv").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "ltx rocm shim test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
