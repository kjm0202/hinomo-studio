#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use hinomo_core::translation::parse_srt;
use hinomo_desktop::runtime::{
    resolve_engines_dir, AppRuntime, EngineCatalogItem, JobProgressEvent, PreviewSampleInput,
    SubmitJobInput,
};
use hinomo_media::{
    ArtifactExpectation, DeepVerifyOptions, MediaTools, VerificationStatus, VideoCodec,
};
use hinomo_runtime::{
    catalog::{ComputeBackend, APPLE_LTX_MIN_GIB, APPLE_SEEDVR2_7B_MIN_GIB},
    installer::{GithubUvProvider, UvProvider},
    pipeline::{
        MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID as V4, MOSAIC_KUKKIRI_LTX_ENGINE_ID as LTX,
        WATERMARK_DIFFUERASER_ENGINE_ID as DIFFU,
    },
    supervisor::apple::{unified_memory_bytes, AppleSilicon},
};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

fn runtime(data: &Path) -> AppRuntime {
    runtime_with_engines(data, resolve_engines_dir())
}

fn runtime_with_engines(data: &Path, engines: PathBuf) -> AppRuntime {
    let (tools, _, version) = MediaTools::discover_verified(None, Some(data))
        .expect("Install ffmpeg and ffprobe or set HINOMO_FFMPEG_DIR");
    eprintln!("Using {version} with {}", engines.display());
    AppRuntime::new(
        data.to_owned(),
        engines,
        Arc::new(AppleSilicon::default()),
        Arc::new(GithubUvProvider::new().unwrap()),
        tools,
        None,
    )
    .unwrap()
}

const LAMA: &str = "watermark-lama";
const PRO: &str = "watermark-propainterx";
const KOTOBA: &str = "stt-kotoba-whisper";
const WHISPERX: &str = "stt-whisperx";
const LADA: &str = "mosaic-lada-basicvsrpp";
const TSPAN: &str = "upscale-tspan";
const SEED3: &str = "upscale-seedvr2-3b";
const SEED7: &str = "upscale-seedvr2-7b";
const FLASH: &str = "upscale-flashvsr-plus";
const MAC_ENGINES: [&str; 12] = [
    V4, LTX, LAMA, PRO, DIFFU, TSPAN, KOTOBA, LADA, SEED3, SEED7, WHISPERX, FLASH,
];

fn insufficient_memory(id: &str) -> Option<u64> {
    let gib = match id {
        LTX => APPLE_LTX_MIN_GIB,
        SEED7 => APPLE_SEEDVR2_7B_MIN_GIB,
        _ => return None,
    };
    (unified_memory_bytes().expect("cannot read hw.memsize") < gib << 30).then_some(gib)
}

fn check_fresh_catalog(app: &AppRuntime) {
    let engines = app.list_engines().unwrap();
    assert_eq!(engines.len(), MAC_ENGINES.len());
    for id in MAC_ENGINES {
        let item = engines
            .iter()
            .find(|e| e.id == id)
            .unwrap_or_else(|| panic!("missing {id}"));
        assert_eq!(item.compute_backend, ComputeBackend::AppleMps);
        assert!(!item.installed, "{id}");
        if insufficient_memory(id).is_some() {
            assert!(!item.installable);
            assert_eq!(item.unavailable_reason, Some("insufficient_unified_memory"));
        } else {
            assert!(item.installable, "{id}: {:?}", item.unavailable_reason);
            assert_eq!(item.unavailable_reason, Some("not_installed"), "{id}");
        }
        if id == SEED7 {
            assert_eq!(item.display_name, "SeedVR2 7B FP16");
            assert_eq!(item.estimated_weights_gb, Some(16.98));
        } else if id == LTX {
            assert!(item.license.contains("LTX-2.x Community License"));
        } else if id == DIFFU {
            assert!(item.non_commercial && item.license.contains("S-Lab"));
            assert!(item.license.contains("OpenRAIL-M"));
        }
    }
}

fn engine(app: &AppRuntime, id: &str) -> EngineCatalogItem {
    app.list_engines()
        .unwrap()
        .into_iter()
        .find(|item| item.id == id)
        .unwrap()
}

async fn install(app: &AppRuntime) {
    install_one(app, V4).await
}

async fn install_one(app: &AppRuntime, engine_id: &str) {
    let now = Instant::now();
    let installed = app
        .install_engine(engine_id.into(), true, |p| {
            if p.message.starts_with("Checking") {
                eprintln!("{}", p.message);
            }
        })
        .await
        .unwrap();
    assert!(installed.installed && installed.venv_path.unwrap().join("bin/python").is_file());
    assert!(app
        .list_engines()
        .unwrap()
        .iter()
        .any(|e| e.id == engine_id && e.installed));
    eprintln!("Installed in {:.2}s", now.elapsed().as_secs_f64());
}

#[test]
#[ignore = "checks the native launch environment with Apple Silicon and Homebrew FFmpeg"]
fn macos_finder_context() {
    const CHILD: &str = "HINOMO_MAC_LAUNCH_TEST";
    if let Some(data) = std::env::var_os(CHILD) {
        assert_eq!(std::env::var_os("HINOMO_DATA_DIR").as_ref(), Some(&data));
        let app = AppRuntime::initialize_default().unwrap();
        check_fresh_catalog(&app);
        let resources = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(app.get_system_resources());
        let hardware = resources.mac_hardware.expect("Mac hardware details");
        assert!(hardware.device_name.is_some() && hardware.chip_name.is_some());
        assert!(hardware.cpu_cores.is_some() && hardware.gpu_cores.is_some());
        assert_eq!(
            resources.total_ram_gb,
            unified_memory_bytes().unwrap().div_ceil(1 << 30)
        );
        assert_eq!(resources.total_vram_mb, 0);
        eprintln!(
            "Hardware tier {hardware:?}, {} GB unified memory",
            resources.total_ram_gb
        );
        let tools = app.get_ffmpeg_status();
        assert!(tools.available && !tools.auto_install_supported);
        assert!(tools.supported_codecs.contains(&VideoCodec::H264));
        let uv = GithubUvProvider::new().unwrap().find_on_path();
        if Path::new("/opt/homebrew/bin/uv").is_file() {
            assert_eq!(uv.as_deref(), Some(Path::new("/opt/homebrew/bin/uv")));
        }
        eprintln!("Minimal PATH picked {:?} and {:?}", tools.ffmpeg_path, uv);
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("앱 데이터");
    let result = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "macos_finder_context",
            "--nocapture",
        ])
        .current_dir(temp.path())
        .env(CHILD, &data)
        .env("HINOMO_DATA_DIR", &data)
        .env("HINOMO_ENGINES_DIR", resolve_engines_dir())
        .env("HINOMO_OFFLINE", "1")
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .status()
        .unwrap();
    assert!(result.success() && data.join("hinomo.sqlite").is_file());
}

fn cached_models_dir() -> PathBuf {
    let models = PathBuf::from(
        std::env::var_os("HINOMO_TEST_MODELS_DIR").expect("set HINOMO_TEST_MODELS_DIR"),
    )
    .canonicalize()
    .unwrap();
    assert!(models.ends_with("models") && models.is_dir());
    models
}

/// Read the cached models exactly as the installer would, without launching the app,
/// persisting license acceptance, downloading a file or clearing the model store.
#[test]
#[ignore = "requires HINOMO_TEST_MODELS_DIR with all Apple model sets supported on this Mac"]
fn macos_cached_model_inventory() {
    use hinomo_runtime::{catalog::EngineCatalog, installer::EngineInstaller};
    let models = cached_models_dir();
    let installer = EngineInstaller::new(
        models.parent().unwrap().join("engines-env"),
        resolve_engines_dir(),
        EngineCatalog::for_backend(ComputeBackend::AppleMps).unwrap(),
        Arc::new(GithubUvProvider::new().unwrap()),
    );
    for id in MAC_ENGINES {
        if let Some(gib) = insufficient_memory(id) {
            assert!(!installer.installable(id));
            eprintln!("{id} skipped: requires at least {gib} GiB of unified memory");
            continue;
        }
        assert!(installer.installable(id), "missing resources for {id}");
        let status = installer.weights_status(id);
        assert!(
            status.weights_ready && status.weights_managed,
            "{id}: {}",
            status.weights_note
        );
        eprintln!("{id} verified, {} bytes", status.weights_bytes);
    }
}

#[tokio::test]
#[ignore = "downloads the official arm64 uv release and its checksum into a temporary directory"]
async fn macos_managed_uv() {
    use hinomo_runtime::{
        catalog::EngineCatalog,
        installer::{EngineInstaller, InstallerError},
    };
    struct WithoutPath(GithubUvProvider);
    #[async_trait::async_trait]
    impl UvProvider for WithoutPath {
        fn find_on_path(&self) -> Option<PathBuf> {
            None
        }

        async fn download(&self, destination: &Path) -> Result<(), InstallerError> {
            self.0.download(destination).await
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let installer = EngineInstaller::new(
        temp.path().join("앱 데이터/engines-env"),
        resolve_engines_dir(),
        EngineCatalog::for_backend(ComputeBackend::AppleMps).unwrap(),
        Arc::new(WithoutPath(GithubUvProvider::new().unwrap())),
    );
    let uv = installer.ensure_uv().await.unwrap();
    assert!(uv.starts_with(temp.path()));
    assert!(Command::new("lipo")
        .args(["-verify_arch", "arm64"])
        .arg(&uv)
        .status()
        .unwrap()
        .success());
    assert!(Command::new(&uv)
        .arg("--version")
        .status()
        .unwrap()
        .success());
    assert_eq!(installer.ensure_uv().await.unwrap(), uv);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires Apple Silicon, network, uv, and acceptance of the kiyo-v4 license"]
async fn macos_install_and_reinstall() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("한글 Application Support");
    let app = runtime(&data);
    check_fresh_catalog(&app);
    for id in [V4, LTX, DIFFU, SEED7] {
        let error = app
            .install_engine(id.into(), false, |_| panic!("unexpected install of {id}"))
            .await
            .unwrap_err();
        if let Some(gib) = insufficient_memory(id) {
            assert!(error.contains(&format!("{gib} GiB")), "{error}");
        } else {
            assert!(error.contains("license"), "{id}: {error}");
        }
    }
    let mut cancelled = false;
    let result = app
        .install_engine(V4.into(), true, |p| {
            if !cancelled && p.message.starts_with("installing") {
                app.cancel_engine_install(V4.into()).unwrap();
                cancelled = true;
            }
        })
        .await;
    assert!(cancelled && result.is_err(), "{result:?}");
    assert!(app.list_active_operations().is_empty());
    assert!(!engine(&app, V4).installed);
    install(&app).await;
    drop(app);
    // Change a disposable manifest copy. The signed bundle must stay untouched.
    let copy = temp.path().join("resources");
    let source = resolve_engines_dir();
    for name in [
        "sdk/hinomo_ipc.py",
        "sdk/upscale_output.py",
        "sdk/cli_progress.py",
        "sdk/seedvr2_runner.py",
        "sdk/upscale_weights.json",
        "mosaic-kukkiri-kiyo-v4/entrypoint.py",
        "mosaic-kukkiri-kiyo-v4/macos-arm64/weights.json",
        "mosaic-kukkiri-kiyo-v4/macos-arm64/pyproject.toml",
        "mosaic-kukkiri-kiyo-v4/macos-arm64/uv.lock",
    ] {
        std::fs::create_dir_all(copy.join(name).parent().unwrap()).unwrap();
        std::fs::copy(source.join(name), copy.join(name)).unwrap();
    }
    let changed = runtime_with_engines(&data, copy.clone());
    assert!(engine(&changed, V4).installed);
    let lock = copy.join(V4).join("macos-arm64/uv.lock");
    std::fs::write(&lock, b"invalid lock").unwrap();
    assert!(!engine(&changed, V4).installed);
    std::fs::remove_file(lock).unwrap();
    assert_eq!(
        engine(&changed, V4).unavailable_reason,
        Some("missing_resources")
    );
    drop(changed);
    let app = runtime(&data);
    assert!(engine(&app, V4).installed);
    app.uninstall_engine(V4).unwrap();
    assert!(!engine(&app, V4).installed);
    install(&app).await;
}

fn fixture(root: &Path, size: &str, seconds: u32, audio: bool) -> PathBuf {
    fixture_at_rate(root, size, seconds, audio, 30)
}

fn fixture_at_rate(root: &Path, size: &str, seconds: u32, audio: bool, fps: u32) -> PathBuf {
    let path = root.join(format!("색상 패턴 {size} {seconds}.mp4"));
    let (tools, _) = MediaTools::discover(None, None).unwrap();
    let mut command = Command::new(tools.ffmpeg_path());
    command.args([
        "-v",
        "error",
        "-nostdin",
        "-n",
        "-f",
        "lavfi",
        "-i",
        &format!("testsrc2=size={size}:rate={fps}:duration={seconds}"),
    ]);
    if audio {
        command.args([
            "-f",
            "lavfi",
            "-i",
            &format!("sine=frequency=440:sample_rate=48000:duration={seconds}"),
        ]);
    }
    if matches!(size, "1280x720" | "1920x1080") {
        command.args(["-filter_complex", "[0:v]split=2[bg][part];[part]crop=384:256:448:232,scale=24:16:flags=area,scale=384:256:flags=neighbor[pix];[bg][pix]overlay=448:232[out]","-map","[out]"]);
    } else if size == "256x160" {
        // An opaque static mark fully inside the DiffuEraser mask.
        command.args([
            "-map",
            "0:v:0",
            "-vf",
            "drawbox=x=104:y=68:w=48:h=24:color=white:t=fill",
        ]);
    } else {
        command.args(["-map", "0:v:0"]);
    }
    if audio {
        command.args(["-map", "1:a", "-c:a", "aac"]);
    }
    assert!(command
        .args([
            "-c:v",
            "h264_videotoolbox",
            "-allow_sw",
            "0",
            "-pix_fmt",
            "yuv420p",
            "-b:v",
            "8M"
        ])
        .arg(&path)
        .status()
        .unwrap()
        .success());
    path
}

fn preview(path: &Path, seconds: u64, private: bool) -> PreviewSampleInput {
    serde_json::from_value(json!({
        "source_path":path, "start_ms":1100, "end_ms":1100 + seconds * 1000,
        "private_mode":private, "frame_samples":3,
        "stages":[{"stage":"mosaic_restoration", "engine_id":V4, "skip_check":true,
                   "sensitivity":if private { "medium" } else { "high" }}]
    }))
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads the kiyo-v4 model and runs real Apple MPS inference"]
async fn macos_previews() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("Application Support");
    let app = runtime(&data);
    let path = fixture(temp.path(), "1280x720", 10, true);
    install(&app).await;
    for (seconds, private, cancel) in [(1, false, false), (5, true, true), (5, true, false)] {
        let now = Instant::now();
        let mut cancelled = false;
        let result = app
            .run_preview_sample_with_progress(preview(&path, seconds, private), |stage| {
                if cancel && stage.phase == "processing" && !cancelled {
                    cancelled = true;
                    app.cancel_preview_sample().unwrap();
                }
            })
            .await;
        eprintln!(
            "{seconds}s preview, private={private}, cancelled={cancelled} in {:.2}s",
            now.elapsed().as_secs_f64()
        );
        if cancel {
            assert!(cancelled && result.unwrap_err().to_lowercase().contains("cancel"));
        } else {
            let result = result.unwrap();
            assert_eq!(result.frames.len(), 3);
            assert_eq!((result.width, result.height), (1280, 720));
            assert!(result
                .frames
                .iter()
                .all(|f| f.before_data_url.starts_with("data:image/png;")
                    && f.after_data_url.starts_with("data:image/png;")));
            assert!(engine(&app, V4).weights_ready);
        }
        assert!(app.list_active_operations().is_empty());
        assert!(app.list_jobs().unwrap().is_empty());
        assert!(!data
            .join("private")
            .read_dir()
            .unwrap()
            .flatten()
            .any(|e| e.path().is_dir()));
    }
    let weights = data.join("models").join(V4).join("kiyo-v4");
    let sentinel = weights.join("unrelated.txt");
    std::fs::write(&sentinel, b"keep").unwrap();
    let config = weights.join("detector.json");
    let mut corrupt = std::fs::read(&config).unwrap();
    corrupt[0] ^= 1;
    std::fs::write(config, corrupt).unwrap();
    assert!(!engine(&app, V4).weights_ready);
    assert!(app.clear_engine_weights(V4.into()).unwrap() > 0);
    assert_eq!(std::fs::read(sentinel).unwrap(), b"keep");
    assert_eq!(engine(&app, V4).weights_bytes, 0);
}

fn job(source: &Path, output: &Path, codec: VideoCodec, private: bool) -> SubmitJobInput {
    serde_json::from_value(json!({
        "source_path":source, "output_directory":output, "private_mode":private, "codec":codec,
        "stages":[{"stage":"mosaic_restoration", "engine_id":V4, "skip_check":true}]
    }))
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "checks the actual VideoToolbox capabilities and Apple Silicon submission guards"]
async fn macos_submission_guards() {
    let temp = tempfile::tempdir().unwrap();
    let app = runtime(temp.path());
    let source = temp.path().join("missing.mp4");
    let request = || job(&source, temp.path(), VideoCodec::H264, false);
    let mut empty = request();
    empty.stages.clear();
    assert!(app
        .submit_job(empty, |_| {})
        .unwrap_err()
        .contains("at least one video stage"));
    let mut nvenc = request();
    nvenc.checkpoint_mode = hinomo_core::domain::CheckpointMode::NearLosslessNvenc;
    assert!(app.submit_job(nvenc, |_| {}).unwrap_err().contains("FFV1"));
    for id in [PRO, DIFFU] {
        let mut auto = request();
        auto.stages = serde_json::from_value(json!([{
            "stage": "watermark_removal", "engine_id": id, "auto_detect": {"enabled": true}
        }]))
        .unwrap();
        assert!(app
            .submit_job(auto, |_| {})
            .unwrap_err()
            .contains("manual watermark masks"));
    }
    let mut wrong_model = request();
    wrong_model.stages = serde_json::from_value(json!([{
        "stage": "mosaic_restoration", "engine_id": LTX, "model": "kiyo-v4"
    }]))
    .unwrap();
    assert!(app
        .submit_job(wrong_model, |_| {})
        .unwrap_err()
        .contains("Unsupported mosaic model"));
    if insufficient_memory(SEED7).is_some() {
        let mut seed = request();
        seed.stages = serde_json::from_value(json!([{
            "stage": "upscaling", "engine_id": SEED7, "scale": 2
        }]))
        .unwrap();
        let mut sample = preview(&source, 1, true);
        sample.stages.clone_from(&seed.stages);
        for error in [
            app.submit_job(seed, |_| {}).unwrap_err(),
            app.run_preview_sample(sample).await.unwrap_err(),
            app.install_engine(SEED7.into(), true, |_| panic!("unexpected 7B install"))
                .await
                .unwrap_err(),
        ] {
            assert!(
                error.contains("SeedVR2 7B") && error.contains("32 GiB"),
                "{error}"
            );
        }
        assert!(app.list_active_operations().is_empty());
    }
    if insufficient_memory(LTX).is_some() {
        let mut ltx = request();
        ltx.stages = serde_json::from_value(json!([{
            "stage":"mosaic_restoration", "engine_id":LTX, "model":"kiyo-ltx-v1.2"
        }]))
        .unwrap();
        let mut sample = preview(&source, 1, true);
        sample.stages.clone_from(&ltx.stages);
        for error in [
            app.submit_job(ltx, |_| {}).unwrap_err(),
            app.run_preview_sample(sample).await.unwrap_err(),
            app.install_engine(LTX.into(), false, |_| panic!("unexpected LTX install"))
                .await
                .unwrap_err(),
        ] {
            assert!(error.contains("36 GiB"), "{error}");
        }
        assert!(app.list_active_operations().is_empty());
    }
    let (tools, _) = MediaTools::discover(None, None).unwrap();
    eprintln!("Available hardware codecs {:?}", tools.supported_codecs());
    assert!(tools.supported_codecs().contains(&VideoCodec::H264));
    assert!(!tools.supported_codecs().contains(&VideoCodec::Av1));
    let mut incompatible = request();
    incompatible.codec = VideoCodec::Av1;
    assert!(app
        .submit_job(incompatible, |_| {})
        .unwrap_err()
        .contains("hardware encoding is unavailable"));
    app.set_media_tools(MediaTools::new(
        tools.ffmpeg_path(),
        temp.path().join("missing-ffprobe"),
    ));
    assert!(app
        .submit_job(request(), |_| {})
        .unwrap_err()
        .contains("FFprobe"));
    assert!(app.list_jobs().unwrap().is_empty());
}

async fn terminal(rx: &mut mpsc::UnboundedReceiver<JobProgressEvent>) -> JobProgressEvent {
    tokio::time::timeout(Duration::from_secs(900), async {
        loop {
            let event = rx.recv().await.expect("missing job completion");
            if event.phase == "final_encode" {
                assert_eq!(event.completed_stages, event.stage_order, "{event:?}");
            }
            if matches!(event.state.as_str(), "failed" | "completed" | "cancelled") {
                return event;
            }
        }
    })
    .await
    .expect("job timed out")
}

fn hash(path: &Path, audio: bool) -> Vec<u8> {
    let mut cmd = if audio {
        let (tools, _) = MediaTools::discover(None, None).unwrap();
        let mut ffmpeg = Command::new(tools.ffmpeg_path());
        ffmpeg.args(["-v", "error", "-i"]).arg(path).args([
            "-map", "0:a:0", "-c:a", "copy", "-f", "hash", "-hash", "sha256", "-",
        ]);
        ffmpeg
    } else {
        let mut digest = Command::new("/usr/bin/shasum");
        digest.args(["-a", "256"]).arg(path);
        digest
    };
    let result = cmd.output().unwrap();
    assert!(result.status.success());
    result.stdout
}

fn verify(path: &Path, codec: VideoCodec, dimensions: (u32, u32), frames: u64, audio: bool) {
    verify_with_duration(path, codec, dimensions, frames, audio, frames * 1000 / 30);
}

fn verify_with_duration(
    path: &Path,
    codec: VideoCodec,
    dimensions: (u32, u32),
    frames: u64,
    audio: bool,
    duration: u64,
) {
    let (tools, _) = MediaTools::discover(None, None).unwrap();
    let report = tools.verify_artifact_deep(
        path,
        &DeepVerifyOptions {
            expectation: ArtifactExpectation {
                dimensions: Some(dimensions),
                video_codec: Some(codec.codec_name().to_owned()),
                audio_codecs: Some(if audio { vec!["aac".into()] } else { vec![] }),
                duration_ms: Some((duration, 34)),
            },
            expected_audio_streams: Some(usize::from(audio)),
            min_video_frames: Some(frames),
            max_av_drift_ms: 34,
            ..Default::default()
        },
    );
    eprintln!(
        "{} {dimensions:?} {frames} frames {:?}",
        codec.codec_name(),
        report.overall
    );
    assert_eq!(report.overall, VerificationStatus::Pass, "{report:#?}");
    let probe = Command::new(tools.ffprobe_path())
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=nb_frames,codec_tag_string",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .unwrap();
    let probe: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
    assert_eq!(probe["streams"][0]["nb_frames"], frames.to_string());
    if codec == VideoCodec::Hevc {
        assert_eq!(probe["streams"][0]["codec_tag_string"], "hvc1");
    }
}

async fn cancel_active_restore(app: &AppRuntime, request: SubmitJobInput) {
    let source = request.source_path.clone();
    let output = request.output_directory.clone();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let summary = app
        .submit_job(request, move |event| {
            let _ = tx.send(event);
        })
        .unwrap();
    // Match this test's unique source path. Wait until the CLI is a live grandchild.
    let running = || {
        let processes = Command::new("/bin/ps")
            .args(["-Aww", "-o", "command="])
            .output()
            .unwrap();
        assert!(processes.status.success());
        String::from_utf8_lossy(&processes.stdout)
            .lines()
            .any(|line| {
                line.contains("-m kukkiri restore") && line.contains(source.to_str().unwrap())
            })
    };
    tokio::time::timeout(Duration::from_secs(180), async {
        while !running() {
            tokio::select! {
                event = terminal(&mut rx) => panic!("restore stopped before cancellation: {event:?}"),
                _ = tokio::time::sleep(Duration::from_millis(250)) => {}
            }
        }
    })
    .await
    .expect("restore CLI did not start");
    assert!(app.cancel_job(&summary.id).unwrap());
    let result = terminal(&mut rx).await;
    assert_eq!(result.state, "cancelled", "{result:?}");
    assert!(result.outputs.is_empty() && !running());
    assert!(!output.exists() || std::fs::read_dir(output).unwrap().next().is_none());
    eprintln!("Cancelled an active private restore and verified CLI exit");
}

fn short_fixture(root: &Path) -> PathBuf {
    let source = root.join("원본 영상.mp4");
    let (tools, _) = MediaTools::discover(None, None).unwrap();
    assert!(Command::new(tools.ffmpeg_path())
        .args([
            "-v",
            "error",
            "-nostdin",
            "-n",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x96:rate=4:duration=1",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=1",
            "-c:v",
            "h264_videotoolbox",
            "-allow_sw",
            "0",
            "-c:a",
            "aac"
        ])
        .arg(&source)
        .status()
        .unwrap()
        .success());
    source
}

fn seed_weight(data: &Path, id: &str, file: &str) {
    if let Some(root) = std::env::var_os("HINOMO_TEST_MODELS_DIR") {
        let destination = data.join("models").join(id).join(file);
        std::fs::create_dir_all(destination.parent().unwrap()).unwrap();
        std::fs::copy(PathBuf::from(root).join(id).join(file), destination).unwrap();
    }
}

fn seed_kiyo(data: &Path) {
    let weights: std::collections::BTreeMap<String, String> = serde_json::from_str(include_str!(
        "../../../../engines/mosaic-kukkiri-kiyo-v4/macos-arm64/weights.json"
    ))
    .unwrap();
    for name in weights.keys() {
        seed_weight(data, V4, &format!("kiyo-v4/{name}"));
    }
}

// Copy only files from the compiled-in manifest. The install, private work
// directory and cleanup all belong to the disposable app profile.
fn seed_cached_set(data: &Path, id: &str, prefix: &str, manifest: &str, count: usize) -> u64 {
    let files: std::collections::BTreeMap<String, String> = serde_json::from_str(manifest).unwrap();
    assert_eq!(files.len(), count);
    let cache = cached_models_dir().join(id).join(prefix);
    let root = data.join("models").join(id).join(prefix);
    let mut bytes = 0;
    for name in files.keys() {
        let target = root.join(name);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        bytes += std::fs::copy(cache.join(name), target)
            .unwrap_or_else(|e| panic!("cannot copy {id}/{name}: {e}"));
    }
    bytes
}

async fn private_h264_export(
    app: &AppRuntime,
    request: &SubmitJobInput,
    dimensions: (u32, u32),
    frames: u64,
) -> PathBuf {
    assert!(request.private_mode && request.codec == VideoCodec::H264);
    let source = request.source_path.clone();
    let original = hash(&source, false);
    let (tools, _) = MediaTools::discover(None, None).unwrap();
    assert_eq!(
        tools.video_backend().encoder(VideoCodec::H264).unwrap(),
        "h264_videotoolbox"
    );
    let (tx, mut rx) = mpsc::unbounded_channel();
    let summary = app
        .submit_job(request.clone(), move |event| {
            let _ = tx.send(event);
        })
        .unwrap();
    assert!(summary.private_mode && summary.source_media == "[private]");
    let completed = terminal(&mut rx).await;
    assert_eq!(completed.state, "completed", "{completed:#?}");
    assert_eq!(completed.outputs.len(), 1);
    let path = &completed.outputs[0].path;
    verify_with_duration(path, VideoCodec::H264, dimensions, frames, true, 1000);
    assert_eq!(timestamps(&tools, path), timestamps(&tools, &source));
    assert_eq!(hash(&source, true), hash(path, true));
    assert_eq!(hash(&source, false), original);
    path.clone()
}

async fn check_private_missing_weights(app: &AppRuntime, id: &str, request: SubmitJobInput) {
    // Reuse the successful stage configuration after clearing the test copies.
    let mut sample = preview(&request.source_path, 1, true);
    sample.start_ms = 0;
    sample.end_ms = 1000;
    sample.stages = request.stages;
    let error = app
        .run_preview_sample_with_progress(sample, |event| {
            assert_ne!(event.phase, "downloading");
        })
        .await
        .unwrap_err();
    assert!(error.contains("ModelMissing"), "{id}: {error}");
    let item = engine(app, id);
    assert!(!item.weights_ready && item.weights_bytes == 0);
    assert!(app.list_active_operations().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
#[ignore = "requires 36 GiB, the experimental Kiyo LTX license and cached HINOMO_TEST_MODELS_DIR"]
async fn macos_kiyo_ltx() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("앱 데이터");
    let app = runtime(&data);
    let ltx = engine(&app, LTX);
    if insufficient_memory(LTX).is_some() {
        assert!(!ltx.installable);
        assert_eq!(ltx.unavailable_reason, Some("insufficient_unified_memory"));
        eprintln!("LTX install and export skipped: requires at least 36 GiB of unified memory");
        return;
    }
    assert!(ltx.installable && !ltx.installed);
    let bytes = seed_cached_set(
        &data,
        LTX,
        "kiyo-ltx-v1.2",
        include_str!("../../../../engines/mosaic-kukkiri-kiyo-ltx-v12/macos-arm64/weights.json"),
        9,
    );
    assert_eq!(bytes, 16_454_934_124);
    assert!(app
        .install_engine(LTX.into(), false, |_| {})
        .await
        .unwrap_err()
        .contains("license"));
    install_one(&app, LTX).await;
    let item = engine(&app, LTX);
    assert!(
        item.weights_ready && item.weights_managed,
        "{}",
        item.weights_note
    );
    let source = fixture_at_rate(temp.path(), "1280x720", 1, true, 24);
    let mut request = job(
        &source,
        &temp.path().join("내보내기"),
        VideoCodec::H264,
        true,
    );
    // Skip the clip suitability scan on a synthetic pattern. The physical
    // memory guard and all managed weight checks must still run.
    request.stages = serde_json::from_value(json!([{
        "stage":"mosaic_restoration", "engine_id":LTX, "model":"kiyo-ltx-v1.2",
        "staged_mode":"single", "staged_passes":1, "skip_check":true, "dry_run_restore":false,
        "allow_download":false
    }]))
    .unwrap();
    cancel_active_restore(&app, request.clone()).await;
    private_h264_export(&app, &request, (1280, 720), 24).await;
    assert_eq!(app.clear_engine_weights(LTX.into()).unwrap(), bytes);
    check_private_missing_weights(&app, LTX, request).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
#[ignore = "downloads kiyo-v4 once, then checks private restores and damaged weights"]
async fn macos_kiyo_offline() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("앱 데이터");
    let app = runtime(&data);
    let source = short_fixture(temp.path());
    let weights = data.join("models").join(V4).join("kiyo-v4");
    let config = weights.join("detectors/detector-v2/detector.json");
    install(&app).await;
    for (name, private, success) in [
        ("missing", true, false),
        ("no-download", false, false),
        ("first", false, true),
        ("local", true, true),
        ("damaged", true, false),
    ] {
        if name == "damaged" {
            std::fs::write(&config, b"damaged").unwrap();
        }
        let output = temp.path().join(name);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut request = job(&source, &output, VideoCodec::H264, private);
        if name == "no-download" {
            request.stages = serde_json::from_value(json!([{
                "stage":"mosaic_restoration", "engine_id":V4, "skip_check":true, "allow_download":false
            }])).unwrap();
        }
        let submitted = app.submit_job(request, move |event| {
            let _ = tx.send(event);
        });
        if submitted.is_ok() {
            let result = terminal(&mut rx).await;
            if success {
                assert_eq!(result.state, "completed", "{name} {result:#?}");
                let path = &result.outputs[0].path;
                verify_with_duration(path, VideoCodec::H264, (160, 96), 4, true, 1000);
                assert_eq!(hash(&source, true), hash(path, true));
            } else {
                assert_eq!(result.state, "failed", "{name} {result:#?}");
            }
        } else {
            assert!(!success, "{name} {submitted:?}");
        }
        assert_eq!(engine(&app, V4).weights_ready, success, "{name}");
        assert!(!config.with_file_name("detector.pth").exists());
        if matches!(name, "missing" | "no-download") {
            assert!(!config.exists());
            assert_eq!(engine(&app, V4).weights_bytes, 0);
        } else if name == "damaged" {
            assert_eq!(std::fs::read(&config).unwrap(), b"damaged");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
#[ignore = "installs SeedVR2 3B FP16, runs five frames on MPS and requires substantial unified memory"]
async fn macos_seedvr2_3b() {
    check_large_upscaler(SEED3, "seed-3b-fp16", (160, 128), 5, 7_284_343_622).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
#[ignore = "requires at least 32 GiB, cached SeedVR2 7B FP16 weights and VideoToolbox"]
async fn macos_seedvr2_7b() {
    assert!(
        insufficient_memory(SEED7).is_none(),
        "SeedVR2 7B needs at least 32 GiB"
    );
    assert!(
        std::env::var_os("HINOMO_TEST_MODELS_DIR").is_some(),
        "provide cached 7B FP16 weights"
    );
    check_large_upscaler(SEED7, "seed-7b-fp16", (128, 128), 1, 16_980_659_238).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
#[ignore = "installs FlashVSR+ Turbo, runs two batches on MPS and requires substantial unified memory"]
async fn macos_flashvsr() {
    // Exercise a full 17-frame batch followed by a three-frame tail.
    check_large_upscaler(FLASH, "flash-turbo", (96, 64), 20, 7_020_668_501).await;
}

async fn check_large_upscaler(
    id: &str,
    variant: &str,
    (width, height): (u32, u32),
    fps: u32,
    weight_bytes: u64,
) {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("앱 데이터");
    let app = runtime(&data);
    let source = fixture_at_rate(temp.path(), &format!("{width}x{height}"), 1, true, fps);
    let output = temp.path().join("내보내기");
    let original = hash(&source, false);
    install_one(&app, id).await;
    let weights: serde_json::Value =
        serde_json::from_str(include_str!("../../../../engines/sdk/upscale_weights.json")).unwrap();
    for file in weights[variant].as_object().unwrap().keys() {
        seed_weight(&data, id, file);
    }
    let mut request = job(
        &source,
        &output,
        VideoCodec::Hevc,
        std::env::var_os("HINOMO_TEST_MODELS_DIR").is_some(),
    );
    request.stages = serde_json::from_value(json!([{
        "stage":"upscaling", "engine_id":id, "scale":2, "dry_run_upscale":false
    }]))
    .unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.submit_job(request, move |event| {
        let _ = tx.send(event);
    })
    .unwrap();
    let completed = terminal(&mut rx).await;
    assert_eq!(completed.state, "completed", "{completed:#?}");
    let path = &completed.outputs[0].path;
    verify_with_duration(
        path,
        VideoCodec::Hevc,
        (2 * width, 2 * height),
        fps.into(),
        true,
        1000,
    );
    let (tools, _) = MediaTools::discover(None, None).unwrap();
    assert_eq!(timestamps(&tools, path), timestamps(&tools, &source));
    assert_eq!(hash(&source, true), hash(path, true));
    assert_eq!(hash(&source, false), original);
    let item = engine(&app, id);
    assert!(
        item.weights_ready && item.weights_managed,
        "{}",
        item.weights_note
    );
    let unrelated = data.join("models").join(id).join("user.txt");
    std::fs::write(&unrelated, b"keep").unwrap();
    assert_eq!(app.clear_engine_weights(id.into()).unwrap(), weight_bytes);
    assert_eq!(std::fs::read(unrelated).unwrap(), b"keep");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
#[ignore = "installs Lada, exercises the MPS detector and hardware HEVC export"]
async fn macos_lada() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("앱 데이터");
    let app = runtime(&data);
    let source = short_fixture(temp.path());
    let output = temp.path().join("내보내기");
    let original = hash(&source, false);
    install_one(&app, LADA).await;
    for file in [
        "lada_mosaic_detection_model_v4_fast.pt",
        "lada_mosaic_restoration_model_generic_v1.2.pth",
    ] {
        seed_weight(&data, LADA, file);
    }
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut request = job(
        &source,
        &output,
        VideoCodec::Hevc,
        std::env::var_os("HINOMO_TEST_MODELS_DIR").is_some(),
    );
    request.stages=serde_json::from_value(json!([{
        "stage":"mosaic_restoration","engine_id":LADA,"model":"basicvsrpp-v1.2","dry_run_restore":false
    }])).unwrap();
    app.submit_job(request, move |event| {
        let _ = tx.send(event);
    })
    .unwrap();
    let completed = terminal(&mut rx).await;
    assert_eq!(completed.state, "completed", "{completed:#?}");
    let path = &completed.outputs[0].path;
    verify_with_duration(path, VideoCodec::Hevc, (160, 96), 4, true, 1000);
    assert_eq!(hash(&source, true), hash(path, true));
    assert_eq!(hash(&source, false), original);
    let item = engine(&app, LADA);
    assert!(
        item.weights_ready && item.weights_managed,
        "{}",
        item.weights_note
    );
    assert_eq!(app.clear_engine_weights(LADA.into()).unwrap(), 84_423_566);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
#[ignore = "installs Japanese Kotoba-Whisper v2.0 on MPS and uses the installed Kyoko voice"]
async fn macos_kotoba() {
    check_japanese_subtitles(KOTOBA, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
#[ignore = "installs Japanese WhisperX large-v3 and runs Silero, ASR and word alignment on MPS"]
async fn macos_whisperx() {
    check_japanese_subtitles(WHISPERX, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
#[ignore = "checks a combined video and sidecar export without embedding subtitles"]
async fn macos_sidecar_without_mux() {
    check_japanese_subtitles(KOTOBA, false).await;
}

fn timestamps(tools: &MediaTools, path: &Path) -> Vec<u64> {
    let output = Command::new(tools.ffprobe_path())
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "frame=best_effort_timestamp_time",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .unwrap();
    assert!(output.status.success());
    let probe: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    probe["frames"]
        .as_array()
        .unwrap()
        .iter()
        .map(|frame| {
            let seconds = frame["best_effort_timestamp_time"]
                .as_str()
                .unwrap()
                .parse::<f64>()
                .unwrap();
            (seconds * 1000.0).round() as u64
        })
        .collect::<Vec<_>>()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
#[ignore = "installs TSPAN and kiyo-v4 for real MPS clips with a non-zero origin and irregular timing"]
async fn macos_clip_timing() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("앱 데이터");
    let app = runtime(&data);
    let (tools, _) = MediaTools::discover(None, None).unwrap();
    let source = temp.path().join("오프셋 영상.mkv");
    assert!(Command::new(tools.ffmpeg_path()).args([
        "-v", "error", "-nostdin", "-n", "-f", "lavfi", "-i",
        "testsrc2=size=160x96:rate=10:duration=0.5",
        "-vf", "settb=1/1000,setpts='5000+if(eq(N,0),0,if(eq(N,1),100,if(eq(N,2),390,if(eq(N,3),530,700))))'",
        "-enc_time_base:v", "1:1000", "-fps_mode:v", "passthrough", "-c:v", "ffv1"
    ]).arg(&source).status().unwrap().success());
    assert_eq!(timestamps(&tools, &source), [5000, 5100, 5390, 5530, 5700]);
    let original = hash(&source, false);
    for (id, stage, codec, size) in [
        (
            TSPAN,
            json!({"stage":"upscaling", "engine_id":TSPAN, "scale":2, "tile_size":128, "tile_overlap":8}),
            VideoCodec::H264,
            (320, 192),
        ),
        (
            V4,
            json!({"stage":"mosaic_restoration", "engine_id":V4, "skip_check":true}),
            VideoCodec::Hevc,
            (160, 96),
        ),
    ] {
        install_one(&app, id).await;
        if id == TSPAN {
            seed_weight(&data, id, "tspan_2x.pth");
        } else {
            seed_kiyo(&data);
        }
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut request = job(&source, &temp.path().join(id), codec, false);
        request.stages = serde_json::from_value(json!([stage])).unwrap();
        request.clip_range = Some(hinomo_desktop::runtime::ClipRangeInput {
            start_ms: 100,
            end_ms: 700,
        });
        app.submit_job(request, move |event| {
            let _ = tx.send(event);
        })
        .unwrap();
        let result = terminal(&mut rx).await;
        assert_eq!(result.state, "completed", "{id}: {result:#?}");
        let path = &result.outputs[0].path;
        verify_with_duration(path, codec, size, 3, false, 600);
        assert_eq!(timestamps(&tools, path), [0, 290, 430], "{id}");
        assert_eq!(
            (tools.probe(path).unwrap().duration_seconds * 1000.0).round() as u64,
            600,
            "{id}"
        );
        assert_eq!(hash(&source, false), original);
    }
}

#[test]
#[ignore = "requires Apple VideoToolbox and FFmpeg, no models or network"]
fn macos_irregular_frame_times() {
    let temp = tempfile::tempdir().unwrap();
    let (tools, _) = MediaTools::discover(None, None).unwrap();
    let input = temp.path().join("불규칙 프레임.mkv");
    let status = Command::new(tools.ffmpeg_path())
        .args([
            "-v",
            "error",
            "-nostdin",
            "-n",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x96:rate=30:duration=1",
            "-vf",
            "settb=1/1000,setpts='N*35+mod(N,4)*7'",
            "-enc_time_base:v",
            "1:1000",
            "-fps_mode:v",
            "passthrough",
            "-c:v",
            "ffv1",
        ])
        .arg(&input)
        .status()
        .unwrap();
    assert!(status.success());
    let expected: Vec<_> = (0..30).map(|n| n * 35 + (n % 4) * 7).collect();
    assert_eq!(timestamps(&tools, &input), expected);
    for codec in [VideoCodec::H264, VideoCodec::Hevc] {
        let dest = temp.path().join(format!("{}.mp4", codec.codec_name()));
        tools
            .final_encode_with_audio_command(&input, &input, None, &dest, codec)
            .unwrap()
            .output()
            .unwrap();
        assert_eq!(timestamps(&tools, &dest), expected);
        verify_with_duration(&dest, codec, (160, 96), 30, false, 1055);
    }
}

#[test]
#[ignore = "requires Apple VideoToolbox, the macOS SDK and AVPlayer, no models or network"]
fn macos_player_subtitles() {
    let temp = tempfile::tempdir().unwrap();
    let source = fixture_at_rate(temp.path(), "448x256", 5, true, 12);
    let original = hash(&source, false);
    let audio = hash(&source, true);
    let sidecar = temp.path().join("일본어 자막.ja.srt");
    std::fs::write(
        &sidecar,
        "1\n00:00:00,126 --> 00:00:02,631\n今日はとても良い天気です。\n\n\
         2\n00:00:02,631 --> 00:00:04,414\n明日は東京に行きます。\n\n",
    )
    .unwrap();
    let (tools, _) = MediaTools::discover(None, None).unwrap();
    for codec in [VideoCodec::H264, VideoCodec::Hevc] {
        let video = temp.path().join(format!("결과 {}.mp4", codec.codec_name()));
        tools
            .final_encode_with_audio_and_subtitles_command(
                &source,
                &source,
                None,
                Some(&sidecar),
                Some("ja"),
                &video,
                codec,
            )
            .unwrap()
            .output()
            .unwrap();
        verify_with_duration(&video, codec, (448, 256), 60, true, 5000);
        assert_eq!(audio, hash(&video, true));
        verify_japanese_subtitles(&tools, &video, &sidecar, true);
    }
    assert_eq!(original, hash(&source, false));
}

fn verify_japanese_subtitles(tools: &MediaTools, video: &Path, srt: &Path, soft_mux: bool) {
    let sidecar = parse_srt(&std::fs::read_to_string(srt).unwrap()).unwrap();
    assert_eq!(sidecar.cues.len(), 2, "{sidecar:?}");
    assert!(sidecar.cues[0].text.contains("天気") && sidecar.cues[1].text.contains("東京"));
    verify_subtitle_track(tools, video, srt, soft_mux, "ja", "jpn");
}

fn verify_subtitle_track(
    tools: &MediaTools,
    video: &Path,
    srt: &Path,
    soft_mux: bool,
    language: &str,
    tag: &str,
) {
    let probe = Command::new(tools.ffprobe_path())
        .args([
            "-v",
            "error",
            "-select_streams",
            "s",
            "-show_entries",
            "stream=codec_name:stream_tags=language:stream_disposition=forced",
            "-of",
            "json",
        ])
        .arg(video)
        .output()
        .unwrap();
    assert!(
        probe.status.success(),
        "{}",
        String::from_utf8_lossy(&probe.stderr)
    );
    let info: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
    let tracks = info["streams"].as_array().unwrap();
    assert_eq!(tracks.len(), usize::from(soft_mux), "{info}");
    if !soft_mux {
        return;
    }
    assert_eq!(tracks[0]["codec_name"], "mov_text");
    assert_eq!(tracks[0]["tags"]["language"], tag);
    assert_eq!(tracks[0]["disposition"]["forced"], 0);
    let extracted = Command::new(tools.ffmpeg_path())
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(video)
        .args(["-map", "0:s:0", "-c:s", "srt", "-f", "srt", "pipe:1"])
        .output()
        .unwrap();
    assert!(
        extracted.status.success(),
        "{}",
        String::from_utf8_lossy(&extracted.stderr)
    );
    let embedded = parse_srt(std::str::from_utf8(&extracted.stdout).unwrap()).unwrap();
    let sidecar = parse_srt(&std::fs::read_to_string(srt).unwrap()).unwrap();
    assert_eq!(
        embedded.cues, sidecar.cues,
        "subtitle text or timing changed"
    );
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scripts/check-macos-subtitles.swift");
    assert!(Command::new("xcrun")
        .arg("swift")
        .arg(script)
        .arg(video)
        .arg(srt)
        .arg(language)
        .status()
        .unwrap()
        .success());
}

async fn check_japanese_subtitles(stt: &str, soft_mux: bool) {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("앱 데이터");
    let app = runtime(&data);
    let source = temp.path().join("일본어 음성.aiff");
    let output = temp.path().join("자막");
    assert!(Command::new("/usr/bin/say")
        .args(["-v", "Kyoko", "-r", "165", "-o"])
        .arg(&source)
        .arg("今日はとても良い天気です。明日は東京に行きます。")
        .status()
        .unwrap()
        .success());
    let original = hash(&source, false);
    let request = |subtitle: serde_json::Value| {
        serde_json::from_value::<SubmitJobInput>(json!({
            "source_path":source, "output_directory":output, "stages":[], "subtitle":subtitle,
            "private_mode":std::env::var_os("HINOMO_TEST_MODELS_DIR").is_some()
        }))
        .unwrap()
    };
    let unsupported = request(json!({"stt_engine_id":"unknown-stt"}));
    assert!(app
        .submit_job(unsupported, |_| {})
        .unwrap_err()
        .contains("unsupported STT Engine"));
    install_one(&app, stt).await;
    let weights: serde_json::Value = if stt == WHISPERX {
        serde_json::from_str(include_str!(
            "../../../../engines/stt-whisperx/macos-arm64/weights.json"
        ))
        .unwrap()
    } else {
        let all: serde_json::Value =
            serde_json::from_str(include_str!("../../../../engines/sdk/upscale_weights.json"))
                .unwrap();
        all[stt].clone()
    };
    for name in weights.as_object().unwrap().keys() {
        seed_weight(&data, stt, name);
    }
    let remote = request(json!({"stt_engine_id":stt,"remote_profile_id":"unused"}));
    assert!(app
        .submit_job(remote, |_| {})
        .unwrap_err()
        .contains("remote Translation Profile not found"));
    let no_video = request(json!({"stt_engine_id":stt, "write_srt":true, "soft_mux":true}));
    assert!(app
        .submit_job(no_video, |_| {})
        .unwrap_err()
        .contains("Embedding subtitles on Apple Silicon requires a video stage"));
    // A standalone SRT has no video encoder requirement.
    app.set_media_tools(MediaTools::new(
        temp.path().join("missing-ffmpeg"),
        temp.path().join("missing-ffprobe"),
    ));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let summary = app
        .submit_job(
            request(json!({"stt_engine_id":stt, "source_language":"ja", "write_srt":true})),
            move |event| {
                let _ = tx.send(event);
            },
        )
        .unwrap();
    assert!(summary.codec.is_none());
    let completed = terminal(&mut rx).await;
    assert_eq!(completed.state, "completed", "{completed:#?}");
    assert_eq!(completed.outputs.len(), 1);
    let path = &completed.outputs[0].path;
    assert_eq!(path.extension().unwrap(), "srt");
    let content = std::fs::read_to_string(path).unwrap();
    assert!(
        content.contains("天気") && content.contains("東京") && content.contains(" --> "),
        "{content:?}"
    );
    eprintln!("SRT: {content:?}");
    assert_eq!(hash(&source, false), original);
    let item = engine(&app, stt);
    assert!(
        item.weights_ready && item.weights_managed && item.unavailable_reason.is_none(),
        "{:?}: {}",
        item.unavailable_reason,
        item.weights_note
    );
    // A combined job must keep both the video and the original-language sidecar.
    let (tools, _) = MediaTools::discover(None, None).unwrap();
    let movie = temp.path().join("음성 포함 영상.mp4");
    assert!(Command::new(tools.ffmpeg_path())
        .args([
            "-v",
            "error",
            "-nostdin",
            "-n",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x96:rate=2:duration=5",
            "-i"
        ])
        .arg(&source)
        .args([
            "-t",
            "5",
            "-af",
            "apad",
            "-c:v",
            "h264_videotoolbox",
            "-allow_sw",
            "0",
            "-c:a",
            "aac"
        ])
        .arg(&movie)
        .status()
        .unwrap()
        .success());
    app.set_media_tools(tools.clone());
    install_one(&app, TSPAN).await;
    seed_weight(&data, TSPAN, "tspan_2x.pth");
    let mut combined = request(json!({"stt_engine_id":stt, "write_srt":true, "soft_mux":soft_mux}));
    combined.source_path = movie.clone();
    combined.codec = VideoCodec::Hevc;
    combined.stages = serde_json::from_value(json!([{
        "stage":"upscaling","engine_id":TSPAN,"scale":2,"tile_size":128,"tile_overlap":8
    }]))
    .unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.submit_job(combined, move |event| {
        let _ = tx.send(event);
    })
    .unwrap();
    let result = terminal(&mut rx).await;
    assert_eq!(result.state, "completed", "{result:#?}");
    assert_eq!(result.outputs.len(), 2, "{result:#?}");
    let artifact = |ext: &str| {
        result
            .outputs
            .iter()
            .find(|file| file.path.extension().is_some_and(|v| v == ext))
            .unwrap()
            .path
            .clone()
    };
    let video = artifact("mp4");
    verify_with_duration(&video, VideoCodec::Hevc, (320, 192), 10, true, 5000);
    assert_eq!(hash(&movie, true), hash(&video, true));
    verify_japanese_subtitles(&tools, &video, &artifact("srt"), soft_mux);
    let min_size = if stt == WHISPERX {
        4_350_000_000
    } else {
        1_500_000_000
    };
    assert!(app.clear_engine_weights(stt.into()).unwrap() > min_size);
    assert!(!engine(&app, stt).weights_ready);
}

/// The actual HTTP client talks only to a one-shot local OpenAI-compatible fixture.
fn translation_fixture() -> (String, std::thread::JoinHandle<Vec<String>>) {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let endpoint = format!(
        "http://{}/v1/chat/completions",
        listener.local_addr().unwrap()
    );
    let handle = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(15)))
            .unwrap();
        let mut reader = BufReader::new(&socket);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert!(reader.read_line(&mut headers).unwrap() != 0);
        }
        let headers = headers.to_ascii_lowercase();
        assert!(headers.starts_with("post /v1/chat/completions "));
        assert!(headers.contains("authorization: bearer test-only-key\r\n"));
        let size = headers
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .unwrap();
        let mut bytes = vec![0; size.parse().unwrap()];
        reader.read_exact(&mut bytes).unwrap();
        let payload: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(payload["model"], "translation-test");
        let messages = &payload["messages"];
        assert!(messages[0]["content"].as_str().unwrap().contains("into ko"));
        let prompt: serde_json::Value =
            serde_json::from_str(messages[1]["content"].as_str().unwrap()).unwrap();
        let lines: Vec<String> = serde_json::from_value(prompt["lines"].clone()).unwrap();
        assert!(lines.join(" ").contains("Boston"));
        let translated = lines
            .iter()
            .map(
                |line| match (line.contains("weather"), line.contains("Boston")) {
                    (true, true) => "오늘은 날씨가 좋습니다. 내일은 보스턴에 갑니다.",
                    (true, false) => "오늘은 날씨가 좋습니다.",
                    (false, true) => "내일은 보스턴에 갑니다.",
                    _ => panic!("unexpected test transcript"),
                },
            )
            .collect::<Vec<_>>()
            .join("\n");
        let response = json!({"choices":[{"message":{"content":translated}}]}).to_string();
        write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",response.len(),response).unwrap();
        lines
    });
    (endpoint, handle)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
#[ignore = "Apple Silicon, Samantha voice, cached WhisperX and TSPAN weights, VideoToolbox and AVPlayer"]
async fn macos_multilingual_subtitles() {
    use hinomo_desktop::runtime::SaveTranslationProfileInput;
    use hinomo_runtime::{keyring::MemorySecretStore, translate::OpenAiTransport};

    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let tools = MediaTools::discover_verified(None, Some(&data)).unwrap().0;
    let secrets = Arc::new(MemorySecretStore::default());
    let client = OpenAiTransport::new(secrets.clone(), Duration::from_secs(20)).unwrap();
    let app = AppRuntime::new_with_services(
        data.clone(),
        resolve_engines_dir(),
        Arc::new(AppleSilicon::default()),
        Arc::new(GithubUvProvider::new().unwrap()),
        tools.clone(),
        None,
        secrets,
        Arc::new(client),
    )
    .unwrap();
    let weights: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../engines/stt-whisperx/macos-arm64/weights.json"
    ))
    .unwrap();
    for name in weights.as_object().unwrap().keys() {
        seed_weight(&data, WHISPERX, name);
    }
    seed_weight(&data, TSPAN, "tspan_2x.pth");
    for id in [TSPAN, WHISPERX] {
        install_one(&app, id).await;
    }

    let speech = temp.path().join("en.aiff");
    let source = temp.path().join("en.mp4");
    assert!(Command::new("/usr/bin/say")
        .args(["-v", "Samantha", "-r", "160", "-o"])
        .arg(&speech)
        .arg("Today the weather is beautiful. Tomorrow we are going to Boston.")
        .status()
        .unwrap()
        .success());
    assert!(Command::new(tools.ffmpeg_path())
        .args([
            "-v",
            "error",
            "-nostdin",
            "-n",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x96:rate=2:duration=5",
            "-i"
        ])
        .arg(&speech)
        .args([
            "-t",
            "5",
            "-af",
            "apad",
            "-c:v",
            "h264_videotoolbox",
            "-allow_sw",
            "0",
            "-c:a",
            "aac"
        ])
        .arg(&source)
        .status()
        .unwrap()
        .success());

    let (endpoint, server) = translation_fixture();
    app.save_translation_profile(SaveTranslationProfileInput {
        id: Some("test-local".into()),
        name: "local".into(),
        base_url: endpoint,
        model: "translation-test".into(),
        is_local: true,
        api_key: Some("test-only-key".into()),
        clear_api_key: false,
    })
    .unwrap();
    let input: SubmitJobInput = serde_json::from_value(json!({
        "source_path":source, "output_directory":temp.path().join("out"), "private_mode":true,
        "stages":[{"stage":"upscaling","engine_id":TSPAN,"scale":2,"tile_size":128,"tile_overlap":8}],
        "subtitle":{"stt_engine_id":WHISPERX,"source_language":"auto","target_language":"ko",
            "local_only":true,"local_profile_id":"test-local","write_srt":true,
            "dual_subtitles":true,"soft_mux":true}
    })).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.submit_job(input, move |e| {
        let _ = tx.send(e);
    })
    .unwrap();
    let event = terminal(&mut rx).await;
    assert_eq!(event.state, "completed", "{event:?}");
    assert_eq!(event.untranslated_count, 0);
    assert_eq!(event.outputs.len(), 3);
    let originals = server.join().unwrap();
    let output = |suffix: &str| {
        &event
            .outputs
            .iter()
            .find(|o| o.path.to_string_lossy().ends_with(suffix))
            .unwrap()
            .path
    };
    let subtitles =
        |suffix: &str| parse_srt(&std::fs::read_to_string(output(suffix)).unwrap()).unwrap();
    let primary = subtitles(".ko.srt");
    let dual = subtitles(".dual.srt");
    assert_eq!(primary.cues.len(), originals.len());
    assert_eq!(dual.cues.len(), originals.len());
    for (i, line) in originals.iter().enumerate() {
        assert_eq!(dual.cues[i].range, primary.cues[i].range);
        assert_eq!(
            dual.cues[i].text,
            format!("{}\n{}", primary.cues[i].text, line)
        );
    }
    assert!(primary.cues.iter().any(|cue| cue.text.contains("보스턴")));
    assert_eq!(hash(&source, true), hash(output(".mp4"), true));
    verify_subtitle_track(&tools, output(".mp4"), output(".ko.srt"), true, "ko", "kor");
}

fn rgb_crop(path: &Path, crop: &str) -> Vec<u8> {
    let (tools, _) = MediaTools::discover(None, None).unwrap();
    let sample = Command::new(tools.ffmpeg_path())
        .args(["-v", "error", "-nostdin", "-xerror", "-i"])
        .arg(path)
        .args([
            "-vf",
            crop,
            "-fps_mode",
            "passthrough",
            "-pix_fmt",
            "rgb24",
            "-f",
            "rawvideo",
            "-",
        ])
        .output()
        .unwrap();
    assert!(sample.status.success(), "{:?}", sample.stderr);
    sample.stdout
}

fn verify_diffueraser_mask(source: &Path, result: &Path) {
    // The mask is x=96..160, y=60..100. Sample the white mark and an
    // unmasked strip far from its edges. H.264 is lossy even outside the mask.
    for (crop, inside) in [("crop=32:16:112:72", true), ("crop=32:16:32:72", false)] {
        let original = rgb_crop(source, crop);
        let restored = rgb_crop(result, crop);
        const N: usize = 32 * 16 * 3;
        assert_eq!(original.len(), 22 * N);
        assert_eq!(restored.len(), original.len());
        for (i, (before, after)) in original
            .as_chunks::<N>()
            .0
            .iter()
            .zip(restored.as_chunks::<N>().0)
            .enumerate()
        {
            let delta: usize = before
                .iter()
                .zip(after)
                .map(|(&a, &b)| usize::from(a.abs_diff(b)))
                .sum();
            if inside {
                assert!(delta > 20 * N, "mark unchanged in frame {i}");
                let total: usize = after.iter().map(|&v| usize::from(v)).sum();
                assert!(total > 16 * N, "black DiffuEraser mask in frame {i}");
            } else {
                assert!(
                    delta < 10 * N,
                    "outside mask changed in frame {i}: mean error {}",
                    delta / N
                );
            }
        }
    }
}

fn verify_private_export_cleanup(app: AppRuntime, data: &Path, source: &Path) {
    let current = app.list_jobs().unwrap();
    assert_eq!(current.len(), 1);
    assert!(current[0].private_mode && current[0].source_media == "[private]");
    drop(app);
    assert!(runtime(data).list_jobs().unwrap().is_empty());
    let database = std::fs::read(data.join("hinomo.sqlite")).unwrap();
    let file = source.file_name().unwrap().as_encoded_bytes();
    assert!(!database.windows(file.len()).any(|chunk| chunk == file));
    assert!(!data
        .join("private")
        .read_dir()
        .unwrap()
        .flatten()
        .any(|entry| entry.path().is_dir()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
#[ignore = "installs official DiffuEraser (non-commercial ProPainter), requires cached HINOMO_TEST_MODELS_DIR"]
async fn macos_diffueraser() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("앱 데이터");
    let app = runtime(&data);
    let source = fixture_at_rate(temp.path(), "256x160", 1, true, 22);
    let original = hash(&source, false);
    let managed_source = data.join("sources/diffueraser/8e6f279ac7531e27ad1849c6f8dab5372a8597e7");
    let pending = engine(&app, DIFFU);
    assert!(pending.installable && pending.non_commercial);
    assert!(pending.paths.unwrap().source_missing);
    assert!(app
        .install_engine(DIFFU.into(), false, |_| {})
        .await
        .unwrap_err()
        .contains("license"));
    assert!(!managed_source.exists());
    let bytes = seed_cached_set(
        &data,
        DIFFU,
        "",
        include_str!("../../../../engines/watermark-diffueraser/macos-arm64/weights.json"),
        21,
    );
    install_one(&app, DIFFU).await;
    let item = engine(&app, DIFFU);
    assert!(
        item.weights_ready && item.weights_managed,
        "{}",
        item.weights_note
    );
    assert_eq!(item.weights_bytes, bytes);
    let paths = item.paths.unwrap();
    assert_eq!(paths.source_origin, "managed");
    assert_eq!(paths.source_dir.as_ref(), Some(&managed_source));
    assert!(!paths.source_missing && paths.error.is_none(), "{paths:?}");
    assert!(managed_source.join("run_diffueraser.py").is_file());
    assert_eq!(paths.model_dir, data.join("models").join(DIFFU));

    let stages = json!([{
        "stage":"watermark_removal", "engine_id":DIFFU, "mask_regions":[[0.375,0.375,0.25,0.25]],
        "crop_padding":0, "chunk_frames":22, "max_img_size":512, "num_inference_steps":2,
        "allow_download":false, "dry_run_inpaint":false
    }]);
    // Private progress redacts model-specific labels. Check the official video
    // steps in the non-private preview with weight downloads disabled.
    for cancel in [true, false] {
        let sample = serde_json::from_value(json!({
            "source_path":source, "start_ms":0, "end_ms":1000, "frame_samples":2,
            "private_mode":cancel, "stages":stages
        }))
        .unwrap();
        let mut messages = Vec::new();
        let result = app
            .run_preview_sample_with_progress(sample, |event| {
                assert_ne!(event.phase, "downloading");
                if event.phase == "processing" {
                    if cancel && messages.is_empty() {
                        app.cancel_preview_sample().unwrap();
                    }
                    messages.push(event.message);
                }
            })
            .await;
        if cancel {
            assert!(!messages.is_empty() && result.unwrap_err().to_lowercase().contains("cancel"));
        } else {
            let preview = result.unwrap_or_else(|e| panic!("{e}, progress: {messages:?}"));
            for label in ["ProPainter", "DiffuEraser PCM", "DiffuEraser MPS"] {
                assert!(
                    messages.iter().any(|m| m.contains(label)),
                    "missing {label}: {messages:?}"
                );
            }
            assert_eq!((preview.width, preview.height), (256, 160));
            assert_eq!(preview.frames.len(), 2);
            assert!(preview
                .frames
                .iter()
                .all(|pair| pair.before_data_url != pair.after_data_url));
        }
        assert!(app.list_active_operations().is_empty());
        assert!(app.list_jobs().unwrap().is_empty());
    }
    let mut request = job(
        &source,
        &temp.path().join("내보내기"),
        VideoCodec::H264,
        true,
    );
    request.stages = serde_json::from_value(stages).unwrap();
    let path = private_h264_export(&app, &request, (256, 160), 22).await;
    verify_diffueraser_mask(&source, &path);
    assert_eq!(hash(&source, false), original);
    let sentinel = paths.model_dir.join("user.txt");
    std::fs::write(&sentinel, b"keep").unwrap();
    assert_eq!(app.clear_engine_weights(DIFFU.into()).unwrap(), bytes);
    check_private_missing_weights(&app, DIFFU, request).await;
    assert_eq!(std::fs::read(sentinel).unwrap(), b"keep");
    assert!(managed_source.join("run_diffueraser.py").is_file());
    verify_private_export_cleanup(app, &data, &source);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
#[ignore = "installs ProPainterX (non-commercial S-Lab license), runs RAFT and restoration on MPS"]
async fn macos_propainterx() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("앱 데이터");
    let app = runtime(&data);
    let source = short_fixture(temp.path());
    let output = temp.path().join("내보내기");
    let original = hash(&source, false);
    assert!(app.install_engine(PRO.into(), false, |_| {}).await.is_err());
    install_one(&app, PRO).await;
    for file in [
        "ProPainter.pth",
        "raft-things.pth",
        "recurrent_flow_completion.pth",
    ] {
        seed_weight(&data, PRO, file);
    }
    let stages = json!([{
        "stage":"watermark_removal", "engine_id":PRO, "mask_regions":[[0.25,0.25,0.25,0.25]],
        "keep_zones":[[0.3,0.3,0.05,0.05]], "crop_padding":8, "raft_iter":1,
        "neighbor_length":2, "ref_stride":2, "subvideo_length":8, "mask_dilation":0
    }]);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let private = std::env::var_os("HINOMO_TEST_MODELS_DIR").is_some();
    app.submit_job(serde_json::from_value(json!({
        "source_path":source, "output_directory":output, "private_mode":private, "codec":"h264", "stages":stages
    })).unwrap(), move |event| { let _ = tx.send(event); }).unwrap();
    let completed = terminal(&mut rx).await;
    assert_eq!(completed.state, "completed", "{completed:#?}");
    let path = &completed.outputs[0].path;
    verify_with_duration(path, VideoCodec::H264, (160, 96), 4, true, 1000);
    // A non-finite ProPainterX prediction used to produce a correctly encoded
    // black rectangle. Sample the colorful test pattern inside the mask, away
    // from the keep zone and compression artifacts near the edges.
    let sample = rgb_crop(path, "crop=12:12:60:30");
    const SAMPLE_SIZE: usize = 12 * 12 * 3;
    let (frames, remainder) = sample.as_chunks::<SAMPLE_SIZE>();
    assert!(remainder.is_empty());
    assert_eq!(frames.len(), 4);
    for (i, rgb) in frames.iter().enumerate() {
        let total: usize = rgb.iter().map(|&n| usize::from(n)).sum();
        assert!(
            total > 16 * SAMPLE_SIZE,
            "black ProPainterX mask in frame {i}"
        );
    }
    assert_eq!(hash(&source, true), hash(path, true));
    assert_eq!(hash(&source, false), original);
    assert!(engine(&app, PRO).weights_ready);
    if private {
        verify_private_export_cleanup(app, &data, &source);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
#[ignore = "installs LaMa and TSPAN, uses the real models on Apple MPS and VideoToolbox"]
async fn macos_lama_tspan() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("앱 데이터");
    let app = runtime(&data);
    let source = short_fixture(temp.path());
    let output = temp.path().join("내보내기");
    let original = hash(&source, false);
    for (id, file) in [(LAMA, "big-lama.pt"), (TSPAN, "tspan_2x.pth")] {
        install_one(&app, id).await;
        seed_weight(&data, id, file);
    }
    let stages = json!([
        {"stage":"watermark_removal", "engine_id": LAMA, "mask_regions":[[0.25,0.25,0.25,0.25]], "crop_padding":8},
        {"stage":"upscaling", "engine_id":TSPAN, "scale":2, "tile_size":128, "tile_overlap":8}
    ]);
    let preview = app.run_preview_sample(serde_json::from_value(json!({
        "source_path":source, "start_ms":0, "end_ms":1000, "frame_samples":2, "private_mode":false, "stages":stages
    })).unwrap()).await.unwrap();
    assert_eq!(preview.frames.len(), 2);
    for id in [LAMA, TSPAN] {
        let item = engine(&app, id);
        assert!(
            item.weights_ready && item.weights_managed,
            "{id}: {}",
            item.weights_note
        );
    }
    assert!(app.list_jobs().unwrap().is_empty());
    // Interrupt publication, then resume both checkpoints without relying on a saved executable path.
    std::fs::write(&output, b"do not overwrite").unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let summary = app.submit_job(serde_json::from_value(json!({
        "source_path":source, "output_directory":output, "private_mode":false, "codec":"hevc", "stages":stages
    })).unwrap(), move |event| { let _ = tx.send(event); }).unwrap();
    let failed = terminal(&mut rx).await;
    assert_eq!(failed.state, "failed", "{failed:?}");
    assert!(
        failed.resumable && failed.completed_stages.len() == 2,
        "{failed:?}"
    );
    assert_eq!(std::fs::read(&output).unwrap(), b"do not overwrite");
    // Both FFV1 artifacts are final for their stages. Removing only these test
    // environments must not block publication or trigger inference on resume.
    for id in [LAMA, TSPAN] {
        app.uninstall_engine(id).unwrap();
        assert!(!engine(&app, id).installed);
    }
    drop(app);
    std::fs::rename(&output, temp.path().join("original")).unwrap();
    let app = runtime(&data);
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.resume_job(&summary.id, move |event| {
        let _ = tx.send(event);
    })
    .unwrap();
    let completed = terminal(&mut rx).await;
    assert_eq!(completed.state, "completed", "{completed:#?}");
    let path = &completed.outputs[0].path;
    verify_with_duration(path, VideoCodec::Hevc, (320, 192), 4, true, 1000);
    assert_eq!(hash(&source, true), hash(path, true));
    assert_eq!(hash(&source, false), original);
    for id in [LAMA, TSPAN] {
        let sentinel = data.join("models").join(id).join("unrelated.txt");
        std::fs::write(&sentinel, b"keep").unwrap();
        assert!(app.clear_engine_weights(id.into()).unwrap() > 0);
        assert_eq!(std::fs::read(sentinel).unwrap(), b"keep");
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "runs three real kiyo-v4 jobs including a 60-second 1080p sample"]
async fn macos_queue() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("Application Support");
    let app = runtime(&data);
    let output = temp.path().join("결과 폴더");
    let base = fixture(temp.path(), "1280x720", 10, true);
    let clip = fixture(temp.path(), "1920x1080", 5, true);
    let long = fixture(temp.path(), "1920x1080", 60, false);
    let sources = [&base, &clip, &long];
    let originals = sources.map(|path| hash(path, false));
    install(&app).await;
    // A private job must never be the downloader. Prepare weights in this
    // disposable profile before waiting for a real CLI process to cancel.
    if std::env::var_os("HINOMO_TEST_MODELS_DIR").is_some() {
        seed_kiyo(&data);
    } else {
        let sample = app
            .run_preview_sample(preview(&base, 1, false))
            .await
            .unwrap();
        assert_eq!(sample.frames.len(), 3);
    }
    assert!(engine(&app, V4).weights_ready);
    cancel_active_restore(&app, job(&base, &output, VideoCodec::H264, true)).await;
    let mut section = job(&clip, &output, VideoCodec::Hevc, true);
    section.clip_range = Some(hinomo_desktop::runtime::ClipRangeInput {
        start_ms: 1100,
        end_ms: 4100,
    });
    let jobs = [
        job(&base, &output, VideoCodec::H264, false),
        section,
        job(&long, &output, VideoCodec::H264, false),
    ];
    let now = Instant::now();
    let mut receivers = Vec::new();
    for job in jobs {
        let (tx, rx) = mpsc::unbounded_channel();
        let summary = app
            .submit_job(job, move |event| {
                let _ = tx.send(event);
            })
            .unwrap();
        receivers.push((summary.id, rx));
    }
    let mut movies = Vec::new();
    for (index, (id, mut rx)) in receivers.into_iter().enumerate() {
        let result = terminal(&mut rx).await;
        eprintln!(
            "job {} {} in {:.2}s since submission",
            index + 1,
            result.state,
            now.elapsed().as_secs_f64()
        );
        assert_eq!(result.job_id, id);
        assert_eq!(result.state, "completed", "{result:#?}");
        assert_eq!(result.outputs.len(), 1);
        let path = &result.outputs[0].path;
        // macOS exposes TMPDIR under /var, which resolves to /private/var.
        let published = path.canonicalize().unwrap();
        let expected = output.canonicalize().unwrap();
        assert_eq!(published.parent(), Some(expected.as_path()), "{path:?}");
        match index {
            0 => {
                verify(path, VideoCodec::H264, (1280, 720), 300, true);
                assert_eq!(hash(&base, true), hash(path, true));
            }
            1 => verify(path, VideoCodec::Hevc, (1920, 1080), 90, true),
            _ => verify(path, VideoCodec::H264, (1920, 1080), 1800, false),
        }
        assert_eq!(originals[index], hash(sources[index], false));
        movies.push(published);
    }
    let playback =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../scripts/check-macos-video.swift");
    assert!(Command::new("/usr/bin/xcrun")
        .arg("swift")
        .arg(playback)
        .args(movies)
        .status()
        .unwrap()
        .success());
    drop(app);
    let restarted = runtime(&data);
    assert_eq!(restarted.list_jobs().unwrap().len(), 2);
    let bytes = std::fs::read(data.join("hinomo.sqlite")).unwrap();
    let private_name = clip.file_name().unwrap().as_encoded_bytes();
    assert!(!bytes.windows(private_name.len()).any(|s| s == private_name));
    assert!(!data
        .join("private")
        .read_dir()
        .unwrap()
        .flatten()
        .any(|e| e.path().is_dir()));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires Apple Silicon and real kiyo-v4 inference, tests interruptions and restart"]
async fn macos_recovery() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("Application Support");
    let app = runtime(&data);
    let path = fixture(temp.path(), "1280x720", 3, true);
    let output = temp.path().join("결과 폴더");
    let original = hash(&path, false);
    install(&app).await;
    // Block publication without changing or deleting any pre-existing output.
    std::fs::write(&output, b"existing output").unwrap();
    let mut ids = vec![];
    for _ in 0..2 {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let summary = app
            .submit_job(job(&path, &output, VideoCodec::H264, false), move |e| {
                let _ = tx.send(e);
            })
            .unwrap();
        let failed = terminal(&mut rx).await;
        assert_eq!(failed.state, "failed", "{failed:?}");
        assert!(failed.resumable, "{failed:?}");
        assert_eq!(failed.completed_stages.len(), 1, "{failed:?}");
        assert_eq!(std::fs::read(&output).unwrap(), b"existing output");
        ids.push(summary.id);
    }
    drop(app);
    std::fs::rename(&output, temp.path().join("original")).unwrap();
    let restarted = runtime(&data);
    let (tx, mut rx) = mpsc::unbounded_channel();
    restarted
        .resume_job(&ids[0], move |e| {
            let _ = tx.send(e);
        })
        .unwrap();
    let completed = terminal(&mut rx).await;
    assert_eq!(completed.state, "completed", "{completed:?}");
    verify(
        &completed.outputs[0].path,
        VideoCodec::H264,
        (1280, 720),
        90,
        true,
    );
    assert_eq!(hash(&path, false), original);
    // Mutate only a test-owned copy and verify the persisted identity gate.
    std::fs::write(&path, b"changed fixture").unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    restarted
        .resume_job(&ids[1], move |e| {
            let _ = tx.send(e);
        })
        .unwrap();
    let rejected = terminal(&mut rx).await;
    assert_eq!(rejected.state, "failed");
    assert!(rejected.failure.unwrap().contains("changed"));
    assert_eq!(std::fs::read_dir(&output).unwrap().count(), 1);
}
