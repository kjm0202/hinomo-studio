use async_trait::async_trait;
use hinomo_core::{
    domain::{
        ClipRange, OutputArtifactKind, PrivateMode, SourceMedia, Stage, StageOrder,
        SubtitleOutputOptions, TermDictionary, TermEntry, TranslationLocation,
    },
    job::JobState,
    translation::parse_srt,
};
use hinomo_media::{MediaTools, NvencCodec};
use hinomo_runtime::{
    keyring::{MemorySecretStore, SecretStore},
    persistence::{SqliteStore, StoredTranslationProfile},
    pipeline::{
        build_subtitle_only_job, build_video_and_subtitle_pipeline_job, SttEngineParams,
        SubtitleJobSpec, VideoPipelineJobSpec, VideoStageSpec, WatermarkLamaParams,
    },
    scheduler::{
        FinalEncodeConfig, NoCompletionHook, Scheduler, SubmitOptions, SubtitleTranslationConfig,
    },
    supervisor::{EngineCommand, GpuMonitor, RecoveryError, Supervisor, SupervisorConfig},
    translate::{
        SessionApproval, TranslateError, TranslationEndpoint, TranslationRequest,
        TranslationResponse, TranslationService, TranslationTransport,
    },
};
use std::{
    fs,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

struct RecordingGpu {
    free_mb: u64,
    query_times: Arc<Mutex<Vec<Instant>>>,
}
#[async_trait]
impl GpuMonitor for RecordingGpu {
    async fn available_vram_mb(&self) -> Result<u64, RecoveryError> {
        self.query_times.lock().unwrap().push(Instant::now());
        Ok(self.free_mb)
    }
    async fn total_vram_mb(&self) -> Result<u64, RecoveryError> {
        Ok(16384)
    }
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

fn engine_cmd(relative: &str) -> EngineCommand {
    EngineCommand {
        env: Default::default(),
        program: python(),
        args: vec![repository_path(relative).into_os_string()],
    }
}

fn assert_deps() {
    let py_ok = Command::new(python())
        .args(["-c", "import av, cv2, numpy"])
        .output()
        .is_ok_and(|output| output.status.success());
    let ffmpeg_ok = Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|output| output.status.success());
    assert!(
        py_ok && ffmpeg_ok,
        "M3b integration tests require ffmpeg and HINOMO_PYTHON with av, cv2, numpy"
    );
}

fn make_av_video_source(dir: &Path, name: &str, duration_secs: u32) -> PathBuf {
    let source = dir.join(name);
    let output = Command::new("ffmpeg")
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
            "sine=frequency=520:sample_rate=48000",
            "-vf",
            "drawbox=x=192:y=168:w=80:h=36:color=white:t=fill",
            "-t",
            &duration_secs.to_string(),
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
        ])
        .arg(&source)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "ffmpeg failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    source
}

struct DualFlowTransport {
    remote_calls: AtomicUsize,
    local_calls: AtomicUsize,
    remote_started: Mutex<Vec<Instant>>,
    remote_finished: Mutex<Vec<Instant>>,
    local_started: Mutex<Vec<Instant>>,
    saw_dictionary_term: AtomicBool,
    remote_delay: Duration,
    refuse_first_chunk: bool,
    fail_all_remote: bool,
    fail_all_local: bool,
}

#[async_trait]
impl TranslationTransport for DualFlowTransport {
    async fn complete(
        &self,
        request: TranslationRequest<'_>,
    ) -> Result<TranslationResponse, TranslateError> {
        let instruction = request.dictionary.instruction();
        if instruction.contains("\"星の名前\" => \"별의 이름\"") {
            self.saw_dictionary_term.store(true, Ordering::SeqCst);
        }
        match request.endpoint.location() {
            TranslationLocation::Remote => {
                self.remote_calls.fetch_add(1, Ordering::SeqCst);
                self.remote_started.lock().unwrap().push(Instant::now());
                if !self.remote_delay.is_zero() {
                    tokio::time::sleep(self.remote_delay).await;
                }
                self.remote_finished.lock().unwrap().push(Instant::now());
                if self.fail_all_remote {
                    return Err(TranslateError::Transport);
                }
                if self.refuse_first_chunk && request.chunk.start_index == 0 {
                    return Ok(TranslationResponse {
                        text: None,
                        explicit_refusal: true,
                    });
                }
                let lines: Vec<String> = request
                    .chunk
                    .lines
                    .iter()
                    .enumerate()
                    .map(|(idx, cue)| {
                        format!(
                            "원격번역 {} ({})",
                            request.chunk.start_index + idx,
                            cue.text.chars().count()
                        )
                    })
                    .collect();
                Ok(TranslationResponse {
                    text: Some(lines.join("\n")),
                    explicit_refusal: false,
                })
            }
            TranslationLocation::Local => {
                self.local_calls.fetch_add(1, Ordering::SeqCst);
                self.local_started.lock().unwrap().push(Instant::now());
                if self.fail_all_local {
                    return Err(TranslateError::Transport);
                }
                let lines: Vec<String> = request
                    .chunk
                    .lines
                    .iter()
                    .enumerate()
                    .map(|(idx, _)| format!("로컬폴백 {}", request.chunk.start_index + idx))
                    .collect();
                Ok(TranslationResponse {
                    text: Some(lines.join("\n")),
                    explicit_refusal: false,
                })
            }
        }
    }
}

fn make_scheduler(
    root: &Path,
    transport: Arc<dyn TranslationTransport>,
) -> (Scheduler, Arc<SqliteStore>, PathBuf, PathBuf) {
    let work_root = root.join("work");
    let private_root = root.join("private");
    let db_path = root.join("state.sqlite");
    let sqlite = Arc::new(SqliteStore::open(&db_path).unwrap());
    let supervisor = Supervisor::new(
        Arc::new(RecordingGpu {
            free_mb: 16384,
            query_times: Arc::new(Mutex::new(Vec::new())),
        }),
        SupervisorConfig {
            cancel_grace: Duration::from_secs(5),
            io_timeout: Duration::from_secs(10),
            recovery_timeout: Duration::from_millis(200),
            recovery_interval: Duration::from_millis(20),
            attempt_timeout: Some(Duration::from_secs(120)),
            stderr_capacity: 16 * 1024,
        },
    );
    let translation = TranslationService::new(transport, Duration::from_secs(10));
    let scheduler = Scheduler::new(
        supervisor,
        translation,
        sqlite.clone(),
        &work_root,
        &private_root,
        Arc::new(NoCompletionHook),
    )
    .unwrap();
    (scheduler, sqlite, work_root, private_root)
}

#[tokio::test]
async fn m3b_parallel_remote_local_fallback_dual_srt_and_soft_mux() {
    assert_deps();
    let root = tempfile::tempdir().unwrap();
    let source = make_av_video_source(root.path(), "episode01.mp4", 6);
    let output_dir = root.path().join("outputs");

    let transport = Arc::new(DualFlowTransport {
        remote_calls: AtomicUsize::new(0),
        local_calls: AtomicUsize::new(0),
        remote_started: Mutex::new(Vec::new()),
        remote_finished: Mutex::new(Vec::new()),
        local_started: Mutex::new(Vec::new()),
        saw_dictionary_term: AtomicBool::new(false),
        remote_delay: Duration::from_millis(250),
        refuse_first_chunk: true,
        fail_all_remote: false,
        fail_all_local: false,
    });
    let (scheduler, sqlite, _work_root, _private_root) =
        make_scheduler(root.path(), transport.clone());

    let dict = TermDictionary {
        entries: vec![TermEntry {
            source: "星の名前".into(),
            target: "별의 이름".into(),
        }],
    };
    sqlite.save_term_dictionary("show-dict", &dict).unwrap();
    let loaded_dict = sqlite.load_term_dictionary("show-dict").unwrap().unwrap();

    let mut stt_params = SttEngineParams::kotoba_whisper();
    stt_params.dry_run_stt = true;
    stt_params.language = "ja".into();

    let video_spec = VideoPipelineJobSpec {
        job_id: "m3b-full".into(),
        source_media: SourceMedia::new(&source).unwrap(),
        clip_range: Some(ClipRange::new(0, 5500).unwrap()),
        stage_order: StageOrder::new(vec![Stage::WatermarkRemoval]).unwrap(),
        stages: vec![VideoStageSpec::watermark_lama(
            engine_cmd("engines/watermark-lama/entrypoint.py"),
            WatermarkLamaParams {
                mask_regions: vec![[0.6, 0.7, 0.25, 0.15]],
                crop_padding: 16,
                dry_run_inpaint: true,
            },
        )
        .unwrap()],
        output_directory: output_dir.clone(),
        private_mode: PrivateMode(false),
        hardware_tier: None,
        priority: 0,
    };

    let subtitle_spec = SubtitleJobSpec {
        stt_command: engine_cmd("engines/stt-kotoba-whisper/entrypoint.py"),
        stt_params,
        translation: Some(SubtitleTranslationConfig {
            target_language: "ko".into(),
            dictionary: loaded_dict,
            chunk_lines: NonZeroUsize::new(2).unwrap(),
            overlap: 1,
            remote: Some(
                TranslationEndpoint::new(
                    "https://api.deepseek.example/v1/chat/completions",
                    "deepseek-chat",
                    Some("deepseek-key".into()),
                )
                .unwrap(),
            ),
            local: Some(
                TranslationEndpoint::new(
                    "http://127.0.0.1:11434/v1/chat/completions",
                    "basalt-local",
                    None,
                )
                .unwrap(),
            ),
            local_required_vram_mb: 2048,
            approval: None,
            local_only: false,
        }),
        output_options: SubtitleOutputOptions {
            write_srt: true,
            dual_subtitles: true,
            soft_mux: true,
            target_language: "ko".into(),
        },
        required_vram_mb: 4096,
    };

    let request = build_video_and_subtitle_pipeline_job(video_spec, subtitle_spec).unwrap();
    let (progress_tx, mut progress_rx) = mpsc::unbounded_channel();
    let handle = scheduler.submit_with_options(
        request,
        SubmitOptions {
            final_encode: Some(FinalEncodeConfig::new(
                NvencCodec::Hevc,
                MediaTools::default(),
            )),
            progress: Some(progress_tx),
        },
    );

    let video_done_time = Arc::new(Mutex::new(None));
    let video_done_clone = video_done_time.clone();
    let video_start_time = Arc::new(Mutex::new(None));
    let video_start_clone = video_start_time.clone();
    let observer = tokio::spawn(async move {
        while let Some(update) = progress_rx.recv().await {
            if update.stage_id == "watermark-removal" {
                let mut start = video_start_clone.lock().unwrap();
                if start.is_none() {
                    *start = Some(Instant::now());
                }
            }
            if update.stage_id == "final-encode" && update.completed == 0 {
                let mut done = video_done_clone.lock().unwrap();
                if done.is_none() {
                    *done = Some(Instant::now());
                }
            }
        }
    });

    let result = handle.wait().await.unwrap();
    let _ = observer.await;

    assert_eq!(
        result.state,
        JobState::Completed,
        "failure: {:?}",
        result.failure
    );
    assert_eq!(result.untranslated_count, 0);
    assert!(transport.saw_dictionary_term.load(Ordering::SeqCst));
    assert_eq!(transport.remote_calls.load(Ordering::SeqCst), 2);
    assert_eq!(transport.local_calls.load(Ordering::SeqCst), 1);

    // Verify remote started while video was running (before final-encode) and local ran after video completed.
    let first_remote = *transport
        .remote_started
        .lock()
        .unwrap()
        .iter()
        .min()
        .unwrap();
    let local_start = *transport.local_started.lock().unwrap().first().unwrap();
    if let Some(video_done) = *video_done_time.lock().unwrap() {
        assert!(
            first_remote < video_done,
            "remote translation should overlap with video GPU stage"
        );
        assert!(
            local_start >= video_done.checked_sub(Duration::from_millis(50)).unwrap(),
            "local fallback must wait until video GPU stage finishes"
        );
    }

    // Verify track contents: chunk 0 (indices 0,1) fell back locally; chunk 1 (indices 2,3) used remote.
    let track = result.subtitle_track.unwrap();
    assert_eq!(track.language, "ko");
    assert_eq!(track.cues.len(), 4);
    assert!(track.cues[0].text.starts_with("로컬폴백 0"));
    assert!(track.cues[1].text.starts_with("로컬폴백 1"));
    assert!(track.cues[2].text.starts_with("원격번역 2"));
    assert!(track.cues[3].text.starts_with("원격번역 3"));

    // Verify output artifacts: video .mp4 + episode01.ko.srt + episode01.dual.srt.
    let srt_path = output_dir.join("episode01.ko.srt");
    let dual_path = output_dir.join("episode01.dual.srt");
    assert!(srt_path.is_file(), "missing {}", srt_path.display());
    assert!(dual_path.is_file(), "missing {}", dual_path.display());
    let srt_canon = srt_path.canonicalize().unwrap();
    let dual_canon = dual_path.canonicalize().unwrap();
    assert!(result
        .outputs
        .iter()
        .any(|a| a.kind == OutputArtifactKind::SubtitleTrack && a.path == srt_canon));
    assert!(result
        .outputs
        .iter()
        .any(|a| a.kind == OutputArtifactKind::SubtitleTrack && a.path == dual_canon));

    let parsed_dual = parse_srt(&fs::read_to_string(&dual_path).unwrap()).unwrap();
    assert_eq!(parsed_dual.cues.len(), 4);
    assert!(parsed_dual.cues[0].text.contains("로컬폴백 0\n"));
    assert!(parsed_dual.cues[0].text.contains("本日は良い天気ですね。"));

    let video_artifact = result
        .outputs
        .iter()
        .find(|a| a.kind == OutputArtifactKind::Video)
        .unwrap();
    let probe = MediaTools::default().probe(&video_artifact.path).unwrap();
    assert_eq!(probe.video_codec, "hevc");
    assert_eq!(probe.audio_codecs, vec!["aac"]);
    assert_eq!(probe.subtitle_codecs, vec!["mov_text"]);
}

#[tokio::test]
async fn m3b_double_failure_keeps_original_and_reports_untranslated_warning() {
    assert_deps();
    let root = tempfile::tempdir().unwrap();
    let source = make_av_video_source(root.path(), "double_fail.mp4", 3);
    let output_dir = root.path().join("outputs");

    let transport = Arc::new(DualFlowTransport {
        remote_calls: AtomicUsize::new(0),
        local_calls: AtomicUsize::new(0),
        remote_started: Mutex::new(Vec::new()),
        remote_finished: Mutex::new(Vec::new()),
        local_started: Mutex::new(Vec::new()),
        saw_dictionary_term: AtomicBool::new(false),
        remote_delay: Duration::ZERO,
        refuse_first_chunk: false,
        fail_all_remote: true,
        fail_all_local: true,
    });
    let (scheduler, _sqlite, _work_root, _private_root) =
        make_scheduler(root.path(), transport.clone());

    let mut stt_params = SttEngineParams::kotoba_whisper();
    stt_params.dry_run_stt = true;
    stt_params.language = "ja".into();

    let request = build_subtitle_only_job(
        "m3b-double-fail".into(),
        SourceMedia::new(&source).unwrap(),
        None,
        output_dir.clone(),
        PrivateMode(false),
        0,
        SubtitleJobSpec {
            stt_command: engine_cmd("engines/stt-kotoba-whisper/entrypoint.py"),
            stt_params,
            translation: Some(SubtitleTranslationConfig {
                target_language: "ko".into(),
                dictionary: TermDictionary::default(),
                chunk_lines: NonZeroUsize::new(2).unwrap(),
                overlap: 0,
                remote: Some(
                    TranslationEndpoint::new(
                        "https://api.deepseek.example/v1/chat/completions",
                        "deepseek-chat",
                        None,
                    )
                    .unwrap(),
                ),
                local: Some(
                    TranslationEndpoint::new(
                        "http://127.0.0.1:11434/v1/chat/completions",
                        "basalt-local",
                        None,
                    )
                    .unwrap(),
                ),
                local_required_vram_mb: 2048,
                approval: None,
                local_only: false,
            }),
            output_options: SubtitleOutputOptions {
                write_srt: true,
                dual_subtitles: true,
                soft_mux: false,
                target_language: "ko".into(),
            },
            required_vram_mb: 4096,
        },
    )
    .unwrap();

    let result = scheduler.submit(request).wait().await.unwrap();
    assert_eq!(result.state, JobState::Completed, "{:?}", result.failure);
    let track = result.subtitle_track.as_ref().unwrap();
    assert_eq!(result.untranslated_count, track.cues.len());
    assert_eq!(result.untranslated_warning(), Some(track.cues.len()));
    assert_eq!(track.cues[0].text, "本日は良い天気ですね。");

    // Dual subtitle must deduplicate unchanged cues.
    let ja_path = output_dir.join("double_fail.ja.srt");
    assert!(
        ja_path.is_file(),
        "100% untranslated job must use source language filename"
    );
    let dual_path = output_dir.join("double_fail.dual.srt");
    let parsed_dual = parse_srt(&fs::read_to_string(&dual_path).unwrap()).unwrap();
    assert_eq!(parsed_dual.cues[0].text, "本日は良い天気ですね。");
}

#[tokio::test]
async fn m3b_private_mode_blocks_unapproved_remote_and_cleans_workspace() {
    assert_deps();
    let root = tempfile::tempdir().unwrap();
    let source = make_av_video_source(root.path(), "private_clip.mp4", 3);
    let output_dir = root.path().join("outputs");

    let transport = Arc::new(DualFlowTransport {
        remote_calls: AtomicUsize::new(0),
        local_calls: AtomicUsize::new(0),
        remote_started: Mutex::new(Vec::new()),
        remote_finished: Mutex::new(Vec::new()),
        local_started: Mutex::new(Vec::new()),
        saw_dictionary_term: AtomicBool::new(false),
        remote_delay: Duration::ZERO,
        refuse_first_chunk: false,
        fail_all_remote: false,
        fail_all_local: false,
    });
    let (scheduler, sqlite, _work_root, private_root) =
        make_scheduler(root.path(), transport.clone());

    let remote_ep = TranslationEndpoint::new(
        "https://api.deepseek.example/v1/chat/completions",
        "deepseek-chat",
        None,
    )
    .unwrap();

    // 1. Unapproved Private Mode: 0 remote requests, 0 SQLite rows, 0 leftover temp files.
    let mut stt_params = SttEngineParams::kotoba_whisper();
    stt_params.dry_run_stt = true;
    let req_blocked = build_subtitle_only_job(
        "m3b-priv-blocked".into(),
        SourceMedia::new(&source).unwrap(),
        None,
        output_dir.join("blocked"),
        PrivateMode(true),
        0,
        SubtitleJobSpec {
            stt_command: engine_cmd("engines/stt-kotoba-whisper/entrypoint.py"),
            stt_params: stt_params.clone(),
            translation: Some(SubtitleTranslationConfig {
                target_language: "ko".into(),
                dictionary: TermDictionary::default(),
                chunk_lines: NonZeroUsize::new(4).unwrap(),
                overlap: 0,
                remote: Some(remote_ep.clone()),
                local: None,
                local_required_vram_mb: 0,
                approval: None,
                local_only: false,
            }),
            output_options: SubtitleOutputOptions {
                write_srt: false,
                dual_subtitles: false,
                soft_mux: false,
                target_language: "ko".into(),
            },
            required_vram_mb: 4096,
        },
    )
    .unwrap();

    let blocked = scheduler.submit(req_blocked).wait().await.unwrap();
    assert_eq!(blocked.state, JobState::Completed);
    assert_eq!(transport.remote_calls.load(Ordering::SeqCst), 0);
    assert!(blocked.untranslated_count > 0);
    assert_eq!(sqlite.job_count().unwrap(), 0);
    let leftover_session_dirs = |dir: &Path| {
        fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name() != ".workspace-lock")
            .count()
    };
    assert_eq!(leftover_session_dirs(&private_root), 0);

    // 2. Approved Private Mode for a specific origin: allows remote call, still 0 SQLite rows & clean dir.
    let approval = SessionApproval::explicitly_approve("m3b-priv-approved", &remote_ep);
    let req_approved = build_subtitle_only_job(
        "m3b-priv-approved".into(),
        SourceMedia::new(&source).unwrap(),
        None,
        output_dir.join("approved"),
        PrivateMode(true),
        0,
        SubtitleJobSpec {
            stt_command: engine_cmd("engines/stt-kotoba-whisper/entrypoint.py"),
            stt_params,
            translation: Some(SubtitleTranslationConfig {
                target_language: "ko".into(),
                dictionary: TermDictionary::default(),
                chunk_lines: NonZeroUsize::new(4).unwrap(),
                overlap: 0,
                remote: Some(remote_ep),
                local: None,
                local_required_vram_mb: 0,
                approval: Some(approval),
                local_only: false,
            }),
            output_options: SubtitleOutputOptions {
                write_srt: false,
                dual_subtitles: false,
                soft_mux: false,
                target_language: "ko".into(),
            },
            required_vram_mb: 4096,
        },
    )
    .unwrap();

    let approved = scheduler.submit(req_approved).wait().await.unwrap();
    assert_eq!(approved.state, JobState::Completed);
    assert_eq!(transport.remote_calls.load(Ordering::SeqCst), 1);
    assert_eq!(approved.untranslated_count, 0);
    assert_eq!(sqlite.job_count().unwrap(), 0);
    assert_eq!(leftover_session_dirs(&private_root), 0);
}

#[test]
fn m3b_persistence_crud_for_term_dictionary_and_translation_profile() {
    let root = tempfile::tempdir().unwrap();
    let db_path = root.path().join("legacy.sqlite");

    // Simulate legacy DB created before translation_profiles existed.
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE jobs (id TEXT PRIMARY KEY, spec TEXT NOT NULL, workspace TEXT NOT NULL, state TEXT NOT NULL, outputs TEXT NOT NULL DEFAULT '[]', untranslated INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE term_dictionaries (name TEXT PRIMARY KEY, value TEXT NOT NULL);",
        )
        .unwrap();
    }

    let store = SqliteStore::open(&db_path).unwrap();
    let secrets = MemorySecretStore::default();
    let plain_api_key = "sk-test-super-secret-value-never-in-sqlite";
    secrets.set("deepseek-cred-1", plain_api_key).unwrap();

    // TermDictionary CRUD
    let dict_a = TermDictionary {
        entries: vec![TermEntry {
            source: "東京".into(),
            target: "도쿄".into(),
        }],
    };
    let dict_b = TermDictionary {
        entries: vec![TermEntry {
            source: "大阪".into(),
            target: "오사카".into(),
        }],
    };
    store.save_term_dictionary("beta", &dict_b).unwrap();
    store.save_term_dictionary("alpha", &dict_a).unwrap();
    assert_eq!(
        store.load_term_dictionary("alpha").unwrap(),
        Some(dict_a.clone())
    );
    let all_dicts = store.list_term_dictionaries().unwrap();
    assert_eq!(all_dicts.len(), 2);
    assert_eq!(all_dicts[0].0, "alpha");
    assert_eq!(all_dicts[1].0, "beta");
    assert!(store.delete_term_dictionary("alpha").unwrap());
    assert!(!store.delete_term_dictionary("alpha").unwrap());
    assert_eq!(store.load_term_dictionary("alpha").unwrap(), None);

    // StoredTranslationProfile CRUD
    let remote = StoredTranslationProfile {
        id: "prof-deepseek".into(),
        name: "DeepSeek Remote".into(),
        base_url: "https://api.deepseek.com/v1/chat/completions".into(),
        model: "deepseek-chat".into(),
        is_local: false,
        credential_id: Some("deepseek-cred-1".into()),
    };
    let local = StoredTranslationProfile {
        id: "prof-basalt".into(),
        name: "Basalt Local".into(),
        base_url: "http://127.0.0.1:11434/v1/chat/completions".into(),
        model: "qwen2.5:14b".into(),
        is_local: true,
        credential_id: None,
    };
    store.save_translation_profile(&remote).unwrap();
    store.save_translation_profile(&local).unwrap();
    assert_eq!(
        store.load_translation_profile("prof-deepseek").unwrap(),
        Some(remote.clone())
    );
    let listed = store.list_translation_profiles().unwrap();
    assert_eq!(listed, vec![local.clone(), remote.clone()]);

    // Security validations: spoofed is_local, plain HTTP remote, query secret.
    assert!(store
        .save_translation_profile(&StoredTranslationProfile {
            id: "bad-spoof".into(),
            name: "Spoof".into(),
            base_url: "https://api.deepseek.com/v1/chat/completions".into(),
            model: "deepseek-chat".into(),
            is_local: true,
            credential_id: None,
        })
        .is_err());
    assert!(store
        .save_translation_profile(&StoredTranslationProfile {
            id: "bad-http".into(),
            name: "Insecure".into(),
            base_url: "http://api.deepseek.com/v1/chat/completions".into(),
            model: "deepseek-chat".into(),
            is_local: false,
            credential_id: None,
        })
        .is_err());
    assert!(store
        .save_translation_profile(&StoredTranslationProfile {
            id: "bad-query".into(),
            name: "QuerySecret".into(),
            base_url: "https://api.deepseek.com/v1/chat/completions?api_key=sk-leak".into(),
            model: "deepseek-chat".into(),
            is_local: false,
            credential_id: None,
        })
        .is_err());

    // Confirm raw SQLite bytes never contain the plaintext API key.
    let db_bytes = fs::read(&db_path).unwrap();
    assert!(
        !db_bytes
            .windows(plain_api_key.len())
            .any(|window| window == plain_api_key.as_bytes()),
        "plaintext API key must never be stored in SQLite"
    );
    assert_eq!(
        secrets.get("deepseek-cred-1").unwrap().as_deref(),
        Some(plain_api_key)
    );

    assert!(store.delete_translation_profile("prof-deepseek").unwrap());
    assert!(!store.delete_translation_profile("prof-deepseek").unwrap());
    assert_eq!(
        store.load_translation_profile("prof-deepseek").unwrap(),
        None
    );
}

// v1.4.0 may replace the current combined-job resume policy.
#[tokio::test]
async fn characterization_current_behavior_video_plus_subtitle_resume_preserves_checkpoint() {
    assert_deps();
    let root = tempfile::tempdir().unwrap();
    let source = make_av_video_source(root.path(), "major1_resume.mp4", 3);
    let output_dir = root.path().join("outputs");

    let transport = Arc::new(DualFlowTransport {
        remote_calls: AtomicUsize::new(0),
        local_calls: AtomicUsize::new(0),
        remote_started: Mutex::new(Vec::new()),
        remote_finished: Mutex::new(Vec::new()),
        local_started: Mutex::new(Vec::new()),
        saw_dictionary_term: AtomicBool::new(false),
        remote_delay: Duration::ZERO,
        refuse_first_chunk: false,
        fail_all_remote: false,
        fail_all_local: false,
    });
    let (scheduler, sqlite, _work_root, _private_root) = make_scheduler(root.path(), transport);

    let mut stt_params = SttEngineParams::kotoba_whisper();
    stt_params.dry_run_stt = true;
    stt_params.language = "ja".into();

    // Stage 1 (watermark-lama dry-run) succeeds and writes a checkpoint;
    // Stage 2 (mosaic-kukkiri-kiyo-v4 with dry_run_restore=false) fails cleanly because kukkiri isn't installed.
    let video_spec = VideoPipelineJobSpec {
        job_id: "m3b-major1-job".into(),
        source_media: SourceMedia::new(&source).unwrap(),
        clip_range: Some(ClipRange::new(0, 1500).unwrap()),
        stage_order: StageOrder::new(vec![Stage::WatermarkRemoval, Stage::MosaicRestoration])
            .unwrap(),
        stages: vec![
            VideoStageSpec::watermark_lama(
                engine_cmd("engines/watermark-lama/entrypoint.py"),
                WatermarkLamaParams {
                    mask_regions: vec![[0.6, 0.7, 0.25, 0.15]],
                    crop_padding: 16,
                    dry_run_inpaint: true,
                },
            )
            .unwrap(),
            VideoStageSpec::mosaic_kukkiri_kiyo_v4(
                engine_cmd("engines/mosaic-kukkiri-kiyo-v4/entrypoint.py"),
                hinomo_runtime::pipeline::MosaicKukkiriParams {
                    model: "kiyo-v4".into(),
                    sensitivity: "high".into(),
                    skip_check: false,
                    dry_run_restore: false,
                },
            )
            .unwrap(),
        ],
        output_directory: output_dir,
        private_mode: PrivateMode(false),
        hardware_tier: None,
        priority: 0,
    };

    let request = build_video_and_subtitle_pipeline_job(
        video_spec,
        SubtitleJobSpec {
            stt_command: engine_cmd("engines/stt-kotoba-whisper/entrypoint.py"),
            stt_params,
            translation: Some(SubtitleTranslationConfig {
                target_language: "ko".into(),
                dictionary: TermDictionary::default(),
                chunk_lines: NonZeroUsize::new(2).unwrap(),
                overlap: 0,
                remote: Some(
                    TranslationEndpoint::new(
                        "https://api.deepseek.example/v1/chat/completions",
                        "deepseek-chat",
                        None,
                    )
                    .unwrap(),
                ),
                local: None,
                local_required_vram_mb: 0,
                approval: None,
                local_only: false,
            }),
            output_options: SubtitleOutputOptions {
                write_srt: true,
                dual_subtitles: true,
                soft_mux: true,
                target_language: "ko".into(),
            },
            required_vram_mb: 4096,
        },
    )
    .unwrap();

    let result = scheduler
        .submit_with_options(
            request,
            SubmitOptions {
                final_encode: Some(FinalEncodeConfig::new(
                    NvencCodec::Hevc,
                    MediaTools::default(),
                )),
                progress: None,
            },
        )
        .wait()
        .await
        .unwrap();
    assert_eq!(result.state, JobState::Failed);

    let checkpoints_before = sqlite.checkpoints("m3b-major1-job").unwrap();
    assert_eq!(checkpoints_before.len(), 1);
    assert_eq!(checkpoints_before[0].stage_id, "watermark-removal");

    let summary = sqlite
        .list_jobs()
        .unwrap()
        .into_iter()
        .find(|j| j.id == "m3b-major1-job")
        .unwrap();
    assert!(
        !summary.resumable,
        "video+subtitle job must not be marked resumable"
    );

    let resume_err = scheduler
        .resume_job("m3b-major1-job", SubmitOptions::default())
        .err()
        .expect("resume_job must reject video+subtitle jobs");
    assert!(
        matches!(
            resume_err,
            hinomo_runtime::scheduler::SchedulerError::NotResumable
        ),
        "expected NotResumable, got {resume_err:?}"
    );
    assert_eq!(
        sqlite.job_state("m3b-major1-job").unwrap().as_deref(),
        Some("failed")
    );
    assert_eq!(
        sqlite.checkpoints("m3b-major1-job").unwrap(),
        checkpoints_before
    );
}

#[tokio::test]
async fn m3b_minor3_minor4_unique_srt_filenames_and_source_lang_on_total_failure() {
    assert_deps();
    let root = tempfile::tempdir().unwrap();
    let source = make_av_video_source(root.path(), "rerun_clip.mp4", 3);
    let output_dir = root.path().join("outputs");
    fs::create_dir_all(&output_dir).unwrap();

    let existing_ja = output_dir.join("rerun_clip.ja.srt");
    let existing_dual = output_dir.join("rerun_clip.dual.srt");
    fs::write(&existing_ja, "EXISTING_JA").unwrap();
    fs::write(&existing_dual, "EXISTING_DUAL").unwrap();

    let transport = Arc::new(DualFlowTransport {
        remote_calls: AtomicUsize::new(0),
        local_calls: AtomicUsize::new(0),
        remote_started: Mutex::new(Vec::new()),
        remote_finished: Mutex::new(Vec::new()),
        local_started: Mutex::new(Vec::new()),
        saw_dictionary_term: AtomicBool::new(false),
        remote_delay: Duration::ZERO,
        refuse_first_chunk: false,
        fail_all_remote: true,
        fail_all_local: true,
    });
    let (scheduler, _sqlite, _work_root, _private_root) = make_scheduler(root.path(), transport);

    let mut stt_params = SttEngineParams::kotoba_whisper();
    stt_params.dry_run_stt = true;
    stt_params.language = "ja".into();

    let request = build_subtitle_only_job(
        "m3b-minor34".into(),
        SourceMedia::new(&source).unwrap(),
        None,
        output_dir.clone(),
        PrivateMode(false),
        0,
        SubtitleJobSpec {
            stt_command: engine_cmd("engines/stt-kotoba-whisper/entrypoint.py"),
            stt_params,
            translation: Some(SubtitleTranslationConfig {
                target_language: "ko".into(),
                dictionary: TermDictionary::default(),
                chunk_lines: NonZeroUsize::new(2).unwrap(),
                overlap: 0,
                remote: Some(
                    TranslationEndpoint::new(
                        "https://api.deepseek.example/v1/chat/completions",
                        "deepseek-chat",
                        None,
                    )
                    .unwrap(),
                ),
                local: Some(
                    TranslationEndpoint::new(
                        "http://127.0.0.1:11434/v1/chat/completions",
                        "basalt-local",
                        None,
                    )
                    .unwrap(),
                ),
                local_required_vram_mb: 2048,
                approval: None,
                local_only: false,
            }),
            output_options: SubtitleOutputOptions {
                write_srt: true,
                dual_subtitles: true,
                soft_mux: false,
                target_language: "ko".into(),
            },
            required_vram_mb: 4096,
        },
    )
    .unwrap();

    let result = scheduler.submit(request).wait().await.unwrap();
    assert_eq!(result.state, JobState::Completed, "{:?}", result.failure);
    assert_eq!(fs::read_to_string(&existing_ja).unwrap(), "EXISTING_JA");
    assert_eq!(fs::read_to_string(&existing_dual).unwrap(), "EXISTING_DUAL");

    let names: Vec<String> = result
        .outputs
        .iter()
        .map(|a| a.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(
        names
            .iter()
            .any(|n| n.starts_with("rerun_clip.ja-") && n.ends_with(".srt")),
        "expected unique-suffixed source-language SRT in {names:?}"
    );
    assert!(
        names
            .iter()
            .any(|n| n.starts_with("rerun_clip.dual-") && n.ends_with(".srt")),
        "expected unique-suffixed dual SRT in {names:?}"
    );
}
