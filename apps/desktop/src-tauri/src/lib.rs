pub mod operations;
pub mod runtime;

pub use hinomo_core as core;
pub use hinomo_media as media;
pub use hinomo_runtime as runtime_core;

use crate::runtime::{
    AppRuntime, EngineCatalogItem, FrameResponse, HardwareTierResponse, JobSummary,
    OperationSnapshot, PowerActionStatusResponse, PreviewSampleInput, PreviewSampleResponse,
    ProbeMediaResponse, RecoverablePrivateSession, SaveTermDictionaryInput,
    SaveTranslationProfileInput, SchedulePowerActionInput, SubmitJobInput, SystemResourcesResponse,
    TermDictionaryView, TranslationProfileView,
};
use hinomo_runtime::{
    ffmpeg::FfmpegStatus,
    installer::{EngineInstallStatus, EnginePaths},
    persistence::{CheckpointFile, JobStorage},
    portable, updates,
};
use std::{path::PathBuf, sync::Arc};
use tauri::{AppHandle, Emitter, State};

#[tauri::command]
async fn get_ffmpeg_status(state: State<'_, Arc<AppRuntime>>) -> Result<FfmpegStatus, String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || runtime.get_ffmpeg_status())
        .await
        .map_err(|_| "FFmpeg status check task failed".to_string())
}

#[tauri::command]
async fn install_ffmpeg(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
) -> Result<FfmpegStatus, String> {
    state
        .install_ffmpeg(move |progress| {
            let _ = app.emit("ffmpeg-install-progress", progress);
        })
        .await
}

#[tauri::command]
async fn get_system_resources(
    state: State<'_, Arc<AppRuntime>>,
) -> Result<SystemResourcesResponse, String> {
    Ok(state.get_system_resources().await)
}
#[tauri::command]
async fn schedule_power_action(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
    input: SchedulePowerActionInput,
) -> Result<PowerActionStatusResponse, String> {
    state.inner().schedule_power_action(input, move |event| {
        app.emit("power-countdown", event)
            .map_err(|error| error.to_string())
    })
}
#[tauri::command]
async fn cancel_power_action(state: State<'_, Arc<AppRuntime>>) -> Result<bool, String> {
    state.cancel_power_action()
}

#[tauri::command]
async fn probe_media(
    state: State<'_, Arc<AppRuntime>>,
    path: PathBuf,
    from_start: Option<bool>,
) -> Result<ProbeMediaResponse, String> {
    state
        .probe_with_frame(path, from_start.unwrap_or(false))
        .await
}

#[tauri::command]
async fn extract_preview_frame(
    state: State<'_, Arc<AppRuntime>>,
    path: PathBuf,
    timestamp_ms: u64,
) -> Result<FrameResponse, String> {
    state.extract_preview_frame(path, timestamp_ms).await
}

#[tauri::command]
async fn list_engines(state: State<'_, Arc<AppRuntime>>) -> Result<Vec<EngineCatalogItem>, String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || runtime.list_engines())
        .await
        .map_err(|_| "engine catalog task failed".to_string())?
}

#[tauri::command]
async fn save_engine_paths(
    state: State<'_, Arc<AppRuntime>>,
    engine_id: String,
    paths: EnginePaths,
) -> Result<(), String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || runtime.save_engine_paths(&engine_id, paths))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn portable_status(
    state: State<'_, Arc<AppRuntime>>,
    privacy: State<'_, updates::UpdatePrivacy>,
    latest_tag: String,
) -> Result<(), portable::Error> {
    if privacy.is_private() {
        return Err(portable::Error::Private);
    }
    portable::preflight(&latest_tag, cfg!(feature = "custom-protocol"))?;
    let _reservation = state.reserve_update()?;
    Ok(())
}

#[tauri::command]
async fn apply_portable_update(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
    privacy: State<'_, updates::UpdatePrivacy>,
    latest_tag: String,
) -> Result<(), portable::Error> {
    if privacy.is_private() {
        return Err(portable::Error::Private);
    }
    let reservation = state.reserve_update()?;
    portable::prepare(
        &latest_tag,
        cfg!(feature = "custom-protocol"),
        &privacy,
        |stage| {
            let _ = app.emit("portable-progress", stage);
        },
    )
    .await?;
    std::mem::forget(reservation);
    app.exit(0);
    Ok(())
}

#[derive(Default)]
struct StartupGate(std::sync::OnceLock<Result<(), portable::Error>>);

impl StartupGate {
    fn allows(&self, command: &str) -> bool {
        command == "confirm_portable_health" || matches!(self.0.get(), Some(Ok(())))
    }
}

#[tauri::command]
async fn confirm_portable_health(gate: State<'_, Arc<StartupGate>>) -> Result<(), portable::Error> {
    *gate.0.get_or_init(portable::health)
}

#[tauri::command]
fn set_private_mode(privacy: State<'_, updates::UpdatePrivacy>, private_mode: bool) {
    privacy.set_private(private_mode);
}

#[tauri::command]
async fn check_app_update(
    privacy: State<'_, updates::UpdatePrivacy>,
    state: State<'_, Arc<AppRuntime>>,
    private_mode: bool,
    force_manual: bool,
) -> Result<updates::AppUpdate, String> {
    updates::check_app(
        state.data_dir(),
        env!("CARGO_PKG_VERSION"),
        &privacy,
        private_mode,
        force_manual,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn dismiss_app_update(
    privacy: State<'_, updates::UpdatePrivacy>,
    state: State<'_, Arc<AppRuntime>>,
    latest_tag: String,
) -> Result<updates::AppUpdate, String> {
    updates::dismiss_app(
        state.data_dir(),
        env!("CARGO_PKG_VERSION"),
        &latest_tag,
        &privacy,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn open_app_release(latest_tag: String) -> Result<(), String> {
    let url = updates::app_release_url(&latest_tag).ok_or("invalid release tag")?;
    open_github_url(url)
}

#[tauri::command]
async fn check_engine_updates(
    privacy: State<'_, updates::UpdatePrivacy>,
    state: State<'_, Arc<AppRuntime>>,
    private_mode: bool,
    force_manual: bool,
) -> Result<updates::Report, String> {
    updates::check(
        state.data_dir(),
        state.compute_backend(),
        &privacy,
        private_mode,
        force_manual,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
async fn set_auto_check_updates(
    state: State<'_, Arc<AppRuntime>>,
    enabled: bool,
) -> Result<updates::Report, String> {
    updates::set_auto(state.data_dir(), state.compute_backend(), enabled)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn dismiss_engine_update(
    state: State<'_, Arc<AppRuntime>>,
    engine_id: String,
    latest_rev: String,
) -> Result<updates::Report, String> {
    updates::dismiss(
        state.data_dir(),
        state.compute_backend(),
        &engine_id,
        &latest_rev,
    )
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn open_engine_changes(
    state: State<'_, Arc<AppRuntime>>,
    engine_id: String,
    latest_rev: String,
) -> Result<(), String> {
    let url = updates::change_url(state.compute_backend(), &engine_id, &latest_rev)
        .ok_or("invalid revision")?;
    open_github_url(url)
}

fn open_github_url(url: String) -> Result<(), String> {
    let opener = if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    hinomo_core::background_command(opener)
        .arg(url)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
async fn install_engine(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
    engine_id: String,
    accepted_license: bool,
) -> Result<EngineInstallStatus, String> {
    state
        .install_engine_with_events(
            engine_id,
            accepted_license,
            |_| {},
            move |event| {
                let _ = app.emit("engine-install-progress", event);
            },
        )
        .await
}

#[tauri::command]
async fn uninstall_engine(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
    engine_id: String,
) -> Result<(), String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        runtime.uninstall_engine_with_events(&engine_id, |event| {
            let _ = app.emit("engine-install-progress", event);
        })
    })
    .await
    .map_err(|_| "engine uninstall task failed".to_string())?
}

#[tauri::command]
fn list_active_operations(state: State<'_, Arc<AppRuntime>>) -> Vec<OperationSnapshot> {
    state.list_active_operations()
}

#[tauri::command]
async fn cancel_engine_install(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
    engine_id: String,
) -> Result<(), String> {
    let event = state.request_cancel_install(&engine_id)?;
    app.emit("engine-install-progress", event)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn cancel_preview_sample(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
) -> Result<(), String> {
    let event = state.request_cancel_preview()?;
    app.emit("preview-progress", event)
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn clear_engine_weights(
    state: State<'_, Arc<AppRuntime>>,
    engine_id: String,
) -> Result<u64, String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || runtime.clear_engine_weights(engine_id))
        .await
        .map_err(|_| "weight cleanup task failed".to_string())?
}

#[tauri::command]
async fn open_engine_folder(
    state: State<'_, Arc<AppRuntime>>,
    engine_id: String,
    target: String,
) -> Result<(), String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || runtime.open_engine_folder(engine_id, target))
        .await
        .map_err(|_| "engine folder task failed".to_string())?
}

#[tauri::command]
async fn register_byob_engine(
    state: State<'_, Arc<AppRuntime>>,
    engine_id: String,
    sdk_path: PathBuf,
    accepted_license: bool,
) -> Result<EngineInstallStatus, String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        runtime.register_byob_engine(&engine_id, &sdk_path, accepted_license)
    })
    .await
    .map_err(|_| "BYOB engine registration task failed".to_string())?
}

#[tauri::command]
async fn run_preview_sample(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
    request: PreviewSampleInput,
) -> Result<PreviewSampleResponse, String> {
    state
        .run_preview_sample_with_progress(request, move |event| {
            let _ = app.emit("preview-progress", event);
        })
        .await
}

#[tauri::command]
async fn detect_hardware_tier(
    state: State<'_, Arc<AppRuntime>>,
) -> Result<HardwareTierResponse, String> {
    Ok(state.detect_hardware_tier().await)
}

#[tauri::command]
async fn submit_job(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
    request: SubmitJobInput,
) -> Result<JobSummary, String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        runtime.submit_job(request, move |event| {
            let _ = app.emit("job-progress", event);
        })
    })
    .await
    .map_err(|_| "job submission task failed".to_string())?
}

#[tauri::command]
async fn list_recoverable_private_sessions(
    state: State<'_, Arc<AppRuntime>>,
) -> Result<Vec<RecoverablePrivateSession>, String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || runtime.list_recoverable_private_sessions())
        .await
        .map_err(|_| "Private session scan failed".to_string())?
}

#[tauri::command]
async fn resume_private_recovery_session(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
    session_id: String,
    output_directory: Option<String>,
    same_as_source: Option<bool>,
) -> Result<JobSummary, String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        runtime.resume_private_recovery_session(
            &session_id,
            output_directory,
            same_as_source,
            move |event| {
                let _ = app.emit("job-progress", event);
            },
        )
    })
    .await
    .map_err(|_| "Private session resume failed".to_string())?
}

#[tauri::command]
async fn discard_private_recovery_session(
    state: State<'_, Arc<AppRuntime>>,
    session_id: String,
) -> Result<bool, String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || runtime.discard_private_recovery_session(&session_id))
        .await
        .map_err(|_| "Private session cleanup failed".to_string())?
}

#[tauri::command]
async fn job_storage(state: State<'_, Arc<AppRuntime>>) -> Result<JobStorage, String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || runtime.job_storage())
        .await
        .map_err(|_| "job_storage task failed".to_string())?
}

#[tauri::command]
async fn start_checkpoint_playback(
    state: State<'_, Arc<AppRuntime>>,
    file: CheckpointFile,
    start_ms: u64,
) -> Result<String, String> {
    state.inner().start_checkpoint_playback(file, start_ms)
}

#[tauri::command]
async fn read_checkpoint_playback(
    state: State<'_, Arc<AppRuntime>>,
    session: String,
) -> Result<tauri::ipc::Response, String> {
    state
        .read_checkpoint_playback(&session)
        .await
        .map(tauri::ipc::Response::new)
}

#[tauri::command]
async fn stop_checkpoint_playback(
    state: State<'_, Arc<AppRuntime>>,
    session: String,
) -> Result<(), String> {
    state.stop_checkpoint_playback(&session)
}

#[tauri::command]
async fn open_checkpoint_folder(
    state: State<'_, Arc<AppRuntime>>,
    file: CheckpointFile,
) -> Result<(), String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || runtime.open_checkpoint_folder(file))
        .await
        .map_err(|_| "open_checkpoint_folder task failed".to_string())?
}

#[tauri::command]
async fn delete_checkpoint(
    state: State<'_, Arc<AppRuntime>>,
    file: CheckpointFile,
) -> Result<(), String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || runtime.delete_checkpoint(&file))
        .await
        .map_err(|_| "delete_checkpoint task failed".to_string())?
}

#[tauri::command]
async fn remove_job_history(
    state: State<'_, Arc<AppRuntime>>,
    entries: Vec<runtime::HistoryEntry>,
    files: Vec<CheckpointFile>,
) -> Result<usize, String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || runtime.remove_job_history(&entries, &files))
        .await
        .map_err(|_| "remove_job_history task failed".to_string())?
}

#[tauri::command]
async fn open_job_output(
    state: State<'_, Arc<AppRuntime>>,
    job_id: String,
    index: usize,
    folder: bool,
) -> Result<(), String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || runtime.open_job_output(&job_id, index, folder))
        .await
        .map_err(|_| "open_job_output task failed".to_string())?
}

#[tauri::command]
async fn set_checkpoint_retention(
    state: State<'_, Arc<AppRuntime>>,
    days: u32,
) -> Result<(), String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || runtime.set_checkpoint_retention(days))
        .await
        .map_err(|_| "set_checkpoint_retention task failed".to_string())?
}

#[tauri::command]
async fn resume_job(
    app: AppHandle,
    state: State<'_, Arc<AppRuntime>>,
    job_id: String,
) -> Result<JobSummary, String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || {
        runtime.resume_job(&job_id, move |event| {
            let _ = app.emit("job-progress", event);
        })
    })
    .await
    .map_err(|_| "job resume task failed".to_string())?
}

#[tauri::command]
async fn cancel_job(state: State<'_, Arc<AppRuntime>>, job_id: String) -> Result<bool, String> {
    state.cancel_job(&job_id)
}

#[tauri::command]
async fn list_jobs(state: State<'_, Arc<AppRuntime>>) -> Result<Vec<JobSummary>, String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || runtime.list_jobs())
        .await
        .map_err(|_| "job list task failed".to_string())?
}

#[tauri::command]
async fn list_translation_profiles(
    state: State<'_, Arc<AppRuntime>>,
) -> Result<Vec<TranslationProfileView>, String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || runtime.list_translation_profiles())
        .await
        .map_err(|_| "translation profile list task failed".to_string())?
}

#[tauri::command]
async fn save_translation_profile(
    state: State<'_, Arc<AppRuntime>>,
    input: SaveTranslationProfileInput,
) -> Result<TranslationProfileView, String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || runtime.save_translation_profile(input))
        .await
        .map_err(|_| "translation profile save task failed".to_string())?
}

#[tauri::command]
async fn delete_translation_profile(
    state: State<'_, Arc<AppRuntime>>,
    id: String,
) -> Result<bool, String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || runtime.delete_translation_profile(&id))
        .await
        .map_err(|_| "translation profile delete task failed".to_string())?
}

#[tauri::command]
async fn list_term_dictionaries(
    state: State<'_, Arc<AppRuntime>>,
) -> Result<Vec<TermDictionaryView>, String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || runtime.list_term_dictionaries())
        .await
        .map_err(|_| "term dictionary list task failed".to_string())?
}

#[tauri::command]
async fn save_term_dictionary(
    state: State<'_, Arc<AppRuntime>>,
    dictionary: SaveTermDictionaryInput,
) -> Result<TermDictionaryView, String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || runtime.save_term_dictionary(dictionary))
        .await
        .map_err(|_| "term dictionary save task failed".to_string())?
}

#[tauri::command]
async fn delete_term_dictionary(
    state: State<'_, Arc<AppRuntime>>,
    name: String,
) -> Result<bool, String> {
    let runtime = state.inner().clone();
    tokio::task::spawn_blocking(move || runtime.delete_term_dictionary(&name))
        .await
        .map_err(|_| "term dictionary delete task failed".to_string())?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    run_with_gate(None)
}

pub fn run_recovery(error: portable::Error) {
    run_with_gate(Some(error))
}

fn run_with_gate(failure: Option<portable::Error>) {
    let gate = Arc::new(StartupGate::default());
    let mut builder = tauri::Builder::default().manage(gate.clone());
    if let Some(error) = failure {
        let _ = gate.0.set(Err(error));
    } else {
        let app_runtime = Arc::new(
            AppRuntime::initialize_default().expect("failed to initialize Hinomo Studio runtime"),
        );
        builder = builder
            .plugin(tauri_plugin_dialog::init())
            .manage(app_runtime)
            .manage(updates::UpdatePrivacy::default());
    }
    let commands: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
        get_ffmpeg_status,
        install_ffmpeg,
        probe_media,
        extract_preview_frame,
        list_engines,
        save_engine_paths,
        set_private_mode,
        portable_status,
        apply_portable_update,
        confirm_portable_health,
        check_app_update,
        dismiss_app_update,
        open_app_release,
        check_engine_updates,
        set_auto_check_updates,
        dismiss_engine_update,
        open_engine_changes,
        install_engine,
        uninstall_engine,
        list_active_operations,
        cancel_engine_install,
        cancel_preview_sample,
        clear_engine_weights,
        open_engine_folder,
        register_byob_engine,
        get_system_resources,
        schedule_power_action,
        cancel_power_action,
        detect_hardware_tier,
        run_preview_sample,
        submit_job,
        job_storage,
        start_checkpoint_playback,
        read_checkpoint_playback,
        stop_checkpoint_playback,
        open_checkpoint_folder,
        delete_checkpoint,
        remove_job_history,
        open_job_output,
        set_checkpoint_retention,
        resume_job,
        list_recoverable_private_sessions,
        resume_private_recovery_session,
        discard_private_recovery_session,
        cancel_job,
        list_jobs,
        list_translation_profiles,
        save_translation_profile,
        delete_translation_profile,
        list_term_dictionaries,
        save_term_dictionary,
        delete_term_dictionary
    ];
    builder
        .invoke_handler(move |invoke| {
            if !gate.allows(invoke.message.command()) {
                invoke.resolver.reject(portable::Error::Recovery);
                return true;
            }
            commands(invoke)
        })
        .run(tauri::generate_context!())
        .expect("error while running Hinomo Studio");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::ClipRangeInput;
    use async_trait::async_trait;
    use hinomo_media::{MediaTools, NvencCodec};
    use hinomo_runtime::{
        installer::{InstallerError, UvProvider},
        supervisor::{EngineCommand, GpuMonitor, RecoveryError},
    };
    use std::{env, fs, path::Path, time::Duration};
    use tokio::sync::mpsc;

    #[allow(dead_code)]
    async fn _assert_commands_are_async(
        app: AppHandle,
        make_state: impl Fn() -> State<'static, Arc<AppRuntime>>,
        preview: PreviewSampleInput,
        submit: SubmitJobInput,
        profile: SaveTranslationProfileInput,
        dictionary: SaveTermDictionaryInput,
    ) {
        let _ = get_ffmpeg_status(make_state()).await;
        let _ = install_ffmpeg(app.clone(), make_state()).await;
        let _ = probe_media(make_state(), PathBuf::new(), None).await;
        let _ = extract_preview_frame(make_state(), PathBuf::new(), 0).await;
        let _ = list_engines(make_state()).await;
        let _ = install_engine(app.clone(), make_state(), String::new(), false).await;
        let _ = uninstall_engine(app.clone(), make_state(), String::new()).await;
        let _ = register_byob_engine(make_state(), String::new(), PathBuf::new(), false).await;
        let _ = get_system_resources(make_state()).await;
        let _ = schedule_power_action(
            app.clone(),
            make_state(),
            SchedulePowerActionInput {
                action: hinomo_runtime::power::PowerAction::None,
                grace_seconds: 0,
                only_if_all_succeeded: true,
                tracked_job_ids: vec![],
            },
        )
        .await;
        let _ = cancel_power_action(make_state()).await;
        let _ = detect_hardware_tier(make_state()).await;
        let _ = run_preview_sample(app.clone(), make_state(), preview).await;
        let _ = submit_job(app.clone(), make_state(), submit).await;
        let _ = list_recoverable_private_sessions(make_state()).await;
        let _ =
            resume_private_recovery_session(app.clone(), make_state(), String::new(), None, None)
                .await;
        let _ = discard_private_recovery_session(make_state(), String::new()).await;
        let _ = resume_job(app, make_state(), String::new()).await;
        let _ = cancel_job(make_state(), String::new()).await;
        let _ = list_jobs(make_state()).await;
        let _ = list_translation_profiles(make_state()).await;
        let _ = save_translation_profile(make_state(), profile).await;
        let _ = delete_translation_profile(make_state(), String::new()).await;
        let _ = list_term_dictionaries(make_state()).await;
        let _ = save_term_dictionary(make_state(), dictionary).await;
        let _ = delete_term_dictionary(make_state(), String::new()).await;
    }

    struct ReadyGpu;
    #[async_trait]
    impl GpuMonitor for ReadyGpu {
        async fn available_vram_mb(&self) -> Result<u64, RecoveryError> {
            Ok(16384)
        }
    }

    struct StubUv;
    #[async_trait]
    impl UvProvider for StubUv {
        fn find_on_path(&self) -> Option<PathBuf> {
            None
        }
        async fn download(&self, _destination: &Path) -> Result<(), InstallerError> {
            Err(InstallerError::Download("offline test stub".into()))
        }
    }

    fn python_for_tests() -> PathBuf {
        env::var_os("HINOMO_PYTHON")
            .map(PathBuf::from)
            .unwrap_or_else(|| "python".into())
    }

    fn test_engines_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../engines")
            .canonicalize()
            .unwrap()
    }

    fn make_test_video(path: &Path, seconds: u32) {
        let output = std::process::Command::new("ffmpeg")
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
                &seconds.to_string(),
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ])
            .arg(path)
            .output()
            .unwrap();
        assert!(output.status.success());
    }

    #[test]
    fn m1_submit_job_runs_cancels_and_completes_from_non_tokio_thread() {
        assert!(
            tokio::runtime::Handle::try_current().is_err(),
            "test must start outside a Tokio runtime"
        );

        let py_ok = std::process::Command::new(python_for_tests())
            .args(["-c", "import av, cv2, numpy"])
            .output()
            .is_ok_and(|output| output.status.success());
        let ff_ok = std::process::Command::new("ffmpeg")
            .arg("-version")
            .output()
            .is_ok_and(|output| output.status.success());
        assert!(
            py_ok && ff_ok,
            "requires ffmpeg and HINOMO_PYTHON with av, cv2, numpy"
        );

        let dir = tempfile::tempdir().unwrap();
        let short_source = dir.path().join("short.mp4");
        let long_source = dir.path().join("long.mp4");
        let output_dir = dir.path().join("outputs");
        let cancel_output_dir = dir.path().join("cancel-outputs");
        fs::create_dir(&output_dir).unwrap();
        fs::create_dir(&cancel_output_dir).unwrap();
        make_test_video(&short_source, 2);
        make_test_video(&long_source, 30);

        let engines_dir = test_engines_dir();
        let lama_cmd = EngineCommand {
            env: Default::default(),
            program: python_for_tests(),
            args: vec![engines_dir
                .join("watermark-lama")
                .join("entrypoint.py")
                .into_os_string()],
        };
        let runtime = Arc::new(
            AppRuntime::new(
                dir.path().join("data"),
                engines_dir,
                Arc::new(ReadyGpu),
                Arc::new(StubUv),
                MediaTools::default(),
                Some(lama_cmd),
            )
            .unwrap(),
        );

        // 1) Mirror Tauri v2 async command dispatch via tauri::async_runtime::block_on:
        //    submit -> progress -> cancel_job -> verify cancelled + list_jobs via spawn_blocking.
        let cancel_rt = runtime.clone();
        tauri::async_runtime::block_on(async move {
            let (tx, mut rx) = mpsc::unbounded_channel();
            let submitted = cancel_rt
                .submit_job(
                    SubmitJobInput {
                        checkpoint_mode: Default::default(),
                        source_path: long_source,
                        output_directory: cancel_output_dir.clone(),
                        clip_range: None,
                        stages: Vec::new(),
                        hardware_tier: None,
                        mask_regions: vec![[0.5, 0.5, 0.3, 0.2]],
                        crop_padding: 16,
                        codec: NvencCodec::Hevc,
                        private_mode: false,
                        dry_run_inpaint: true,
                        subtitle: None,
                    },
                    move |event| {
                        let _ = tx.send(event);
                    },
                )
                .unwrap();

            let mut cancelled = false;
            let mut terminal = None;
            while let Some(event) = tokio::time::timeout(Duration::from_secs(60), rx.recv())
                .await
                .expect("timed out waiting for cancelled job events")
            {
                if !cancelled && event.state == "running" && event.completed > 0 {
                    assert!(cancel_rt.cancel_job(&submitted.id).unwrap());
                    cancelled = true;
                }
                if event.state != "running" {
                    terminal = Some(event);
                    break;
                }
            }
            assert!(cancelled, "job finished before cancel could be issued");
            let terminal = terminal.expect("missing terminal event");
            assert_eq!(terminal.state, "cancelled");
            assert!(terminal.outputs.is_empty());
            assert_eq!(fs::read_dir(&cancel_output_dir).unwrap().count(), 0);

            let list_rt = cancel_rt.clone();
            let listed = tokio::task::spawn_blocking(move || list_rt.list_jobs())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                listed
                    .iter()
                    .find(|job| job.id == submitted.id)
                    .unwrap()
                    .state,
                "cancelled"
            );
        });

        // 2) Direct call to AppRuntime::submit_job from this non-Tokio thread must also
        //    enter Tauri's runtime without panicking and run to completion.
        assert!(tokio::runtime::Handle::try_current().is_err());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let submitted = runtime
            .submit_job(
                SubmitJobInput {
                    checkpoint_mode: Default::default(),
                    source_path: short_source,
                    output_directory: output_dir,
                    clip_range: Some(ClipRangeInput {
                        start_ms: 0,
                        end_ms: 1000,
                    }),
                    stages: Vec::new(),
                    hardware_tier: None,
                    mask_regions: vec![[0.5, 0.5, 0.3, 0.2]],
                    crop_padding: 16,
                    codec: NvencCodec::Hevc,
                    private_mode: false,
                    dry_run_inpaint: true,
                    subtitle: None,
                },
                move |event| {
                    let _ = tx.send(event);
                },
            )
            .unwrap();

        let complete_rt = runtime.clone();
        tauri::async_runtime::block_on(async move {
            let mut terminal = None;
            while let Some(event) = tokio::time::timeout(Duration::from_secs(60), rx.recv())
                .await
                .expect("timed out waiting for completed job events")
            {
                if event.state != "running" {
                    terminal = Some(event);
                    break;
                }
            }
            let terminal = terminal.expect("missing completed terminal event");
            assert_eq!(terminal.state, "completed");
            assert_eq!(terminal.outputs.len(), 1);

            let list_rt = complete_rt.clone();
            let listed = tokio::task::spawn_blocking(move || list_rt.list_jobs())
                .await
                .unwrap()
                .unwrap();
            let summary = listed.iter().find(|job| job.id == submitted.id).unwrap();
            assert_eq!(summary.state, "completed");
            assert_eq!(summary.outputs.len(), 1);
        });
    }
}

#[test]
fn pending_and_failed_startup_reject_runtime_commands() {
    let gate = StartupGate::default();
    let commands = [
        "submit_job",
        "run_preview_sample",
        "install_engine",
        "schedule_power_action",
        "apply_portable_update",
    ];
    assert!(gate.allows("confirm_portable_health"));
    assert!(commands.iter().all(|name| !gate.allows(name)));
    gate.0.set(Err(portable::Error::Recovery)).unwrap();
    assert!(gate.allows("confirm_portable_health"));
    assert!(commands.iter().all(|name| !gate.allows(name)));
    let ready = StartupGate::default();
    ready.0.set(Ok(())).unwrap();
    assert!(commands.iter().all(|name| ready.allows(name)));
}
