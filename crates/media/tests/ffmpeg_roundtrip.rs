use hinomo_media::{ArtifactExpectation, MediaTools, NvencCodec, VideoEncoderBackend};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("hinomo-media-{}-{nonce}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn available(executable: &str) -> bool {
    Command::new(executable)
        .arg("-version")
        .output()
        .is_ok_and(|output| output.status.success())
}

fn roundtrip_available() -> bool {
    for tool in ["ffmpeg", "ffprobe"] {
        if !available(tool) {
            let reason = format!("{tool} -version failed; check PATH for {tool}");
            if std::env::var("HINOMO_STRICT_TESTS")
                .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            {
                panic!("HINOMO_STRICT_TESTS: {reason}");
            }
            eprintln!("SKIP: {reason}");
            return false;
        }
    }
    true
}

fn audio_hash(path: &Path) -> Vec<u8> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args([
            "-map", "0:a:0", "-c:a", "copy", "-f", "hash", "-hash", "sha256", "-",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
fn ffv1_checkpoint_and_nvenc_output_preserve_the_audio_packets() {
    if !roundtrip_available() {
        return;
    }
    let dir = TestDirectory::new();
    let source = dir.0.join("source.mkv");
    let checkpoint = dir.0.join("checkpoint.mkv");
    let output = dir.0.join("output.mp4");
    let empty = dir.0.join("empty.mp4");
    let generated = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-n",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=1000:sample_rate=48000",
            "-t",
            "1",
            "-c:v",
            "ffv1",
            "-c:a",
            "aac",
        ])
        .arg(&source)
        .output()
        .unwrap();
    assert!(
        generated.status.success(),
        "{}",
        String::from_utf8_lossy(&generated.stderr)
    );
    let tools = MediaTools::default();
    let source_audio = audio_hash(&source);
    let original = fs::read(&source).unwrap();
    tools
        .checkpoint_command(&source, &checkpoint)
        .unwrap()
        .output()
        .unwrap();
    let expected = |codec: &str| ArtifactExpectation {
        dimensions: Some((320, 240)),
        video_codec: Some(codec.into()),
        audio_codecs: Some(vec!["aac".into()]),
        duration_ms: Some((1000, 100)),
    };
    let checkpoint_info = tools
        .verify_artifact(&checkpoint, &expected("ffv1"))
        .unwrap();
    let backend = tools.detect_encoder_backend();
    tools
        .final_encode_command_with_backend(&checkpoint, &output, NvencCodec::Hevc, backend)
        .unwrap()
        .output()
        .unwrap();
    let output_info = tools.verify_artifact(&output, &expected("hevc")).unwrap();
    assert_eq!(checkpoint_info.frame_rate, output_info.frame_rate);
    println!(
        "[GPU] Verified encoder: {}",
        NvencCodec::Hevc.encoder_for(backend)
    );
    assert_eq!(audio_hash(&checkpoint), source_audio);
    assert_eq!(audio_hash(&output), source_audio);
    assert_eq!(fs::read(&source).unwrap(), original);
    fs::write(&empty, []).unwrap();
    assert!(tools
        .verify_artifact(&empty, &ArtifactExpectation::default())
        .is_err());
    assert!(tools
        .verify_artifact(&dir.0.join("missing.mp4"), &ArtifactExpectation::default())
        .is_err());
    println!(
        "FFV1 -> HEVC {} roundtrip verified; AAC packet SHA-256 preserved",
        backend.label()
    );
}

#[test]
fn probe_frame_extraction_and_clip_range_audio_mux_work_end_to_end() {
    if !roundtrip_available() {
        return;
    }
    let dir = TestDirectory::new();
    let source = dir.0.join("source.mkv");
    let video_only = dir.0.join("processed_bgr0.mkv");
    let final_clip = dir.0.join("final_clip.mp4");
    let generated = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-n",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=880:sample_rate=48000",
            "-t",
            "3",
            "-c:v",
            "ffv1",
            "-c:a",
            "aac",
        ])
        .arg(&source)
        .output()
        .unwrap();
    assert!(generated.status.success());

    let tools = MediaTools::default();
    let info = tools.probe(&source).unwrap();
    assert_eq!((info.width, info.height), (320, 240));
    assert_eq!(info.audio_codecs, vec!["aac"]);

    let png = tools.extract_frame_png(&source, 1000).unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert!(png.len() > 256);

    let range = hinomo_core::domain::ClipRange::new(500, 2000).unwrap();
    let processed = Command::new("ffmpeg")
        .args([
            "-v", "error", "-nostdin", "-n", "-ss", "0.500", "-t", "1.500", "-i",
        ])
        .arg(&source)
        .args([
            "-an", "-c:v", "ffv1", "-pix_fmt", "bgr0", "-level", "3", "-g", "1",
        ])
        .arg(&video_only)
        .output()
        .unwrap();
    assert!(processed.status.success());

    let backend = tools.detect_encoder_backend();
    tools
        .final_encode_with_audio_command_with_backend(
            &video_only,
            &source,
            Some(range),
            &final_clip,
            NvencCodec::Hevc,
            backend,
        )
        .unwrap()
        .output()
        .unwrap();
    let final_info = tools
        .verify_artifact(
            &final_clip,
            &ArtifactExpectation {
                dimensions: Some((320, 240)),
                video_codec: Some("hevc".into()),
                audio_codecs: Some(vec!["aac".into()]),
                duration_ms: Some((1500, 250)),
            },
        )
        .unwrap();
    assert_eq!(final_info.video_codec, "hevc");
    assert_eq!(final_info.audio_codecs, vec!["aac"]);
}

#[test]
fn soft_mux_srt_into_mp4_and_mkv_preserves_audio_and_subtitle_streams() {
    if !roundtrip_available() {
        return;
    }
    let dir = TestDirectory::new();
    let source = dir.0.join("source.mkv");
    let video_only = dir.0.join("processed.mkv");
    let srt_path = dir.0.join("subs.srt");
    let mp4_out = dir.0.join("muxed.mp4");
    let mkv_out = dir.0.join("muxed.mkv");
    let wav_out = dir.0.join("stt.wav");

    let generated = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-n",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000",
            "-t",
            "2",
            "-c:v",
            "ffv1",
            "-c:a",
            "aac",
        ])
        .arg(&source)
        .output()
        .unwrap();
    assert!(generated.status.success());

    let processed = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-n", "-i"])
        .arg(&source)
        .args([
            "-an", "-c:v", "ffv1", "-pix_fmt", "bgr0", "-level", "3", "-g", "1",
        ])
        .arg(&video_only)
        .output()
        .unwrap();
    assert!(processed.status.success());

    fs::write(
        &srt_path,
        "1\n00:00:00,000 --> 00:00:00,900\n안녕하세요\n\n2\n00:00:01,000 --> 00:00:01,900\n테스트 자막\n\n",
    )
    .unwrap();

    let tools = MediaTools::default();
    tools
        .extract_audio_for_stt_command(
            &source,
            Some(hinomo_core::domain::ClipRange::new(250, 1750).unwrap()),
            &wav_out,
        )
        .unwrap()
        .output()
        .unwrap();
    let wav_probe = Command::new("ffprobe")
        .args(["-v", "error", "-show_streams", "-of", "json"])
        .arg(&wav_out)
        .output()
        .unwrap();
    assert!(wav_probe.status.success());
    let wav_json: serde_json::Value = serde_json::from_slice(&wav_probe.stdout).unwrap();
    assert_eq!(wav_json["streams"][0]["sample_rate"], "16000");
    assert_eq!(wav_json["streams"][0]["channels"], 1);
    assert_eq!(wav_json["streams"][0]["codec_name"], "pcm_s16le");

    let backend = tools.detect_encoder_backend();
    tools
        .final_encode_with_audio_and_subtitles_command_with_backend(
            &video_only,
            &source,
            None,
            Some(&srt_path),
            Some("ko"),
            &mp4_out,
            NvencCodec::Hevc,
            backend,
        )
        .unwrap()
        .output()
        .unwrap();
    let mp4_info = tools.probe(&mp4_out).unwrap();
    assert_eq!(mp4_info.video_codec, "hevc");
    assert_eq!(mp4_info.audio_codecs, vec!["aac"]);
    assert_eq!(mp4_info.subtitle_codecs, vec!["mov_text"]);

    tools
        .final_encode_with_audio_and_subtitles_command_with_backend(
            &video_only,
            &source,
            None,
            Some(&srt_path),
            Some("ko"),
            &mkv_out,
            NvencCodec::Hevc,
            backend,
        )
        .unwrap()
        .output()
        .unwrap();
    let mkv_info = tools.probe(&mkv_out).unwrap();
    assert_eq!(mkv_info.video_codec, "hevc");
    assert_eq!(mkv_info.audio_codecs, vec!["aac"]);
    assert_eq!(mkv_info.subtitle_codecs, vec!["subrip"]);
}

#[test]
fn h264_amf_and_hevc_amf_hardware_encode_roundtrip() {
    if !roundtrip_available() {
        return;
    }
    let tools = MediaTools::default();
    if !tools.probe_encoder_usable("hevc_amf") {
        let reason = "hevc_amf encoder unavailable on this host";
        if std::env::var("HINOMO_STRICT_AMF")
            .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        {
            panic!("HINOMO_STRICT_AMF: {reason}");
        }
        eprintln!("SKIP: {reason}");
        return;
    }
    let dir = TestDirectory::new();
    let source = dir.0.join("source.mkv");
    let generated = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-n",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=660:sample_rate=48000",
            "-t",
            "1",
            "-c:v",
            "ffv1",
            "-c:a",
            "aac",
        ])
        .arg(&source)
        .output()
        .unwrap();
    assert!(generated.status.success());

    let source_audio = audio_hash(&source);
    for (codec, expected_name) in [(NvencCodec::Hevc, "hevc"), (NvencCodec::H264, "h264")] {
        let output = dir.0.join(format!("out-{expected_name}.mp4"));
        tools
            .final_encode_command_with_backend(&source, &output, codec, VideoEncoderBackend::Amf)
            .unwrap()
            .output()
            .unwrap();
        let info = tools
            .verify_artifact(
                &output,
                &ArtifactExpectation {
                    dimensions: Some((320, 240)),
                    video_codec: Some(expected_name.into()),
                    audio_codecs: Some(vec!["aac".into()]),
                    duration_ms: Some((1000, 150)),
                },
            )
            .unwrap();
        assert_eq!(info.video_codec, expected_name);
        println!(
            "[GPU] Verified encoder: {}",
            codec.encoder_for(VideoEncoderBackend::Amf)
        );
        assert_eq!(audio_hash(&output), source_audio);
    }

    let checkpoint = dir.0.join("checkpoint-amf.mkv");
    let mut cmd = tools
        .final_encode_command_with_backend(
            &source,
            &checkpoint,
            NvencCodec::Hevc,
            VideoEncoderBackend::Amf,
        )
        .unwrap();
    let end = cmd.args.len() - 1;
    cmd.args
        .splice(end..end, VideoEncoderBackend::Amf.near_lossless_args());
    cmd.output().unwrap();
    let cp_info = tools
        .verify_artifact(
            &checkpoint,
            &ArtifactExpectation {
                dimensions: Some((320, 240)),
                video_codec: Some("hevc".into()),
                audio_codecs: Some(vec!["aac".into()]),
                duration_ms: Some((1000, 150)),
            },
        )
        .unwrap();
    assert_eq!(cp_info.video_codec, "hevc");
}
