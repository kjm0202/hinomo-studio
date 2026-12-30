use super::*;
use hinomo_core::translation::parse_srt;
use hinomo_runtime::{catalog::ComputeBackend, pipeline::STT_WHISPERX_ENGINE_ID};
use serde_json::json;
use std::sync::atomic::Ordering;

struct AppleMemory;

#[async_trait]
impl GpuMonitor for AppleMemory {
    fn backend(&self) -> ComputeBackend {
        ComputeBackend::AppleMps
    }

    fn unified_memory_ready(&self) -> Result<bool, RecoveryError> {
        Ok(true)
    }

    async fn available_vram_mb(&self) -> Result<u64, RecoveryError> {
        panic!("Apple translation must use unified memory")
    }
}

fn setup(root: &Path, refuse: bool) -> (AppRuntime, Arc<StubM3bTransport>) {
    let engines = test_engines_dir();
    let transport = Arc::new(StubM3bTransport {
        remote_calls: 0.into(),
        local_calls: 0.into(),
        saw_dict: false.into(),
        refuse_first_and_fail_local_second: refuse,
    });
    // Exercise the real app, supervisor, IPC, translation policy and publisher.
    // Supply a deterministic transcript instead of requiring model weights on CI.
    let adapter = r#"
import json, sys
from pathlib import Path
sys.path.insert(0, sys.argv[1])
import hinomo_ipc
session = hinomo_ipc.EngineSession()
spec = session.receive_run()
session.emit('ready')
p = spec['params']
assert p['device'] == 'mps' and p['language'] == 'en' and not p['dry_run_stt']
assert p['model_id'] == 'large-v3'
assert 'credential' not in json.dumps(p)
out = Path(spec['output_path'])
out.write_text(json.dumps({'language':'en', 'cues':[
    {'start_ms':100,'end_ms':580,'text':'First line.'},
    {'start_ms':610,'end_ms':1120,'text':'Second line.'}]}),encoding='utf-8')
session.result(str(out))
"#;
    let command = EngineCommand {
        program: python_for_tests(),
        args: vec![
            "-B".into(),
            "-c".into(),
            adapter.into(),
            engines.join("sdk").into_os_string(),
        ],
        env: Default::default(),
    };
    let app = AppRuntime::new_with_services(
        root.join("data"),
        engines,
        Arc::new(AppleMemory),
        Arc::new(StubUv),
        MediaTools::new(root.join("absent-ffmpeg"), root.join("absent-ffprobe")),
        None,
        Arc::new(MemorySecretStore::default()),
        transport.clone(),
    )
    .unwrap()
    .with_engine_command_overrides(HashMap::from([
        (STT_WHISPERX_ENGINE_ID.into(), command.clone()),
        (STT_KOTOBA_WHISPER_ENGINE_ID.into(), command),
    ]));
    for (id, base_url, local) in [
        (
            "remote",
            "https://example.invalid/v1/chat/completions",
            false,
        ),
        ("local", "http://127.0.0.1:11434/v1/chat/completions", true),
    ] {
        app.save_translation_profile(SaveTranslationProfileInput {
            id: Some(id.into()),
            name: id.into(),
            base_url: base_url.into(),
            model: "test".into(),
            is_local: local,
            api_key: None,
            clear_api_key: false,
        })
        .unwrap();
    }
    app.save_term_dictionary(SaveTermDictionaryInput {
        name: "terms".into(),
        entries: vec![TermEntry {
            source: "星の名前".into(),
            target: "별의 이름".into(),
        }],
    })
    .unwrap();
    (app, transport)
}

fn request(root: &Path) -> SubmitJobInput {
    let source = root.join("speech.wav");
    std::fs::write(&source, b"mock speech").unwrap();
    serde_json::from_value(json!({
        "source_path": source, "output_directory": root.join("subtitles"),
        "stages": [], "private_mode": true,
        "subtitle": {
            "stt_engine_id": STT_WHISPERX_ENGINE_ID, "source_language": " EN ",
            "target_language": "ko", "remote_profile_id": "remote",
            "local_profile_id": "local", "dictionary_name": "terms",
            "write_srt": true, "dual_subtitles": true,
        }
    }))
    .unwrap()
}

async fn submit(app: &AppRuntime, input: SubmitJobInput) -> crate::runtime::JobProgressEvent {
    let (tx, mut rx) = mpsc::unbounded_channel();
    app.submit_job(input, move |event| {
        let _ = tx.send(event);
    })
    .unwrap();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(30), rx.recv())
            .await
            .unwrap()
            .unwrap();
        if event.state != "running" && event.state != "queued" {
            assert_eq!(event.state, "completed", "{:?}", event.failure);
            return event;
        }
    }
}

#[tokio::test]
async fn apple_translates_with_local_remote_fallback_and_private_approval() {
    for (private, local_only, approve, refuse, remote, local) in [
        (false, false, false, false, 1, 0),
        (false, false, false, true, 1, 1),
        (false, true, false, false, 0, 1),
        (true, false, false, false, 0, 1),
        (true, false, true, false, 1, 0),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (app, transport) = setup(dir.path(), refuse);
        let mut input = request(dir.path());
        input.private_mode = private;
        let sub = input.subtitle.as_mut().unwrap();
        sub.local_only = local_only;
        if approve {
            sub.approve_private_remote = true;
            sub.approved_private_remote_origin = Some("https://example.invalid".into());
            sub.private_remote_approval_id = Some(Uuid::new_v4().to_string());
        }
        let replay = sub.clone();
        let event = submit(&app, input).await;
        assert_eq!(transport.remote_calls.load(Ordering::SeqCst), remote);
        assert_eq!(transport.local_calls.load(Ordering::SeqCst), local);
        assert!(transport.saw_dict.load(Ordering::SeqCst));
        assert_eq!(event.untranslated_count, 0);
        assert_eq!(event.outputs.len(), 2);
        let track = |suffix: &str| {
            let path = &event
                .outputs
                .iter()
                .find(|o| o.path.to_string_lossy().ends_with(suffix))
                .unwrap()
                .path;
            parse_srt(&std::fs::read_to_string(path).unwrap()).unwrap()
        };
        let primary = track(".ko.srt");
        let dual = track(".dual.srt");
        let prefix = if local == 1 { "로컬폴백" } else { "원격" };
        assert_eq!(primary.cues.len(), 2);
        assert_eq!(dual.cues.len(), 2);
        for (i, original) in ["First line.", "Second line."].iter().enumerate() {
            assert_eq!(primary.cues[i].text, format!("{prefix} {i}"));
            assert_eq!(dual.cues[i].text, format!("{prefix} {i}\n{original}"));
            assert_eq!(dual.cues[i].range, primary.cues[i].range);
        }
        if private {
            assert_eq!(app.sqlite_job_count().unwrap(), 0);
        }
        if approve {
            assert!(
                matches!(app.build_subtitle_job_spec("again",true,&replay), Err(e) if e.contains("consumed"))
            );
        }
    }
}

#[tokio::test]
async fn apple_dual_only_and_unapproved_remote_preserve_speech() {
    let dir = tempfile::tempdir().unwrap();
    let (app, transport) = setup(dir.path(), false);
    let mut input = request(dir.path());
    let sub = input.subtitle.as_mut().unwrap();
    sub.local_profile_id = None;
    sub.write_srt = false;
    let event = submit(&app, input).await;
    assert_eq!(transport.remote_calls.load(Ordering::SeqCst), 0);
    assert_eq!(event.untranslated_count, 2);
    assert_eq!(event.outputs.len(), 1);
    assert!(event.outputs[0]
        .path
        .to_string_lossy()
        .ends_with(".dual.srt"));
    let srt = std::fs::read_to_string(&event.outputs[0].path).unwrap();
    assert_eq!(srt.matches("First line.").count(), 1);
}

#[test]
fn apple_validates_language_outputs_and_private_destination_before_submission() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = setup(dir.path(), false);
    let spec = |sub: &SubtitleJobInput| app.build_subtitle_job_spec("job", true, sub);
    let mut s = request(dir.path()).subtitle.unwrap();
    s.stt_engine_id = STT_KOTOBA_WHISPER_ENGINE_ID.into();
    assert!(spec(&s).is_err());
    s.source_language = "ja".into();
    assert!(spec(&s).unwrap().translation.is_some());
    s.approve_private_remote = true;
    s.approved_private_remote_origin = Some("https://other.invalid".into());
    s.private_remote_approval_id = Some(Uuid::new_v4().to_string());
    assert!(matches!(spec(&s), Err(e) if e.contains("origin")));
    s.approve_private_remote = false;
    s.local_only = true;
    s.local_profile_id = None;
    assert!(spec(&s).is_err());
    s.dual_subtitles = false;
    s.write_srt = false;
    assert!(spec(&s).is_err());
    s.soft_mux = true;
    assert!(spec(&s).is_ok());
    s.dry_run_stt = true;
    assert!(spec(&s).is_err());
}
