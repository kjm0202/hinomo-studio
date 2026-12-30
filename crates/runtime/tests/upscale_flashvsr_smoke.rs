use async_trait::async_trait;
use hinomo_core::{
    domain::{PrivateMode, SourceMedia},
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
use tokio_util::sync::CancellationToken;

struct ReadyGpu;
#[async_trait]
impl GpuMonitor for ReadyGpu {
    async fn available_vram_mb(&self) -> Result<u64, RecoveryError> {
        Ok(8192)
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

fn python() -> PathBuf {
    std::env::var_os("HINOMO_PYTHON")
        .map(PathBuf::from)
        .unwrap_or_else(|| "python".into())
}

fn repository_path(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative)
        .canonicalize()
        .unwrap()
}

const ENGINE: &str = "upscale-flashvsr-plus";

fn request(root: &Path, source: &Path, params: Value) -> AttemptRequest {
    AttemptRequest {
        command: EngineCommand {
            env: Default::default(),
            program: python(),
            args: vec![
                repository_path("engines/upscale-flashvsr-plus/entrypoint.py").into_os_string(),
            ],
        },
        job_id: "flashvsr-job".into(),
        stage_id: "upscaling".into(),
        spec: RunSpec {
            engine_id: ENGINE.into(),
            attempt: NonZeroU32::MIN,
            source_media: SourceMedia::new(source).unwrap(),
            output_path: "out.mkv".into(),
            clip_range: None,
            private_mode: PrivateMode(false),
            params: params.as_object().unwrap().clone(),
        },
        work_root: root.into(),
        required_vram_mb: 8192,
        validation: ArtifactValidation::NonEmptyFile,
    }
}

#[tokio::test]
async fn dry_run_emits_progress_and_result_with_decodable_video() {
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source.mkv");
    let make = Command::new(python())
        .arg(repository_path("tests/fixtures/lama_video_tool.py"))
        .arg("make")
        .arg(&source)
        .arg("19")
        .output()
        .unwrap();
    assert!(make.status.success(), "{make:?}");
    for (params, width, height) in [
        (json!({"dry_run_upscale": true}), "320", "192"),
        (json!({"dry_run_upscale": true, "scale": 1.5}), "240", "144"),
        (json!({"dry_run_upscale": true, "scale": 3}), "480", "288"),
        (
            json!({"dry_run_upscale": true, "output_size": {"width": 400, "height": 240}}),
            "400",
            "240",
        ),
        (
            json!({"dry_run_upscale": true, "scale": 4, "mode": "tiny-long"}),
            "640",
            "384",
        ),
    ] {
        let report = supervisor()
            .execute(
                request(root.path(), &source, params),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let AttemptDisposition::Completed(artifact) = &report.disposition else {
            panic!("{:?}", report.disposition);
        };
        let progress: Vec<_> = report
            .events
            .iter()
            .filter_map(|event| match &event.body {
                EventBody::Progress { report } => Some((report.completed(), report.total().get())),
                _ => None,
            })
            .collect();
        assert_eq!(progress.first().map(|(done, _)| *done), Some(0));
        assert_eq!(progress.last(), Some(&(19, 19)));
        assert!(progress.windows(2).all(|pair| pair[0].0 <= pair[1].0));
        assert!(matches!(
            report.events.last().unwrap().body,
            EventBody::Result { .. }
        ));
        let check = Command::new(python())
            .args([
                "-c",
                r#"
import av, sys
with av.open(sys.argv[1]) as container:
    stream = container.streams.video[0]
    assert stream.codec_context.name == "ffv1"
    assert (stream.width, stream.height) == tuple(map(int, sys.argv[2:]))
    assert sum(1 for _ in container.decode(stream)) == 19
"#,
            ])
            .arg(artifact.path())
            .args([width, height])
            .output()
            .unwrap();
        assert!(check.status.success(), "{check:?}");
    }
}

#[tokio::test]
async fn invalid_options_and_offline_missing_models_fail_before_native_imports() {
    // This adapter rejects symlinked model roots. Resolve macOS's /var alias.
    #[cfg(target_os = "macos")]
    let root = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    #[cfg(not(target_os = "macos"))]
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("source.mkv");
    fs::write(&source, b"placeholder").unwrap();
    for (params, private, expected) in [
        (json!({}), true, EngineErrorCode::ModelMissing),
        (
            json!({"allow_download": false}),
            false,
            EngineErrorCode::ModelMissing,
        ),
        (
            json!({"mode": "other"}),
            false,
            EngineErrorCode::InvalidInput,
        ),
        (
            json!({"attention": "other"}),
            false,
            EngineErrorCode::InvalidInput,
        ),
        (json!({"scale": 2.5}), false, EngineErrorCode::InvalidInput),
        (
            json!({"tile_overlap": 256}),
            false,
            EngineErrorCode::InvalidInput,
        ),
        (
            json!({"sparse_ratio": 0}),
            false,
            EngineErrorCode::InvalidInput,
        ),
        (
            json!({"local_range": 0}),
            false,
            EngineErrorCode::InvalidInput,
        ),
        (
            json!({"color_fix": 1}),
            false,
            EngineErrorCode::InvalidInput,
        ),
    ] {
        let mut attempt = request(root.path(), &source, params);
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
            matches!(report.disposition, AttemptDisposition::Failed { code, .. } if code == expected),
            "{:?}",
            report.disposition
        );
    }
}
