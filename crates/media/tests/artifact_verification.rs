use hinomo_media::{
    ArtifactExpectation, DeepVerifyOptions, DeepVerifyReport, MediaTools, VerificationStatus,
    VerificationStatus::*,
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

struct Fixtures(PathBuf);

impl Fixtures {
    fn require_tool(tool: &Path, version: &str) -> Option<()> {
        if Command::new(tool)
            .arg(version)
            .output()
            .is_ok_and(|out| out.status.success())
        {
            return Some(());
        }
        let strict = std::env::var("HINOMO_STRICT_TESTS")
            .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        assert!(!strict, "{} is required in strict mode", tool.display());
        eprintln!("Skipping fixture tests: {} unavailable", tool.display());
        None
    }

    fn new() -> Option<Self> {
        Self::require_tool(Path::new("ffmpeg"), "-version")?;
        Self::require_tool(Path::new("ffprobe"), "-version")?;
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "hinomo-verify-{}-{nonce}-{sequence}",
            std::process::id()
        ));
        fs::create_dir(&path).unwrap();
        Some(Self(path))
    }

    fn encode(&self, id: &str, args: &[&str]) {
        let output = Command::new("ffmpeg")
            .current_dir(&self.0)
            .args(["-v", "error", "-nostdin", "-n", "-f", "lavfi", "-i"])
            .args(args)
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"])
            .arg(format!("{id}.mp4"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    fn generator(&self) -> Option<Command> {
        let python = std::env::var_os("HINOMO_PYTHON").unwrap_or_else(|| "python".into());
        Self::require_tool(Path::new(&python), "--version")?;
        let script =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/generate-test-fixtures.py");
        let mut command = Command::new(python);
        command
            .arg("-B")
            .arg(script)
            .arg("--output-dir")
            .arg(&self.0);
        Some(command)
    }

    fn generate() -> Option<Self> {
        let fixtures = Self::new()?;
        let output = fixtures.generator()?
            .args(["--only", "720p_standard,vfr_variable_fps,no_audio,multi_audio,vertical_720x1280,unicode_한글_日本語,corrupted_truncated,black_screen"])
            .output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        Some(fixtures)
    }

    fn verify(
        &self,
        id: &str,
        options: &DeepVerifyOptions,
        status: VerificationStatus,
    ) -> DeepVerifyReport {
        let path = self.0.join(format!("{id}.mp4"));
        let report = MediaTools::default().verify_artifact_deep(&path, options);
        assert_eq!(report.overall, status, "{report:#?}");
        report
    }
}

impl Drop for Fixtures {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn assert_black_frames(source: &str, black: u64, total: u64, expected: VerificationStatus) {
    let Some(fixtures) = Fixtures::new() else {
        return;
    };
    fixtures.encode("sample", &[source]);
    let options = DeepVerifyOptions {
        fail_on_black_screen: true,
        ..Default::default()
    };
    let report = fixtures.verify("sample", &options, expected);
    let check = report
        .checks
        .iter()
        .find(|c| c.name == "black_screen")
        .unwrap();
    assert_eq!(check.status, expected);
    let metrics = check.metrics.as_ref().unwrap();
    assert_eq!(metrics["black_frames"], black);
    assert_eq!(metrics["total_frames"], total);
    assert_eq!(metrics["black_ratio"], black as f64 / total as f64);
}

#[test]
fn short_black_clip_counts_all_frames() {
    assert_black_frames("color=black:s=64x64:r=30:d=0.4", 12, 12, Fail);
    assert_black_frames("color=white:s=64x64:r=30:d=0.4", 0, 12, Pass);
}

#[test]
fn low_fps_black_clip_includes_last_frame() {
    assert_black_frames("color=black:s=64x64:r=5:d=1", 5, 5, Fail);
}

#[test]
fn intermittent_black_frames_accumulate_across_short_runs() {
    assert_black_frames(
        "color=black:s=64x64:r=30:d=3,drawbox=color=white:t=fill:enable='eq(mod(n,15),0)'",
        84,
        90,
        Fail,
    );
}

#[test]
fn whitespace_separates_srt_cues_without_rejecting_overlap() {
    let Some(fixtures) = Fixtures::new() else {
        return;
    };
    fixtures.encode("video", &["testsrc2=s=64x64:r=5:d=3"]);
    let path = fixtures.0.join("speech.srt");
    let options = DeepVerifyOptions {
        subtitle_path: Some(path.clone()),
        ..Default::default()
    };
    for (range, status) in [
        ("00:00:02,000 --> 00:00:01,000", Fail),
        ("00:00:01,000 --> 00:00:03,000", Pass),
    ] {
        fs::write(
            &path,
            format!("1\n00:00:00,000 --> 00:00:02,000\nA\n \n2\n{range}\nB\n"),
        )
        .unwrap();
        let report = fixtures.verify("video", &options, status);
        assert!(report
            .checks
            .iter()
            .any(|c| c.name == "subtitle" && c.status == status));
    }
}

#[test]
fn mp4_with_mov_text_verifies_embedded_subtitles() {
    let Some(fixtures) = Fixtures::new() else {
        return;
    };
    fs::write(
        fixtures.0.join("speech.srt"),
        "1\n00:00:00,000 --> 00:00:00,800\nA\n",
    )
    .unwrap();
    fixtures.encode(
        "muxed",
        &[
            "testsrc2=s=64x64:r=10:d=1",
            "-f",
            "lavfi",
            "-i",
            "sine=d=1",
            "-i",
            "speech.srt",
            "-c:a",
            "aac",
            "-c:s",
            "mov_text",
        ],
    );
    let report = fixtures.verify("muxed", &DeepVerifyOptions::default(), Pass);
    let info = report.media_info.unwrap();
    assert_eq!(info.video_codec, "h264");
    assert_eq!(info.audio_codecs, ["aac"]);
    assert_eq!(info.subtitle_codecs, ["mov_text"]);
    for name in ["full_decode", "subtitle_streams"] {
        assert!(report
            .checks
            .iter()
            .any(|c| c.name == name && c.status == Pass));
    }
}

#[test]
fn av_end_drift_can_exceed_limit_with_valid_start_and_duration() {
    let Some(fixtures) = Fixtures::new() else {
        return;
    };
    fixtures.encode(
        "drift",
        &[
            "testsrc2=s=64x64:r=10:d=1",
            "-itsoffset",
            "0.18",
            "-f",
            "lavfi",
            "-i",
            "sine=d=1.18",
            "-c:a",
            "aac",
        ],
    );
    let report = fixtures.verify("drift", &DeepVerifyOptions::default(), Fail);
    let check = report.checks.iter().find(|c| c.name == "av_sync").unwrap();
    assert_eq!(check.status, Fail);
    let metrics = check.metrics.as_ref().unwrap();
    assert!(metrics["start_drift_ms"].as_f64().unwrap() < 250.0);
    assert!(metrics["duration_drift_ms"].as_f64().unwrap() < 250.0);
    assert!(metrics["end_drift_ms"].as_f64().unwrap() > 250.0);
}

#[test]
fn fixture_generator_preserves_existing_files_unless_forced() {
    let Some(fixtures) = Fixtures::new() else {
        return;
    };
    let Some(mut generator) = fixtures.generator() else {
        return;
    };
    let python = generator.get_program().to_owned();
    let sha256 = |path: &Path| {
        let output = Command::new(&python)
            .args(["-B", "-c", "import hashlib, pathlib, sys; print(hashlib.sha256(pathlib.Path(sys.argv[1]).read_bytes()).hexdigest())"])
            .arg(path)
            .output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    fixtures.encode("720p_standard", &["color=red:s=64x64:d=1"]);
    let video = fixtures.0.join("720p_standard.mp4");
    let manifest = fixtures.0.join("manifest.json");
    fs::write(&manifest, br#"{"unrelated":true}"#).unwrap();
    let before = [sha256(&video), sha256(&manifest)];
    generator.args(["--only", "360p_lowres,720p_standard"]);
    let refused = generator.output().unwrap();
    assert_eq!(refused.status.code(), Some(2));
    let error = String::from_utf8_lossy(&refused.stderr);
    for expected in ["720p_standard.mp4", "manifest.json", "--force"] {
        assert!(error.contains(expected), "{error}");
    }
    assert_eq!(before, [sha256(&video), sha256(&manifest)]);
    assert!(!fixtures.0.join("360p_lowres.mp4").exists());

    let forced = generator.arg("--force").output().unwrap();
    assert!(forced.status.success(), "{forced:?}");
    let entries: Vec<serde_json::Value> =
        serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    assert_eq!(entries.len(), 2);
    for (entry, id) in entries.iter().zip(["360p_lowres", "720p_standard"]) {
        assert_eq!(entry["id"], id);
        assert_eq!(
            entry["sha256"],
            sha256(&fixtures.0.join(format!("{id}.mp4")))
        );
    }
    assert_ne!(before[0], sha256(&video));
    fixtures.verify("720p_standard", &DeepVerifyOptions::default(), Pass);
}

#[test]
fn deep_verification_of_generated_media() {
    let Some(fixtures) = Fixtures::generate() else {
        return;
    };
    let defaults = DeepVerifyOptions::default();
    for (name, audio, dimensions) in [
        ("720p_standard", 1, (1280, 720)),
        ("vfr_variable_fps", 1, (1280, 720)),
        ("no_audio", 0, (1280, 720)),
        ("multi_audio", 2, (1280, 720)),
        ("vertical_720x1280", 1, (720, 1280)),
        ("unicode_한글_日本語", 1, (1280, 720)),
    ] {
        let options = DeepVerifyOptions {
            expected_audio_streams: Some(audio),
            min_video_frames: Some(60),
            expectation: ArtifactExpectation {
                dimensions: Some(dimensions),
                video_codec: Some("h264".into()),
                duration_ms: Some((3000, 50)),
                ..Default::default()
            },
            ..defaults.clone()
        };
        let report = fixtures.verify(name, &options, Pass);
        assert_eq!(
            report
                .checks
                .iter()
                .filter(|check| check.name == "av_sync")
                .count(),
            audio
        );
        let encoded = serde_json::to_string(&report).unwrap();
        assert_eq!(
            serde_json::from_str::<DeepVerifyReport>(&encoded).unwrap(),
            report
        );
    }

    let bad = fixtures.verify("corrupted_truncated", &defaults, Fail);
    assert!(bad.checks.iter().any(
        |check| matches!(check.name.as_str(), "probe" | "full_decode") && check.status == Fail
    ));
    let warning = fixtures.verify("black_screen", &defaults, Warn);
    let black = warning
        .checks
        .iter()
        .find(|check| check.name == "black_screen")
        .unwrap();
    assert!(
        black.metrics.as_ref().unwrap()["black_ratio"]
            .as_f64()
            .unwrap()
            > 0.90
    );
    fixtures.verify(
        "black_screen",
        &DeepVerifyOptions {
            fail_on_black_screen: true,
            ..defaults.clone()
        },
        Fail,
    );
    fixtures.verify(
        "no_audio",
        &DeepVerifyOptions {
            expected_audio_streams: Some(1),
            ..defaults.clone()
        },
        Fail,
    );
    for expectation in [
        ArtifactExpectation {
            dimensions: Some((640, 360)),
            ..Default::default()
        },
        ArtifactExpectation {
            duration_ms: Some((1000, 50)),
            ..Default::default()
        },
    ] {
        fixtures.verify(
            "720p_standard",
            &DeepVerifyOptions {
                expectation,
                ..defaults.clone()
            },
            Fail,
        );
    }
    fixtures.verify(
        "vfr_variable_fps",
        &DeepVerifyOptions {
            min_video_frames: Some(61),
            ..defaults.clone()
        },
        Fail,
    );
    fixtures.verify(
        "vfr_variable_fps",
        &DeepVerifyOptions {
            max_av_drift_ms: 10,
            ..defaults.clone()
        },
        Fail,
    );
    fixtures.verify(
        "720p_standard",
        &DeepVerifyOptions {
            expected_video_streams: Some(2),
            ..defaults.clone()
        },
        Fail,
    );

    let subtitle = fixtures.0.join("dialogue.srt");
    let options = DeepVerifyOptions {
        subtitle_path: Some(subtitle.clone()),
        ..defaults.clone()
    };
    for (content, status) in [
        (
            "\u{feff}1\r\n00:00:00,000 --> 00:00:01,500\r\n안녕하세요\r\n",
            Pass,
        ),
        (
            "1\n00:00:00,000 --> 00:00:02,000\nA\n\n2\n00:00:01,000 --> 00:00:03,000\nB\n",
            Pass,
        ),
        ("1\n00:00:02,000 --> 00:00:01,000\nA", Fail),
        ("1\n00:00:00,000 -> 00:00:01,000\nA", Fail),
        ("1\n00:00:00,000 --> 00:00:04,000\nA", Fail),
        ("invalid\n00:00:00,000 --> 00:00:01,000\nA", Fail),
    ] {
        fs::write(&subtitle, content).unwrap();
        fixtures.verify("720p_standard", &options, status);
    }
    fs::write(&subtitle, [0xff]).unwrap();
    fixtures.verify("720p_standard", &options, Fail);

    let path = fixtures.0.join("720p_standard.mp4");
    let absent = fixtures.0.join("missing-tool");
    let tools = MediaTools::new(&absent, "ffprobe");
    assert_eq!(
        tools.verify_artifact_deep(&path, &defaults).overall,
        Inconclusive
    );
    assert_eq!(tools.verify_artifact_deep(&path, &options).overall, Fail);
    let tools = MediaTools::new("ffmpeg", absent);
    assert_eq!(
        tools.verify_artifact_deep(&path, &defaults).overall,
        Inconclusive
    );
}
