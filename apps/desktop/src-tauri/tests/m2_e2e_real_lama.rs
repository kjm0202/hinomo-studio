use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use hinomo_desktop::runtime::{AppRuntime, ClipRangeInput, PreviewSampleInput, SubmitJobInput};
use hinomo_media::{ArtifactExpectation, MediaTools, NvencCodec};
use hinomo_runtime::{
    catalog::EngineCatalog,
    installer::{EngineInstaller, GithubUvProvider},
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

// Both tests configure process-wide cache paths when run directly with --ignored.
static E2E_ENV: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const ROI: [f64; 4] = [0.72, 0.78, 0.22, 0.14];
const CROP_PADDING: u32 = 64;

fn query_gpu_vram() -> (u64, u64) {
    let output = Command::new("nvidia-smi")
        .args([
            "--id=0",
            "--query-gpu=memory.used,memory.free",
            "--format=csv,noheader,nounits",
        ])
        .output()
        .expect("nvidia-smi must succeed");
    assert!(output.status.success(), "nvidia-smi failed");
    let text = String::from_utf8_lossy(&output.stdout);
    let mut parts = text
        .trim()
        .split(',')
        .map(|part| part.trim().parse::<u64>().unwrap());
    (parts.next().unwrap(), parts.next().unwrap())
}

fn generate_watermarked_video(path: &Path) {
    let output = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=1280x720:rate=30",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-t",
            "4",
            "-vf",
            "drawbox=x=iw*0.72:y=ih*0.78:w=iw*0.22:h=ih*0.14:color=white@1.0:t=fill",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-ac",
            "2",
            "-ar",
            "48000",
        ])
        .arg(path)
        .output()
        .expect("ffmpeg input generation failed");
    assert!(
        output.status.success(),
        "ffmpeg input failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run_python_check(python: &Path, code: &str, args: &[&str]) -> String {
    let output = Command::new(python)
        .arg("-c")
        .arg(code)
        .args(args)
        .output()
        .expect("failed to launch installed engine python");
    assert!(
        output.status.success(),
        "python check failed:\nSTDOUT: {}\nSTDERR: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn decode_data_url_png(data_url: &str) -> Vec<u8> {
    let b64 = data_url
        .strip_prefix("data:image/png;base64,")
        .expect("expected PNG data URL");
    BASE64.decode(b64).expect("invalid base64 PNG")
}

fn count_subdirs(dir: &Path) -> usize {
    if !dir.exists() {
        return 0;
    }
    fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .count()
}

#[tokio::test]
#[ignore = "real RTX GPU + network download E2E test for M2 Wave 3"]
async fn m2_wave3_real_lama_cuda_vertical_e2e() {
    let _env = E2E_ENV.lock().await;
    let temp = tempfile::tempdir().unwrap();
    let temp_root = temp.path().to_owned();

    let data_dir = temp_root.join("data");
    let torch_cache = temp_root.join("torch-cache");
    let output_dir = temp_root.join("outputs");
    fs::create_dir_all(&torch_cache).unwrap();
    fs::create_dir_all(&output_dir).unwrap();

    // Isolate LaMa weights cache inside temp_root as well.
    std::env::set_var("HINOMO_DATA_DIR", &data_dir);
    std::env::set_var("TORCH_HOME", &torch_cache);

    let engines_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../engines")
        .canonicalize()
        .unwrap();
    std::env::set_var("HINOMO_ENGINES_DIR", &engines_dir);

    let (vram_initial_used, vram_initial_free) = query_gpu_vram();
    println!(
        "[E2E] Initial VRAM: used={} MiB, free={} MiB",
        vram_initial_used, vram_initial_free
    );

    let runtime = AppRuntime::initialize_default().expect("AppRuntime::initialize_default");

    assert!(matches!(
        runtime.compute_backend(),
        hinomo_runtime::installer::ComputeBackend::Cuda
    ));
    assert_eq!(
        runtime.encoder_backend(),
        hinomo_media::VideoEncoderBackend::Nvenc
    );

    // Step 1: Real EngineInstaller::install via GithubUvProvider
    let install_start = Instant::now();
    let install_status = runtime
        .install_engine("watermark-lama".into(), true, |progress| {
            println!("[E2E][install] {:?}: {}", progress.phase, progress.message);
        })
        .await
        .expect("watermark-lama install failed");
    let install_secs = install_start.elapsed().as_secs_f64();
    assert!(install_status.installed);
    assert!(install_status.disk_bytes > 0);
    println!(
        "[E2E] Install OK in {:.2}s, disk_bytes={} ({:.1} MiB), venv={:?}",
        install_secs,
        install_status.disk_bytes,
        install_status.disk_bytes as f64 / (1024.0 * 1024.0),
        install_status.venv_path
    );

    // Verify status & resolve_engine_command directly
    let installer = EngineInstaller::new(
        data_dir.join("engines-env"),
        &engines_dir,
        EngineCatalog::builtin().unwrap(),
        Arc::new(GithubUvProvider::new().unwrap()),
    );
    let direct_status = installer.status("watermark-lama").unwrap();
    assert!(direct_status.installed);
    assert!(direct_status.disk_bytes > 0);
    let resolved_cmd = installer.resolve_engine_command("watermark-lama").unwrap();
    println!(
        "[E2E] Resolved EngineCommand: program={:?}, args={:?}",
        resolved_cmd.program, resolved_cmd.args
    );

    // Verify CUDA + Blackwell sm_120 kernel execution inside the isolated venv
    let cuda_info = run_python_check(
        &resolved_cmd.program,
        r#"
import json, torch
assert torch.cuda.is_available() and torch.version.cuda, "CUDA not available"
assert not getattr(torch.version, "hip", None), "expected a CUDA build"
cap = torch.cuda.get_device_capability(0)
x = torch.randn((256, 256), device="cuda")
y = torch.matmul(x, x)
torch.cuda.synchronize()
assert torch.isfinite(y).all().item(), "non-finite GPU matmul"
print(json.dumps({
    "torch": torch.__version__,
    "cuda_version": torch.version.cuda,
    "device": torch.cuda.get_device_name(0),
    "capability": list(cap),
    "matmul_finite": bool(torch.isfinite(y).all().item()),
}))
"#,
        &[],
    );
    println!("[E2E] CUDA check: {cuda_info}");

    // Step 2: Generate 1280x720 30fps 4s watermarked video + 48kHz stereo AAC
    let input_path = temp_root.join("input.mp4");
    generate_watermarked_video(&input_path);
    let probed = runtime.probe_media(input_path.clone()).await.unwrap();
    assert_eq!(
        (probed.media_info.width, probed.media_info.height),
        (1280, 720)
    );
    assert_eq!(probed.media_info.audio_codecs, vec!["aac"]);
    println!(
        "[E2E] Probed input: {}x{}, {}/{} fps, {:.2}s, video={}, audio={:?}",
        probed.media_info.width,
        probed.media_info.height,
        probed.media_info.frame_rate.numerator,
        probed.media_info.frame_rate.denominator,
        probed.media_info.duration_seconds,
        probed.media_info.video_codec,
        probed.media_info.audio_codecs
    );

    // Step 3: 2.0s PreviewSample with real SimpleLama CUDA (dry_run_inpaint = false)
    let preview_start = Instant::now();
    let preview = runtime
        .run_preview_sample(PreviewSampleInput {
            hardware_tier: None,
            stages: Vec::new(),
            source_path: input_path.clone(),
            start_ms: 1000,
            end_ms: 3000,
            mask_regions: vec![ROI],
            crop_padding: CROP_PADDING,
            dry_run_inpaint: false,
            private_mode: true,
            frame_samples: 3,
        })
        .await
        .expect("real PreviewSample failed");
    let preview_secs = preview_start.elapsed().as_secs_f64();
    assert_eq!((preview.width, preview.height), (1280, 720));
    assert_eq!(preview.frames.len(), 3);
    assert_eq!(count_subdirs(&data_dir.join("private")), 0);

    let before_png = temp_root.join("preview_before.png");
    let after_png = temp_root.join("preview_after.png");
    fs::write(
        &before_png,
        decode_data_url_png(&preview.frames[1].before_data_url),
    )
    .unwrap();
    fs::write(
        &after_png,
        decode_data_url_png(&preview.frames[1].after_data_url),
    )
    .unwrap();
    let roi_metrics_script = r#"
import json, sys, numpy as np
from PIL import Image
b = np.asarray(Image.open(sys.argv[1]).convert("RGB"), dtype=np.float32)
a = np.asarray(Image.open(sys.argv[2]).convert("RGB"), dtype=np.float32)
h, w = b.shape[:2]
x0, y0 = int(0.72 * w), int(0.78 * h)
x1, y1 = int((0.72 + 0.22) * w), int((0.78 + 0.14) * h)
roi_b, roi_a = b[y0:y1, x0:x1], a[y0:y1, x0:x1]
roi_diff = float(np.abs(roi_b - roi_a).mean())
roi_before_mean = float(roi_b.mean())
roi_after_mean = float(roi_a.mean())
outside_b = b[:int(0.5 * h), :int(0.5 * w)]
outside_a = a[:int(0.5 * h), :int(0.5 * w)]
outside_diff = float(np.abs(outside_b - outside_a).mean())
print(json.dumps({
    "roi_before_mean_rgb": round(roi_before_mean, 2),
    "roi_after_mean_rgb": round(roi_after_mean, 2),
    "roi_mean_abs_diff": round(roi_diff, 2),
    "outside_mean_abs_diff": round(outside_diff, 2),
}))
assert roi_before_mean > 240.0, f"expected white watermark before, got {roi_before_mean}"
assert roi_after_mean < 210.0 and roi_diff > 40.0, f"watermark not removed: after={roi_after_mean}, diff={roi_diff}"
"#;
    let preview_roi_metrics = run_python_check(
        &resolved_cmd.program,
        roi_metrics_script,
        &[before_png.to_str().unwrap(), after_png.to_str().unwrap()],
    );
    println!(
        "[E2E] PreviewSample OK in {:.2}s (3 frames, private_subdirs=0): {}",
        preview_secs, preview_roi_metrics
    );

    // Step 4: Full Job (ClipRange 500ms..3500ms, dry_run_inpaint=false, NVENC HEVC + AAC passthrough)
    let (vram_before_job_used, vram_before_job_free) = query_gpu_vram();
    let peak_used = Arc::new(AtomicU64::new(vram_before_job_used));
    let min_free = Arc::new(AtomicU64::new(vram_before_job_free));
    let stop_sampler = Arc::new(AtomicBool::new(false));
    let sampler_peak = peak_used.clone();
    let sampler_min_free = min_free.clone();
    let sampler_stop = stop_sampler.clone();
    let sampler_handle = tokio::spawn(async move {
        while !sampler_stop.load(Ordering::Relaxed) {
            let (used, free) = query_gpu_vram();
            sampler_peak.fetch_max(used, Ordering::Relaxed);
            sampler_min_free.fetch_min(free, Ordering::Relaxed);
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    });

    let (done_tx, mut done_rx) = mpsc::unbounded_channel();
    let job_start = Instant::now();
    let submitted = runtime
        .submit_job(
            SubmitJobInput {
                checkpoint_mode: Default::default(),
                source_path: input_path.clone(),
                output_directory: output_dir.clone(),
                clip_range: Some(ClipRangeInput {
                    start_ms: 500,
                    end_ms: 3500,
                }),
                stages: Vec::new(),
                hardware_tier: None,
                mask_regions: vec![ROI],
                crop_padding: CROP_PADDING,
                codec: NvencCodec::Hevc,
                private_mode: false,
                dry_run_inpaint: false,
                subtitle: None,
            },
            move |event| {
                let _ = done_tx.send(event);
            },
        )
        .expect("submit_job failed");

    let mut terminal_event = None;
    while let Some(event) = done_rx.recv().await {
        if event.state != "running" {
            terminal_event = Some(event);
            break;
        }
    }
    let job_secs = job_start.elapsed().as_secs_f64();
    stop_sampler.store(true, Ordering::Relaxed);
    let _ = sampler_handle.await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (vram_after_job_used, vram_after_job_free) = query_gpu_vram();

    let terminal = terminal_event.expect("missing terminal job event");
    assert_eq!(
        terminal.state, "completed",
        "job did not complete: {:?}",
        terminal.failure
    );
    assert_eq!(terminal.outputs.len(), 1);
    let final_mp4 = &terminal.outputs[0].path;
    let fps = 90.0 / job_secs;
    println!(
        "[E2E] Full Job {} completed in {:.2}s ({:.2} fps for 90 frames); VRAM used before/peak/after = {}/{}/{} MiB (free before/min/after = {}/{}/{} MiB)",
        submitted.id,
        job_secs,
        fps,
        vram_before_job_used,
        peak_used.load(Ordering::Relaxed),
        vram_after_job_used,
        vram_before_job_free,
        min_free.load(Ordering::Relaxed),
        vram_after_job_free
    );

    // FFprobe verification on final .mp4
    let tools = MediaTools::default();
    let final_info = tools
        .verify_artifact(
            final_mp4,
            &ArtifactExpectation {
                dimensions: Some((1280, 720)),
                video_codec: Some("hevc".into()),
                audio_codecs: Some(vec!["aac".into()]),
                duration_ms: Some((3000, 350)),
            },
        )
        .expect("final mp4 verification failed");
    println!(
        "[E2E] Final MP4 ffprobe: {}x{}, {}/{} fps, {:.3}s, video={}, audio={:?}, bytes={}",
        final_info.width,
        final_info.height,
        final_info.frame_rate.numerator,
        final_info.frame_rate.denominator,
        final_info.duration_seconds,
        final_info.video_codec,
        final_info.audio_codecs,
        fs::metadata(final_mp4).unwrap().len()
    );

    // Verify AAC audio decodes cleanly
    let audio_decode = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(final_mp4)
        .args(["-map", "0:a:0", "-f", "null", "-"])
        .output()
        .unwrap();
    assert!(
        audio_decode.status.success(),
        "audio decode failed: {}",
        String::from_utf8_lossy(&audio_decode.stderr)
    );

    // Verify ROI watermark removal on extracted frame from final .mp4 (at 1.5s = 2.0s in source)
    let src_mid = temp_root.join("final_src_mid.png");
    let out_mid = temp_root.join("final_out_mid.png");
    fs::write(
        &src_mid,
        tools.extract_frame_png(&input_path, 2000).unwrap(),
    )
    .unwrap();
    fs::write(&out_mid, tools.extract_frame_png(final_mp4, 1500).unwrap()).unwrap();
    let final_roi_metrics = run_python_check(
        &resolved_cmd.program,
        roi_metrics_script,
        &[src_mid.to_str().unwrap(), out_mid.to_str().unwrap()],
    );
    println!("[E2E] Final MP4 ROI metrics: {final_roi_metrics}");
    println!(
        "[GPU] Verified encoder: {}",
        NvencCodec::Hevc.encoder_for(runtime.encoder_backend())
    );

    // Verify intermediate FFV1 checkpoint workspace was cleaned up
    assert_eq!(count_subdirs(&data_dir.join("work")), 0);
    let jobs = runtime.list_jobs().unwrap();
    assert!(jobs
        .iter()
        .any(|job| job.id == submitted.id && job.state == "completed"));

    // Step 5: Uninstall watermark-lama and verify complete removal
    runtime
        .uninstall_engine("watermark-lama")
        .expect("uninstall_engine failed");
    let status_after = installer.status("watermark-lama").unwrap();
    assert!(!status_after.installed);
    assert_eq!(status_after.disk_bytes, 0);
    assert!(!data_dir
        .join("engines-env")
        .join("envs")
        .join("watermark-lama")
        .exists());
    println!(
        "[E2E] Uninstall OK: installed={}, disk_bytes={}",
        status_after.installed, status_after.disk_bytes
    );

    // Release SQLite/scheduler file locks before removing temp_root
    drop(runtime);
    drop(installer);

    temp.close().expect("failed to remove temp_root");
    assert!(!temp_root.exists());
    println!(
        "[E2E] Cleaned up {:?}: exists={}",
        temp_root,
        temp_root.exists()
    );
}

#[tokio::test]
#[ignore = "real AMD RX GPU + ROCm + AMD VCE E2E test"]
async fn m2_wave3_real_lama_rocm_vertical_e2e() {
    let _env = E2E_ENV.lock().await;
    use hinomo_runtime::installer::ComputeBackend;
    use hinomo_runtime::supervisor::{GpuMonitor, GpuVendor, RocmGpuMonitor};

    let monitor = RocmGpuMonitor::default();
    let gpu = monitor
        .device_info()
        .await
        .expect("AMD ROCm GPU must be detected via hipInfo");
    assert_eq!(gpu.vendor, GpuVendor::Amd);
    println!(
        "[E2E] Initial ROCm GPU: name={}, arch={:?}, hip_index={:?}, total={} MiB, free={} MiB",
        gpu.name, gpu.arch, gpu.hip_device_index, gpu.total_vram_mb, gpu.available_vram_mb
    );

    let temp = tempfile::tempdir().unwrap();
    let temp_root = temp.path().to_owned();

    let data_dir = temp_root.join("data");
    let torch_cache = temp_root.join("torch-cache");
    let output_dir = temp_root.join("outputs");
    fs::create_dir_all(&torch_cache).unwrap();
    fs::create_dir_all(&output_dir).unwrap();

    std::env::set_var("HINOMO_DATA_DIR", &data_dir);
    std::env::set_var("TORCH_HOME", &torch_cache);
    let engines_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../engines")
        .canonicalize()
        .unwrap();
    std::env::set_var("HINOMO_ENGINES_DIR", &engines_dir);

    let runtime = AppRuntime::initialize_default().expect("AppRuntime::initialize_default");
    assert!(
        matches!(runtime.compute_backend(), ComputeBackend::Rocm { .. }),
        "expected ROCm compute backend, got {:?}",
        runtime.compute_backend()
    );
    assert_eq!(
        runtime.encoder_backend(),
        hinomo_media::VideoEncoderBackend::Amf,
        "expected AMD VCE (AMF) encoder backend"
    );

    // Step 1: Real EngineInstaller::install via GithubUvProvider (ROCm wheels)
    let install_start = Instant::now();
    let install_status = runtime
        .install_engine("watermark-lama".into(), true, |progress| {
            println!("[E2E][install] {:?}: {}", progress.phase, progress.message);
        })
        .await
        .expect("watermark-lama ROCm install failed");
    let install_secs = install_start.elapsed().as_secs_f64();
    assert!(install_status.installed);
    assert!(install_status.disk_bytes > 0);
    println!(
        "[E2E] Install OK in {:.2}s, disk_bytes={} ({:.1} MiB), venv={:?}",
        install_secs,
        install_status.disk_bytes,
        install_status.disk_bytes as f64 / (1024.0 * 1024.0),
        install_status.venv_path
    );

    let installer = EngineInstaller::new(
        data_dir.join("engines-env"),
        &engines_dir,
        EngineCatalog::builtin().unwrap(),
        Arc::new(GithubUvProvider::new().unwrap()),
    )
    .with_compute_backend(runtime.compute_backend().clone());
    let resolved_cmd = installer.resolve_engine_command("watermark-lama").unwrap();

    // Verify ROCm/HIP kernel execution inside the isolated venv (targeting discrete GPU)
    let mut rocm_check_cmd = Command::new(&resolved_cmd.program);
    if let Some(idx) = gpu.hip_device_index {
        rocm_check_cmd.env("HIP_VISIBLE_DEVICES", idx.to_string());
    }
    let rocm_check_out = rocm_check_cmd
        .args([
            "-c",
            r#"
import json, torch
assert torch.cuda.is_available(), "ROCm/CUDA not available"
hip_ver = getattr(torch.version, "hip", None)
assert hip_ver, f"Expected ROCm build, got hip={hip_ver}"
x = torch.randn((256, 256), device="cuda")
y = torch.matmul(x, x)
torch.cuda.synchronize()
assert torch.isfinite(y).all().item(), "non-finite GPU matmul"
print(json.dumps({
    "torch": torch.__version__,
    "hip_version": hip_ver,
    "device": torch.cuda.get_device_name(0),
    "matmul_finite": bool(torch.isfinite(y).all().item()),
}))
"#,
        ])
        .output()
        .expect("failed to launch ROCm check");
    assert!(
        rocm_check_out.status.success(),
        "ROCm check failed:\nSTDOUT: {}\nSTDERR: {}",
        String::from_utf8_lossy(&rocm_check_out.stdout),
        String::from_utf8_lossy(&rocm_check_out.stderr)
    );
    let rocm_info = String::from_utf8_lossy(&rocm_check_out.stdout)
        .trim()
        .to_string();
    println!("[E2E] ROCm check: {rocm_info}");

    // Step 2: Generate 1280x720 30fps 4s watermarked video + 48kHz stereo AAC
    let input_path = temp_root.join("input.mp4");
    generate_watermarked_video(&input_path);
    let probed = runtime.probe_media(input_path.clone()).await.unwrap();
    assert_eq!(
        (probed.media_info.width, probed.media_info.height),
        (1280, 720)
    );

    // Step 3: 2.0s PreviewSample with real SimpleLama on ROCm
    let preview_start = Instant::now();
    let preview = runtime
        .run_preview_sample(PreviewSampleInput {
            hardware_tier: None,
            stages: Vec::new(),
            source_path: input_path.clone(),
            start_ms: 1000,
            end_ms: 3000,
            mask_regions: vec![ROI],
            crop_padding: CROP_PADDING,
            dry_run_inpaint: false,
            private_mode: true,
            frame_samples: 3,
        })
        .await
        .expect("real ROCm PreviewSample failed");
    let preview_secs = preview_start.elapsed().as_secs_f64();
    assert_eq!((preview.width, preview.height), (1280, 720));
    assert_eq!(preview.frames.len(), 3);
    assert_eq!(count_subdirs(&data_dir.join("private")), 0);

    let before_png = temp_root.join("preview_before.png");
    let after_png = temp_root.join("preview_after.png");
    fs::write(
        &before_png,
        decode_data_url_png(&preview.frames[1].before_data_url),
    )
    .unwrap();
    fs::write(
        &after_png,
        decode_data_url_png(&preview.frames[1].after_data_url),
    )
    .unwrap();
    let roi_metrics_script = r#"
import json, sys, numpy as np
from PIL import Image
b = np.asarray(Image.open(sys.argv[1]).convert("RGB"), dtype=np.float32)
a = np.asarray(Image.open(sys.argv[2]).convert("RGB"), dtype=np.float32)
h, w = b.shape[:2]
x0, y0 = int(0.72 * w), int(0.78 * h)
x1, y1 = int((0.72 + 0.22) * w), int((0.78 + 0.14) * h)
roi_b, roi_a = b[y0:y1, x0:x1], a[y0:y1, x0:x1]
roi_diff = float(np.abs(roi_b - roi_a).mean())
roi_before_mean = float(roi_b.mean())
roi_after_mean = float(roi_a.mean())
outside_b = b[:int(0.5 * h), :int(0.5 * w)]
outside_a = a[:int(0.5 * h), :int(0.5 * w)]
outside_diff = float(np.abs(outside_b - outside_a).mean())
print(json.dumps({
    "roi_before_mean_rgb": round(roi_before_mean, 2),
    "roi_after_mean_rgb": round(roi_after_mean, 2),
    "roi_mean_abs_diff": round(roi_diff, 2),
    "outside_mean_abs_diff": round(outside_diff, 2),
}))
assert roi_before_mean > 240.0, f"expected white watermark before, got {roi_before_mean}"
assert roi_after_mean < 210.0 and roi_diff > 40.0, f"watermark not removed: after={roi_after_mean}, diff={roi_diff}"
"#;
    let preview_roi_metrics = run_python_check(
        &resolved_cmd.program,
        roi_metrics_script,
        &[before_png.to_str().unwrap(), after_png.to_str().unwrap()],
    );
    println!(
        "[E2E] PreviewSample OK in {:.2}s (3 frames, private_subdirs=0): {}",
        preview_secs, preview_roi_metrics
    );

    // Step 4: Full Job (ClipRange 500..3500ms, dry_run_inpaint=false, AMD VCE hevc_amf + AAC passthrough)
    let free_before_job = monitor
        .available_vram_mb()
        .await
        .expect("initial free VRAM");
    let used_before_job = gpu.total_vram_mb.saturating_sub(free_before_job);

    let (done_tx, mut done_rx) = mpsc::unbounded_channel();
    let job_start = Instant::now();
    let submitted = runtime
        .submit_job(
            SubmitJobInput {
                checkpoint_mode: Default::default(),
                source_path: input_path.clone(),
                output_directory: output_dir.clone(),
                clip_range: Some(ClipRangeInput {
                    start_ms: 500,
                    end_ms: 3500,
                }),
                stages: Vec::new(),
                hardware_tier: None,
                mask_regions: vec![ROI],
                crop_padding: CROP_PADDING,
                codec: NvencCodec::Hevc,
                private_mode: false,
                dry_run_inpaint: false,
                subtitle: None,
            },
            move |event| {
                let _ = done_tx.send(event);
            },
        )
        .expect("submit_job failed");

    let mut min_free = free_before_job;
    let mut sample = tokio::time::interval(Duration::from_millis(500));
    sample.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let terminal = loop {
        tokio::select! {
            event = done_rx.recv() => {
                let event = event.expect("missing terminal job event");
                if event.state != "running" {
                    break event;
                }
            }
            _ = sample.tick() => {
                if let Ok(free) = monitor.available_vram_mb().await {
                    min_free = min_free.min(free);
                }
            }
        }
    };
    let job_secs = job_start.elapsed().as_secs_f64();
    let free_after_job = monitor.available_vram_mb().await.expect("final free VRAM");
    let used_after_job = gpu.total_vram_mb.saturating_sub(free_after_job);
    min_free = min_free.min(free_after_job);
    assert_eq!(
        terminal.state, "completed",
        "job did not complete: {:?}",
        terminal.failure
    );
    assert_eq!(terminal.outputs.len(), 1);
    let final_mp4 = &terminal.outputs[0].path;
    let fps = 90.0 / job_secs;
    println!(
        "[E2E] Full Job {} completed in {:.2}s ({:.2} fps for 90 frames); VRAM used before/peak/after = {}/{}/{} MiB (free before/min/after = {}/{}/{} MiB)",
        submitted.id,
        job_secs,
        fps,
        used_before_job,
        gpu.total_vram_mb.saturating_sub(min_free),
        used_after_job,
        free_before_job,
        min_free,
        free_after_job
    );

    let tools = MediaTools::default();
    let final_info = tools
        .verify_artifact(
            final_mp4,
            &ArtifactExpectation {
                dimensions: Some((1280, 720)),
                video_codec: Some("hevc".into()),
                audio_codecs: Some(vec!["aac".into()]),
                duration_ms: Some((3000, 350)),
            },
        )
        .expect("final mp4 verification failed");
    println!(
        "[E2E] Final MP4 ffprobe: {}x{}, {}/{} fps, {:.3}s, video={}, audio={:?}, bytes={}",
        final_info.width,
        final_info.height,
        final_info.frame_rate.numerator,
        final_info.frame_rate.denominator,
        final_info.duration_seconds,
        final_info.video_codec,
        final_info.audio_codecs,
        fs::metadata(final_mp4).unwrap().len()
    );

    let src_mid = temp_root.join("final_src_mid.png");
    let out_mid = temp_root.join("final_out_mid.png");
    fs::write(
        &src_mid,
        tools.extract_frame_png(&input_path, 2000).unwrap(),
    )
    .unwrap();
    fs::write(&out_mid, tools.extract_frame_png(final_mp4, 1500).unwrap()).unwrap();
    let final_roi_metrics = run_python_check(
        &resolved_cmd.program,
        roi_metrics_script,
        &[src_mid.to_str().unwrap(), out_mid.to_str().unwrap()],
    );
    println!("[E2E] Final MP4 ROI metrics: {final_roi_metrics}");
    println!(
        "[GPU] Verified encoder: {}",
        NvencCodec::Hevc.encoder_for(runtime.encoder_backend())
    );

    assert_eq!(count_subdirs(&data_dir.join("work")), 0);
    runtime
        .uninstall_engine("watermark-lama")
        .expect("uninstall_engine failed");
    let status_after = installer.status("watermark-lama").unwrap();
    assert!(!status_after.installed);
    assert_eq!(status_after.disk_bytes, 0);
    println!(
        "[E2E] Uninstall OK: installed={}, disk_bytes={}",
        status_after.installed, status_after.disk_bytes
    );

    drop(runtime);
    drop(installer);
    temp.close().expect("failed to remove temp_root");
    assert!(!temp_root.exists());
}
