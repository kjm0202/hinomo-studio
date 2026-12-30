use super::dto::{default_crop_padding, default_output_codec, parse_video_codec, state_label};
use super::{
    AppRuntime, ClipRangeInput, JobProgressEvent, JobSummary, RecoverablePrivateSession,
    SubmitJobInput, VideoStageInput,
};
use hinomo_core::domain::{ClipRange, PrivateMode, SourceMedia, Stage};
use hinomo_core::job::JobState;
use hinomo_runtime::pipeline::{
    attach_subtitle_pipeline, build_subtitle_only_job, build_video_pipeline_job_with_catalog,
    VideoPipelineJobSpec, MOSAIC_KUKKIRI_LTX_ENGINE_ID,
};
use hinomo_runtime::privacy::{RecoverySession, RecoveryStage};
use hinomo_runtime::scheduler::{FinalEncodeConfig, JobHandle, JobProgressUpdate, SubmitOptions};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct PrivateResume {
    session: RecoverySession,
    stage: RecoveryStage,
    stage_order: Vec<Stage>,
    same_as_source: bool,
}

#[derive(Clone)]
pub(super) struct ActiveJob {
    pub(super) summary: JobSummary,
    // Private recovery may redact the output directory. Never send it to the
    // WebView or SQLite, but allow opening the result during this session.
    pub(super) hidden_output_parent: Option<PathBuf>,
    cancel: Option<CancellationToken>,
    submit_order: u64,
}

impl AppRuntime {
    fn attach_job_runner<F>(
        &self,
        initial_summary: JobSummary,
        submit_order: u64,
        handle: JobHandle,
        mut progress_rx: mpsc::UnboundedReceiver<JobProgressUpdate>,
        on_event: F,
    ) -> Result<JobSummary, String>
    where
        F: Fn(JobProgressEvent) + Send + Sync + 'static,
    {
        let job_id = initial_summary.id.clone();
        let private_mode = initial_summary.private_mode;
        let hide_output_parent =
            private_mode && initial_summary.output_directory.as_os_str().is_empty();
        let stage_order = initial_summary.stage_order.clone();
        let run_generation = initial_summary.run_generation;
        let cancel_token = handle.cancel_token();
        {
            let mut guard = self
                .jobs
                .lock()
                .map_err(|_| "job registry lock poisoned".to_string())?;
            guard.insert(
                job_id.clone(),
                ActiveJob {
                    summary: initial_summary.clone(),
                    hidden_output_parent: None,
                    cancel: Some(cancel_token),
                    submit_order,
                },
            );
        }

        let jobs_ref = self.jobs.clone();
        let emitter = Arc::new(on_event);
        let emitter_progress = emitter.clone();
        let progress_job_id = job_id.clone();
        let progress_stage_order = stage_order.clone();
        let progress_handle = tokio::spawn(async move {
            while let Some(update) = progress_rx.recv().await {
                let completed_stages = if let Ok(mut guard) = jobs_ref.lock() {
                    if let Some(entry) = guard.get_mut(&progress_job_id) {
                        if entry.summary.run_generation == run_generation {
                            entry.summary.phase = update.phase.clone();
                            entry.summary.completed = update.completed;
                            entry.summary.total = update.total;
                            entry.summary.message = update.message.clone();
                            // Only scheduler checkpoints count. Engine and speech progress
                            // have their own units and may arrive between video stages.
                            let count = match update.phase.as_str() {
                                "checkpoint_saved" | "checkpoint_reused" => {
                                    update.completed as usize
                                }
                                "final_encode" => progress_stage_order.len(),
                                _ => 0,
                            };
                            let done = &mut entry.summary.completed_stages;
                            if let Some(stages) = progress_stage_order.get(done.len()..count) {
                                done.extend_from_slice(stages);
                            }
                        }
                        entry.summary.completed_stages.clone()
                    } else {
                        Vec::new()
                    }
                } else {
                    Vec::new()
                };
                emitter_progress(JobProgressEvent {
                    job_id: update.job_id,
                    stage_id: update.stage_id,
                    state: "running".into(),
                    phase: update.phase,
                    completed: update.completed,
                    total: update.total,
                    message: update.message,
                    outputs: Vec::new(),
                    untranslated_count: 0,
                    failure: None,
                    private_mode,
                    stage_order: progress_stage_order.clone(),
                    completed_stages,
                    resumable: false,
                    run_generation,
                });
            }
        });

        let jobs_finish = self.jobs.clone();
        let sqlite_finish = self.sqlite.clone();
        let finish_job_id = job_id.clone();
        let finish_stage_order = stage_order;
        tokio::spawn(async move {
            let outcome = handle.wait().await;
            let _ = progress_handle.await;

            let (completed_stages, resumable) = if private_mode {
                (Vec::new(), false)
            } else {
                let lookup_id = finish_job_id.clone();
                let sqlite = sqlite_finish.clone();
                tokio::task::spawn_blocking(move || {
                    sqlite.list_jobs().ok().and_then(|jobs| {
                        jobs.into_iter()
                            .find(|job| job.id == lookup_id)
                            .map(|job| (job.completed_stages, job.resumable))
                    })
                })
                .await
                .ok()
                .flatten()
                .unwrap_or_else(|| (Vec::new(), false))
            };

            let event = match outcome {
                Ok(mut result) => {
                    let mut hidden_output_parent = None;
                    if hide_output_parent {
                        hidden_output_parent = result
                            .outputs
                            .first()
                            .and_then(|output| output.path.parent().map(PathBuf::from));
                        for output in &mut result.outputs {
                            output.path =
                                PathBuf::from(output.path.file_name().unwrap_or_default());
                        }
                    }
                    let state = state_label(result.state).to_string();
                    let final_completed_stages = if result.state == JobState::Completed {
                        finish_stage_order.clone()
                    } else {
                        completed_stages
                    };
                    let event = JobProgressEvent {
                        job_id: finish_job_id.clone(),
                        stage_id: state.clone(),
                        state: state.clone(),
                        phase: state.clone(),
                        completed: 1,
                        total: 1,
                        message: None,
                        outputs: result.outputs.clone(),
                        untranslated_count: result.untranslated_count,
                        failure: result.failure.clone(),
                        private_mode,
                        stage_order: finish_stage_order.clone(),
                        completed_stages: final_completed_stages.clone(),
                        resumable,
                        run_generation,
                    };
                    if let Ok(mut guard) = jobs_finish.lock() {
                        if let Some(entry) = guard.get_mut(&finish_job_id) {
                            if entry.summary.run_generation == run_generation {
                                entry.summary.state = state;
                                entry.summary.phase = event.phase.clone();
                                entry.summary.completed = 1;
                                entry.summary.total = 1;
                                entry.summary.outputs = result.outputs;
                                entry.hidden_output_parent = hidden_output_parent;
                                entry.summary.untranslated_count = result.untranslated_count;
                                entry.summary.failure = result.failure;
                                entry.summary.completed_stages = final_completed_stages;
                                entry.summary.resumable = resumable;
                                entry.cancel = None;
                            }
                        }
                    }
                    event
                }
                Err(error) => {
                    let message = if private_mode {
                        "Job failed in Private Mode".to_string()
                    } else {
                        error.to_string()
                    };
                    let event = JobProgressEvent {
                        job_id: finish_job_id.clone(),
                        stage_id: "failed".into(),
                        state: "failed".into(),
                        phase: "failed".into(),
                        completed: 0,
                        total: 1,
                        message: None,
                        outputs: Vec::new(),
                        untranslated_count: 0,
                        failure: Some(message.clone()),
                        private_mode,
                        stage_order: finish_stage_order.clone(),
                        completed_stages: completed_stages.clone(),
                        resumable,
                        run_generation,
                    };
                    if let Ok(mut guard) = jobs_finish.lock() {
                        if let Some(entry) = guard.get_mut(&finish_job_id) {
                            if entry.summary.run_generation == run_generation {
                                entry.summary.state = "failed".into();
                                entry.summary.phase = "failed".into();
                                entry.summary.failure = Some(message);
                                entry.summary.completed_stages = completed_stages;
                                entry.summary.resumable = resumable;
                                entry.cancel = None;
                            }
                        }
                    }
                    event
                }
            };
            emitter(event);
        });

        Ok(initial_summary)
    }

    pub fn list_recoverable_private_sessions(
        &self,
    ) -> Result<Vec<RecoverablePrivateSession>, String> {
        let sessions = self
            .scheduler
            .private_workspaces()
            .recoverable_sessions()
            .map_err(|_| "Private session scan failed")?;
        Ok(sessions.into_iter().map(Into::into).collect())
    }

    pub(super) fn acquire_recovery(&self, id: &str) -> Result<Option<RecoverySession>, String> {
        self.scheduler
            .private_workspaces()
            .recovery_session(id)
            .map_err(|_| "Invalid or busy private session".into())
    }

    pub fn discard_private_recovery_session(&self, session_id: &str) -> Result<bool, String> {
        let Some(session) = self.acquire_recovery(session_id)? else {
            return Ok(false);
        };
        session
            .discard()
            .map_err(|_| "Private session cleanup failed")?;
        Ok(true)
    }

    pub fn resume_private_recovery_session<F>(
        &self,
        session_id: &str,
        output_directory: Option<String>,
        same_as_source: Option<bool>,
        on_event: F,
    ) -> Result<JobSummary, String>
    where
        F: Fn(JobProgressEvent) + Send + Sync + 'static,
    {
        if self.apple_mps() {
            return Err("LTX session recovery is unavailable on Apple Silicon".into());
        }
        let session = self
            .acquire_recovery(session_id)?
            .ok_or("Private session not found")?;
        let checkpoint = session
            .inspect()
            .map_err(|_| "Cannot inspect private session")?
            .checkpoint
            .ok_or("No resumable kukkiri checkpoint")?;
        if let Some(reason) = checkpoint.blocked {
            return Err(reason.into());
        }
        let same_as_source = same_as_source.unwrap_or(false);
        let output_directory = if same_as_source {
            checkpoint
                .source
                .parent()
                .ok_or("Missing original folder")?
                .to_path_buf()
        } else {
            output_directory
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| self.data_dir.join("outputs"))
        };
        let input = SubmitJobInput {
            source_path: checkpoint.source,
            output_directory,
            stages: vec![VideoStageInput::MosaicRestoration {
                engine_id: MOSAIC_KUKKIRI_LTX_ENGINE_ID.into(),
                model: Some("kiyo-ltx-v1.2".into()),
                sensitivity: Some(checkpoint.sensitivity),
                staged_mode: None,
                staged_passes: None,
                min_free_vram_mb: None,
                skip_check: true,
                allow_download: false,
                dry_run_restore: false,
            }],
            private_mode: true,
            clip_range: checkpoint.clip_range.map(|range| ClipRangeInput {
                start_ms: range.start_ms(),
                end_ms: range.end_ms(),
            }),
            hardware_tier: None,
            mask_regions: Vec::new(),
            crop_padding: default_crop_padding(),
            checkpoint_mode: Default::default(),
            codec: checkpoint.contract.final_codec,
            dry_run_inpaint: false,
            subtitle: None,
        };
        self.submit_inner(
            input,
            Some(PrivateResume {
                session,
                stage: checkpoint.stage,
                stage_order: checkpoint.contract.stage_order,
                same_as_source,
            }),
            on_event,
        )
        .map_err(|_| {
            "Private recovery could not start. Check the kukkiri LTX installation and job queue."
                .into()
        })
    }

    pub fn submit_job<F>(&self, input: SubmitJobInput, on_event: F) -> Result<JobSummary, String>
    where
        F: Fn(JobProgressEvent) + Send + Sync + 'static,
    {
        self.submit_inner(input, None, on_event)
    }

    fn submit_inner<F>(
        &self,
        input: SubmitJobInput,
        recovery: Option<PrivateResume>,
        on_event: F,
    ) -> Result<JobSummary, String>
    where
        F: Fn(JobProgressEvent) + Send + Sync + 'static,
    {
        let subtitle_only =
            input.stages.is_empty() && input.subtitle.is_some() && input.mask_regions.is_empty();
        if self.apple_mps() && subtitle_only {
            if input.subtitle.as_ref().is_some_and(|sub| sub.soft_mux) {
                return Err("Embedding subtitles on Apple Silicon requires a video stage".into());
            }
            self.gpu_monitor
                .unified_memory_ready()
                .map_err(|err| err.to_string())?;
        } else {
            let needs_h264 = self.validate_video_stages(&input.stages)?;
            if self.apple_mps()
                && input.checkpoint_mode != hinomo_core::domain::CheckpointMode::LosslessFfv1
            {
                return Err("Apple Silicon requires FFV1 checkpoints".into());
            }
            self.validate_video_tools(Some(input.codec), needs_h264)?;
        }
        let job_id = format!("job-{}", Uuid::new_v4());
        let source_media =
            SourceMedia::new(&input.source_path).map_err(|error| error.to_string())?;
        let clip_range = input
            .clip_range
            .as_ref()
            .map(|range| ClipRange::new(range.start_ms, range.end_ms))
            .transpose()
            .map_err(|error| error.to_string())?;
        let (request, stage_order_vec, has_video) = if let Some(PrivateResume {
            stage: RecoveryStage::Restored(_),
            stage_order,
            ..
        }) = &recovery
        {
            (None, stage_order.clone(), true)
        } else if subtitle_only {
            let sub_input = input.subtitle.as_ref().expect("checked is_some");
            let sub_spec = self.build_subtitle_job_spec(&job_id, input.private_mode, sub_input)?;
            let req = build_subtitle_only_job(
                job_id.clone(),
                source_media,
                clip_range,
                input.output_directory.clone(),
                PrivateMode(input.private_mode),
                0,
                sub_spec,
            )
            .map_err(|error| error.to_string())?;
            (Some(req), Vec::new(), false)
        } else {
            let (stage_order, stages) = self.build_stage_specs(&input)?;
            let stage_order_vec = stage_order.stages().to_vec();
            let mut req = build_video_pipeline_job_with_catalog(
                VideoPipelineJobSpec {
                    job_id: job_id.clone(),
                    source_media,
                    clip_range,
                    stage_order,
                    stages,
                    output_directory: input.output_directory.clone(),
                    private_mode: PrivateMode(input.private_mode),
                    hardware_tier: input.hardware_tier,
                    priority: 0,
                },
                &self.catalog,
            )
            .map_err(|error| error.to_string())?;
            req.set_checkpoint_mode(input.checkpoint_mode);
            if let Some(sub_input) = input.subtitle.as_ref() {
                let sub_spec =
                    self.build_subtitle_job_spec(&job_id, input.private_mode, sub_input)?;
                req = attach_subtitle_pipeline(req, sub_spec).map_err(|error| error.to_string())?;
            }
            (Some(req), stage_order_vec, true)
        };

        let tauri_handle;
        let _rt_guard = match tokio::runtime::Handle::try_current() {
            Ok(_) => None,
            Err(_) => {
                tauri_handle = tauri::async_runtime::handle();
                Some(tauri_handle.inner().enter())
            }
        };

        let (progress_tx, progress_rx) = mpsc::unbounded_channel::<JobProgressUpdate>();
        let _power_guard = self.reserve_job_start()?;
        let options = SubmitOptions {
            final_encode: has_video.then(|| FinalEncodeConfig {
                codec: input.codec,
                media_tools: self.current_media_tools(),
            }),
            progress: Some(progress_tx),
        };
        let hide_output_parent = recovery.as_ref().is_some_and(|r| r.same_as_source);
        let handle = match (request, recovery) {
            (
                None,
                Some(PrivateResume {
                    session,
                    stage: RecoveryStage::Restored(_),
                    ..
                }),
            ) => self
                .scheduler
                .submit_restored(job_id.clone(), &input.output_directory, session, options)
                .map_err(|_| "Private final encoding unavailable")?,
            (
                Some(mut request),
                Some(PrivateResume {
                    session,
                    stage: RecoveryStage::Parts(dir),
                    ..
                }),
            ) => {
                request.stages[0]
                    .params
                    .insert("resume_job_dir".into(), serde_json::json!(dir));
                self.scheduler
                    .submit_recovery(request, options, session)
                    .map_err(|_| "Private recovery unavailable")?
            }
            (Some(request), None) => self.scheduler.submit_with_options(request, options),
            _ => return Err("Invalid recovery stage".into()),
        };

        let initial_summary = JobSummary {
            id: job_id,
            source_media: if input.private_mode {
                "[private]".into()
            } else {
                input.source_path.to_string_lossy().into_owned()
            },
            output_directory: if hide_output_parent {
                PathBuf::new()
            } else {
                input.output_directory
            },
            state: "running".into(),
            phase: "queued".into(),
            completed: 0,
            total: 1,
            message: None,
            outputs: Vec::new(),
            untranslated_count: 0,
            private_mode: input.private_mode,
            codec: has_video.then_some(input.codec),
            failure: None,
            stage_order: stage_order_vec,
            completed_stages: Vec::new(),
            resumable: false,
            run_generation: 1,
        };

        let submit_order = self.next_job_order.fetch_add(1, Ordering::Relaxed);
        self.attach_job_runner(initial_summary, submit_order, handle, progress_rx, on_event)
    }

    fn rollback_resume_reservation(
        &self,
        job_id: &str,
        reserved_generation: u64,
        previous: Option<ActiveJob>,
    ) {
        if let Ok(mut guard) = self.jobs.lock() {
            if guard
                .get(job_id)
                .is_some_and(|entry| entry.summary.run_generation == reserved_generation)
            {
                match previous {
                    Some(prev) => {
                        guard.insert(job_id.to_owned(), prev);
                    }
                    None => {
                        guard.remove(job_id);
                    }
                }
            }
        }
    }

    pub fn resume_job<F>(&self, job_id: &str, on_event: F) -> Result<JobSummary, String>
    where
        F: Fn(JobProgressEvent) + Send + Sync + 'static,
    {
        let _power_guard = self.reserve_job_start()?;
        let submit_order = self.next_job_order.fetch_add(1, Ordering::Relaxed);
        // Atomically reserve the job slot and bump run_generation under the jobs mutex
        // so concurrent double-resume calls cannot race past the "running" guard.
        let (previous_entry, next_generation, previous_codec) = {
            let mut guard = self
                .jobs
                .lock()
                .map_err(|_| "job registry lock poisoned".to_string())?;
            let existing = guard.get(job_id).cloned();
            if let Some(entry) = &existing {
                if entry.summary.state == "running" {
                    return Err("Job is already running".into());
                }
                if entry.summary.private_mode {
                    return Err("Private Mode Jobs cannot be resumed".into());
                }
            }
            let prev_gen = existing
                .as_ref()
                .map_or(0, |entry| entry.summary.run_generation);
            let next_gen = prev_gen.saturating_add(1).max(1);
            let prev_codec = existing.as_ref().and_then(|entry| entry.summary.codec);
            let placeholder_summary = match &existing {
                Some(entry) => {
                    let mut summary = entry.summary.clone();
                    summary.state = "running".into();
                    summary.phase = "resuming".into();
                    summary.completed_stages.clear();
                    summary.completed = 0;
                    summary.total = 1;
                    summary.message = Some("resuming from saved checkpoint".into());
                    summary.failure = None;
                    summary.resumable = false;
                    summary.run_generation = next_gen;
                    summary
                }
                None => JobSummary {
                    id: job_id.to_owned(),
                    source_media: String::new(),
                    output_directory: PathBuf::new(),
                    state: "running".into(),
                    phase: "resuming".into(),
                    completed: 0,
                    total: 1,
                    message: Some("resuming from saved checkpoint".into()),
                    outputs: Vec::new(),
                    untranslated_count: 0,
                    private_mode: false,
                    codec: prev_codec,
                    failure: None,
                    stage_order: Vec::new(),
                    completed_stages: Vec::new(),
                    resumable: false,
                    run_generation: next_gen,
                },
            };
            guard.insert(
                job_id.to_owned(),
                ActiveJob {
                    summary: placeholder_summary,
                    hidden_output_parent: None,
                    cancel: None,
                    submit_order,
                },
            );
            (existing, next_gen, prev_codec)
        };

        let stored = match self
            .sqlite
            .list_jobs()
            .map_err(|error| error.to_string())
            .and_then(|jobs| {
                jobs.into_iter()
                    .find(|job| job.id == job_id)
                    .ok_or_else(|| "Job is not persisted or cannot be resumed".to_string())
            }) {
            Ok(stored) => stored,
            Err(error) => {
                self.rollback_resume_reservation(job_id, next_generation, previous_entry);
                return Err(error);
            }
        };
        if !stored.resumable {
            self.rollback_resume_reservation(job_id, next_generation, previous_entry);
            return Err(format!(
                "Job {} in state '{}' is not resumable",
                stored.id, stored.state
            ));
        }

        let codec = previous_codec
            .or_else(|| parse_video_codec(stored.final_codec.as_deref()))
            .unwrap_or_else(default_output_codec);
        // The scheduler checks kiyo-v4's temporary H.264 pass only if the
        // verified checkpoints leave that specific engine to run again.
        if let Err(error) = self.validate_video_tools(Some(codec), false) {
            self.rollback_resume_reservation(job_id, next_generation, previous_entry);
            return Err(error);
        }
        let tauri_handle;
        let _rt_guard = match tokio::runtime::Handle::try_current() {
            Ok(_) => None,
            Err(_) => {
                tauri_handle = tauri::async_runtime::handle();
                Some(tauri_handle.inner().enter())
            }
        };

        let (progress_tx, progress_rx) = mpsc::unbounded_channel::<JobProgressUpdate>();
        let handle = match self.scheduler.resume_with_installer(
            job_id,
            SubmitOptions {
                final_encode: Some(FinalEncodeConfig {
                    codec,
                    media_tools: self.current_media_tools(),
                }),
                progress: Some(progress_tx),
            },
            &self.engine_env(),
            Some(self.installer.clone()),
        ) {
            Ok(handle) => handle,
            Err(error) => {
                self.rollback_resume_reservation(job_id, next_generation, previous_entry);
                return Err(error.to_string());
            }
        };

        let initial_summary = JobSummary {
            id: stored.id,
            source_media: stored.source_media.to_string_lossy().into_owned(),
            output_directory: stored.output_directory,
            state: "running".into(),
            phase: "resuming".into(),
            completed: 0,
            total: 1,
            message: Some("resuming from saved checkpoint".into()),
            outputs: Vec::new(),
            untranslated_count: 0,
            private_mode: false,
            codec: Some(codec),
            failure: None,
            stage_order: stored.stage_order,
            // The persisted list records files on disk. Only count stages once the
            // scheduler validates each artifact for this run.
            completed_stages: Vec::new(),
            resumable: false,
            run_generation: next_generation,
        };

        self.attach_job_runner(initial_summary, submit_order, handle, progress_rx, on_event)
    }

    pub fn cancel_job(&self, job_id: &str) -> Result<bool, String> {
        let guard = self
            .jobs
            .lock()
            .map_err(|_| "job registry lock poisoned".to_string())?;
        if let Some(entry) = guard.get(job_id) {
            if let Some(token) = &entry.cancel {
                token.cancel();
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn list_jobs(&self) -> Result<Vec<JobSummary>, String> {
        let stored_jobs = self.sqlite.list_jobs().map_err(|error| error.to_string())?;
        let stored_index: HashMap<&str, usize> = stored_jobs
            .iter()
            .enumerate()
            .map(|(idx, job)| (job.id.as_str(), idx))
            .collect();

        let mut active_entries: Vec<(u64, JobSummary)> = {
            let guard = self
                .jobs
                .lock()
                .map_err(|_| "job registry lock poisoned".to_string())?;
            guard
                .values()
                .map(|entry| (entry.submit_order, entry.summary.clone()))
                .collect()
        };
        active_entries.sort_by_key(|(order, _)| Reverse(*order));

        let mut combined = Vec::with_capacity(active_entries.len() + stored_jobs.len());
        let mut seen = HashSet::new();
        for (_, mut summary) in active_entries {
            seen.insert(summary.id.clone());
            if summary.state != "running" {
                if let Some(&idx) = stored_index.get(summary.id.as_str()) {
                    let stored = &stored_jobs[idx];
                    summary.completed_stages = stored.completed_stages.clone();
                    summary.resumable = stored.resumable;
                    summary.untranslated_count = stored.untranslated_count;
                    if summary.codec.is_none() {
                        summary.codec = parse_video_codec(stored.final_codec.as_deref());
                    }
                }
            }
            combined.push(summary);
        }
        // Preserve SQLite's ORDER BY rowid DESC deterministic newest-first order.
        for stored in stored_jobs {
            if seen.insert(stored.id.clone()) {
                let codec = parse_video_codec(stored.final_codec.as_deref());
                combined.push(JobSummary {
                    id: stored.id,
                    source_media: stored.source_media.to_string_lossy().into_owned(),
                    output_directory: stored.output_directory,
                    state: stored.state.clone(),
                    phase: stored.state,
                    completed: 1,
                    total: 1,
                    message: None,
                    outputs: stored.outputs,
                    untranslated_count: stored.untranslated_count,
                    private_mode: stored.private_mode,
                    codec,
                    failure: None,
                    stage_order: stored.stage_order,
                    completed_stages: stored.completed_stages,
                    resumable: stored.resumable,
                    run_generation: 0,
                });
            }
        }
        Ok(combined)
    }

    pub fn sqlite_job_count(&self) -> Result<usize, String> {
        self.sqlite.job_count().map_err(|error| error.to_string())
    }
}
