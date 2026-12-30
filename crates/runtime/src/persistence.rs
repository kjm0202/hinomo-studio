use crate::{
    pipeline::canonical_stage_id,
    scheduler::{normalize_job_path, workspace_roots_overlap},
    supervisor::{is_link, ArtifactValidation, ValidatedArtifact},
    translate::TranslationEndpoint,
};
use hinomo_core::{
    domain::{Job, MaskPreset, OutputArtifact, Stage, TermDictionary, TranslationLocation},
    job::JobState,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use std::{
    collections::HashMap,
    ffi::OsString,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::Mutex,
};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("SQLite operation failed")]
    Sql(#[from] rusqlite::Error),
    #[error("stored data serialization failed")]
    Json(#[from] serde_json::Error),
    #[error("workspace I/O failed")]
    Io(#[from] std::io::Error),
    #[error("invalid Job or Checkpoint state")]
    Invalid,
    #[error(
        "Source Media content changed or the stored fingerprint is unavailable; resume refused"
    )]
    SourceChanged,
}

fn source_fingerprint(path: &Path) -> Result<String, StoreError> {
    let mut file = File::open(path)?;
    let before = file.metadata()?;
    if !before.is_file() {
        return Err(StoreError::Invalid);
    }
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buffer = [0u8; 128 * 1024];
    let mut size = 0u64;
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
        size = size.checked_add(count as u64).ok_or(StoreError::Invalid)?;
    }
    let after = file.metadata()?;
    if size != before.len()
        || size != after.len()
        || before.modified().ok() != after.modified().ok()
    {
        return Err(StoreError::SourceChanged);
    }
    let hash: String = digest
        .finish()
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok(format!("{size}:{hash}"))
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoredTranslationProfile {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub model: String,
    pub is_local: bool,
    pub credential_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCheckpoint {
    pub stage_id: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct StoredStagePlan {
    pub stage: Stage,
    pub stage_id: String,
    pub engine_id: String,
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub artifact_name: PathBuf,
    pub params: serde_json::Map<String, serde_json::Value>,
    pub validation: ArtifactValidation,
    pub backoff: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_tile_size: Option<u32>,
    pub required_vram_mb: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct StoredResumableJob {
    pub job: Job,
    pub stages: Vec<StoredStagePlan>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct StoredJobSummary {
    pub id: String,
    pub source_media: PathBuf,
    pub output_directory: PathBuf,
    pub state: String,
    pub outputs: Vec<OutputArtifact>,
    pub untranslated_count: usize,
    pub private_mode: bool,
    pub stage_order: Vec<Stage>,
    pub completed_stages: Vec<Stage>,
    pub resumable: bool,
    pub final_codec: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct RecoveryReport {
    pub interrupted_jobs: Vec<String>,
    pub invalid_checkpoints: usize,
    pub orphan_artifacts: Vec<PathBuf>,
    pub cleanup_pending_jobs: Vec<String>,
}

fn state_name(state: JobState) -> &'static str {
    match state {
        JobState::Queued => "queued",
        JobState::Running => "running",
        JobState::Completed => "completed",
        JobState::Failed => "failed",
        JobState::Cancelled => "cancelled",
    }
}

mod intermediates;
pub use intermediates::{CheckpointFile, JobStorage};

fn check_workspace_conflicts(
    tx: &Transaction<'_>,
    job_id: &str,
    path: &Path,
) -> Result<(), StoreError> {
    let mut query = tx.prepare("SELECT workspace FROM jobs WHERE id<>?1 AND (state IN ('running','queued','failed','interrupted') OR cleanup_pending=1)")?;
    let others = query.query_map([job_id], |row| row.get::<_, String>(0))?;
    for other in others {
        let other = PathBuf::from(other?);
        let other = other.canonicalize().unwrap_or(other);
        if workspace_roots_overlap(path, &other) {
            return Err(StoreError::Invalid);
        }
    }
    let mut query = tx.prepare("SELECT spec,outputs FROM jobs")?;
    let jobs = query.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for job in jobs {
        let (spec, outputs) = job?;
        let job: Job = serde_json::from_str(&spec).map_err(|_| StoreError::Invalid)?;
        let outputs: Vec<OutputArtifact> =
            serde_json::from_str(&outputs).map_err(|_| StoreError::Invalid)?;
        let protected_paths = [job.source_media.path(), job.output_directory.as_path()]
            .into_iter()
            .chain(outputs.iter().map(|output| output.path.as_path()));
        for protected in protected_paths {
            if workspace_roots_overlap(path, &normalize_job_path(protected)?) {
                return Err(StoreError::Invalid);
            }
        }
    }
    Ok(())
}

fn cleanup_workspace(
    tx: &Transaction<'_>,
    job_id: &str,
    workspace: &Path,
    work_root: &Path,
) -> Result<(), StoreError> {
    let name = workspace.file_name().ok_or(StoreError::Invalid)?;
    if Uuid::parse_str(&name.to_string_lossy()).is_err()
        || workspace
            .parent()
            .ok_or(StoreError::Invalid)?
            .canonicalize()?
            != work_root
    {
        return Err(StoreError::Invalid);
    }
    let path = work_root.join(name);
    match fs::symlink_metadata(&path) {
        Ok(metadata) => {
            if !metadata.is_dir() || is_link(&metadata) {
                return Err(StoreError::Invalid);
            }
            let path = path.canonicalize()?;
            if path.parent() != Some(work_root) {
                return Err(StoreError::Invalid);
            }
            check_workspace_conflicts(tx, job_id, &path)?;
            fs::remove_dir_all(&path)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    tx.execute("UPDATE jobs SET cleanup_pending=0 WHERE id=?1 AND state IN ('completed','cancelled') AND cleanup_pending=1", [job_id])?;
    Ok(())
}

pub struct SqliteStore {
    db: Mutex<Connection>,
}

impl SqliteStore {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let mut db = Connection::open(path)?;
        db.execute_batch("PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS jobs (id TEXT PRIMARY KEY, spec TEXT NOT NULL, plan TEXT NOT NULL DEFAULT '', source_fingerprint TEXT NOT NULL DEFAULT '', workspace TEXT NOT NULL, state TEXT NOT NULL, outputs TEXT NOT NULL DEFAULT '[]', untranslated INTEGER NOT NULL DEFAULT 0, cleanup_pending INTEGER NOT NULL DEFAULT 0, final_codec TEXT NOT NULL DEFAULT '', has_subtitle_pipeline INTEGER NOT NULL DEFAULT 0, history_removed INTEGER NOT NULL DEFAULT 0);
            CREATE TABLE IF NOT EXISTS checkpoints (job_id TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE, stage_id TEXT NOT NULL, path TEXT NOT NULL, PRIMARY KEY(job_id,stage_id));
            CREATE TABLE IF NOT EXISTS checkpoint_policy (id INTEGER PRIMARY KEY CHECK(id=1), days INTEGER NOT NULL CHECK(days IN (0,7,30)));
            CREATE TABLE IF NOT EXISTS mask_presets (name TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS term_dictionaries (name TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS translation_profiles (id TEXT PRIMARY KEY, name TEXT NOT NULL, base_url TEXT NOT NULL, model TEXT NOT NULL, is_local INTEGER NOT NULL DEFAULT 0, credential_id TEXT);")?;
        let has_plan: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('jobs') WHERE name='plan')",
            [],
            |row| row.get(0),
        )?;
        if !has_plan {
            db.execute(
                "ALTER TABLE jobs ADD COLUMN plan TEXT NOT NULL DEFAULT ''",
                [],
            )?;
        }
        let has_fingerprint: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('jobs') WHERE name='source_fingerprint')", [], |row| row.get(0))?;
        if !has_fingerprint {
            db.execute(
                "ALTER TABLE jobs ADD COLUMN source_fingerprint TEXT NOT NULL DEFAULT ''",
                [],
            )?;
        }
        let has_cleanup_pending: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('jobs') WHERE name='cleanup_pending')",
            [],
            |row| row.get(0),
        )?;
        if !has_cleanup_pending {
            let tx = db.transaction()?;
            tx.execute(
                "ALTER TABLE jobs ADD COLUMN cleanup_pending INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
            tx.execute(
                "UPDATE jobs SET cleanup_pending=1 WHERE state IN ('completed','cancelled')",
                [],
            )?;
            tx.commit()?;
        }
        let has_final_codec: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('jobs') WHERE name='final_codec')",
            [],
            |row| row.get(0),
        )?;
        if !has_final_codec {
            db.execute(
                "ALTER TABLE jobs ADD COLUMN final_codec TEXT NOT NULL DEFAULT ''",
                [],
            )?;
        }
        let has_subtitle_pipeline_col: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('jobs') WHERE name='has_subtitle_pipeline')",
            [],
            |row| row.get(0),
        )?;
        if !has_subtitle_pipeline_col {
            db.execute(
                "ALTER TABLE jobs ADD COLUMN has_subtitle_pipeline INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        let has_history_flag: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('jobs') WHERE name='history_removed')",
            [],
            |row| row.get(0),
        )?;
        if !has_history_flag {
            db.execute(
                "ALTER TABLE jobs ADD COLUMN history_removed INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        Ok(Self { db: Mutex::new(db) })
    }

    pub fn begin(&self, job: &Job, new_workspace: &Path) -> Result<PathBuf, StoreError> {
        self.begin_with_plan(job, new_workspace, "")
    }

    pub fn begin_with_plan(
        &self,
        job: &Job,
        new_workspace: &Path,
        plan: &str,
    ) -> Result<PathBuf, StoreError> {
        self.begin_with_plan_and_codec(job, new_workspace, plan, None)
    }

    pub fn begin_with_plan_and_codec(
        &self,
        job: &Job,
        new_workspace: &Path,
        plan: &str,
        final_codec: Option<&str>,
    ) -> Result<PathBuf, StoreError> {
        self.begin_with_plan_codec_and_subtitle(job, new_workspace, plan, final_codec, false)
    }

    pub fn begin_with_plan_codec_and_subtitle(
        &self,
        job: &Job,
        new_workspace: &Path,
        plan: &str,
        final_codec: Option<&str>,
        has_subtitle_pipeline: bool,
    ) -> Result<PathBuf, StoreError> {
        if job.private_mode.0 {
            return Err(StoreError::Invalid);
        }
        let spec = serde_json::to_string(job)?;
        let fingerprint = source_fingerprint(job.source_media.path())?;
        let mut db = self.db.lock().map_err(|_| StoreError::Invalid)?;
        let tx = db.transaction()?;
        let previous: Option<(String, String, String, String, String, bool)> = tx
            .query_row(
                "SELECT spec,workspace,state,plan,source_fingerprint,has_subtitle_pipeline FROM jobs WHERE id=?1",
                [&job.id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get::<_, bool>(5)?,
                    ))
                },
            )
            .optional()?;
        if let Some((
            previous_spec,
            workspace,
            state,
            previous_plan,
            previous_fingerprint,
            previous_has_subtitle,
        )) = previous
        {
            if previous_spec != spec
                || previous_plan != plan
                || previous_has_subtitle
                || previous_has_subtitle != has_subtitle_pipeline
                || !matches!(state.as_str(), "failed" | "interrupted")
            {
                return Err(StoreError::Invalid);
            }
            if previous_fingerprint != fingerprint {
                return Err(StoreError::SourceChanged);
            }
            let path = PathBuf::from(workspace);
            if !path.is_dir() {
                return Err(StoreError::Invalid);
            }
            let root = new_workspace
                .parent()
                .ok_or(StoreError::Invalid)?
                .canonicalize()?;
            if is_link(&fs::symlink_metadata(&path)?)
                || !path.canonicalize()?.starts_with(&root)
                || path.canonicalize()? == root
            {
                return Err(StoreError::Invalid);
            }
            tx.execute("UPDATE jobs SET state='running' WHERE id=?1", [&job.id])?;
            tx.commit()?;
            return Ok(path);
        }
        let codec_value = final_codec.unwrap_or("");
        tx.execute(
            "INSERT INTO jobs(id,spec,workspace,plan,source_fingerprint,state,final_codec,has_subtitle_pipeline) VALUES(?1,?2,?3,?4,?5,'running',?6,?7)",
            params![
                job.id,
                spec,
                new_workspace.to_string_lossy(),
                plan,
                fingerprint,
                codec_value,
                has_subtitle_pipeline,
            ],
        )?;
        tx.commit()?;
        Ok(new_workspace.to_path_buf())
    }

    pub fn verify_source(&self, job: &Job) -> Result<(), StoreError> {
        let current = source_fingerprint(job.source_media.path())?;
        let expected: String = self.db.lock().map_err(|_| StoreError::Invalid)?.query_row(
            "SELECT source_fingerprint FROM jobs WHERE id=?1 AND state='running'",
            [&job.id],
            |row| row.get(0),
        )?;
        if current != expected {
            return Err(StoreError::SourceChanged);
        }
        Ok(())
    }

    pub fn commit_checkpoint(
        &self,
        job_id: &str,
        stage_id: &str,
        artifact: &ValidatedArtifact,
    ) -> Result<(), StoreError> {
        let mut db = self.db.lock().map_err(|_| StoreError::Invalid)?;
        let transaction = db.transaction()?;
        let workspace: String = transaction.query_row(
            "SELECT workspace FROM jobs WHERE id=?1 AND state='running'",
            [job_id],
            |row| row.get(0),
        )?;
        let artifact = ValidatedArtifact::from_existing(Path::new(&workspace), artifact.path())?;
        transaction.execute(
            "INSERT OR REPLACE INTO checkpoints(job_id,stage_id,path) VALUES(?1,?2,?3)",
            params![job_id, stage_id, artifact.path().to_string_lossy()],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub fn checkpoints(&self, job_id: &str) -> Result<Vec<StoredCheckpoint>, StoreError> {
        let db = self.db.lock().map_err(|_| StoreError::Invalid)?;
        let mut query =
            db.prepare("SELECT stage_id,path FROM checkpoints WHERE job_id=?1 ORDER BY rowid")?;
        let checkpoints = query
            .query_map([job_id], |row| {
                Ok(StoredCheckpoint {
                    stage_id: row.get(0)?,
                    path: PathBuf::from(row.get::<_, String>(1)?),
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(checkpoints)
    }

    pub fn finish(
        &self,
        job_id: &str,
        state: JobState,
        outputs: &[OutputArtifact],
        untranslated: usize,
    ) -> Result<(), StoreError> {
        if !matches!(
            state,
            JobState::Completed | JobState::Failed | JobState::Cancelled
        ) {
            return Err(StoreError::Invalid);
        }
        let mut db = self.db.lock().map_err(|_| StoreError::Invalid)?;
        let tx = db.transaction()?;
        let cleanup_pending = matches!(state, JobState::Completed | JobState::Cancelled);
        if tx.execute(
            "UPDATE jobs SET state=?1,outputs=?2,untranslated=?3,cleanup_pending=?4 WHERE id=?5 AND state='running'",
            params![
                state_name(state),
                serde_json::to_string(outputs)?,
                untranslated,
                cleanup_pending,
                job_id
            ],
        )? != 1
        {
            return Err(StoreError::Invalid);
        }
        if cleanup_pending {
            tx.execute("DELETE FROM checkpoints WHERE job_id=?1", [job_id])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn cleanup_finished_workspace(
        &self,
        job_id: &str,
        work_root: &Path,
    ) -> Result<(), StoreError> {
        if work_root.canonicalize()? != work_root {
            return Err(StoreError::Invalid);
        }
        let mut db = self.db.lock().map_err(|_| StoreError::Invalid)?;
        let tx = db.transaction()?;
        let workspace: Option<String> = tx.query_row(
            "SELECT workspace FROM jobs WHERE id=?1 AND state IN ('completed','cancelled') AND cleanup_pending=1",
            [job_id],
            |row| row.get(0),
        ).optional()?;
        if let Some(workspace) = workspace {
            cleanup_workspace(&tx, job_id, Path::new(&workspace), work_root)?;
            intermediates::discard_unused_records(&tx)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn job_state(&self, job_id: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .db
            .lock()
            .map_err(|_| StoreError::Invalid)?
            .query_row(
                "SELECT state FROM jobs WHERE id=?1 AND history_removed=0",
                [job_id],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn job_count(&self) -> Result<usize, StoreError> {
        Ok(self.db.lock().map_err(|_| StoreError::Invalid)?.query_row(
            "SELECT COUNT(*) FROM jobs WHERE history_removed=0",
            [],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn load_resumable_job(
        &self,
        job_id: &str,
    ) -> Result<StoredResumableJob, StoreError> {
        let db = self.db.lock().map_err(|_| StoreError::Invalid)?;
        let row: Option<(String, String, String, String, String, bool)> = db
            .query_row(
                "SELECT spec,plan,source_fingerprint,workspace,state,has_subtitle_pipeline FROM jobs WHERE id=?1 AND history_removed=0",
                [job_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get::<_, bool>(5)?,
                    ))
                },
            )
            .optional()?;
        let Some((spec, plan, fingerprint, workspace, state, has_subtitle_pipeline)) = row else {
            return Err(StoreError::Invalid);
        };
        if has_subtitle_pipeline
            || !matches!(state.as_str(), "failed" | "interrupted")
            || plan.is_empty()
            || fingerprint.is_empty()
        {
            return Err(StoreError::Invalid);
        }
        let workspace_path = PathBuf::from(&workspace);
        match fs::symlink_metadata(&workspace_path) {
            Ok(metadata) if metadata.is_dir() && !is_link(&metadata) => {}
            _ => return Err(StoreError::Invalid),
        }
        let job: Job = serde_json::from_str(&spec)?;
        if job.private_mode.0 {
            return Err(StoreError::Invalid);
        }
        let stages: Vec<StoredStagePlan> = serde_json::from_str(&plan)?;
        if stages.is_empty() {
            return Err(StoreError::Invalid);
        }
        Ok(StoredResumableJob { job, stages })
    }

    pub fn list_jobs(&self) -> Result<Vec<StoredJobSummary>, StoreError> {
        let db = self.db.lock().map_err(|_| StoreError::Invalid)?;
        let mut query = db.prepare(
            "SELECT id,spec,plan,source_fingerprint,workspace,state,outputs,untranslated,final_codec,has_subtitle_pipeline FROM jobs WHERE history_removed=0 ORDER BY rowid DESC",
        )?;
        let rows = query.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, usize>(7)?,
                row.get::<_, String>(8)?,
                row.get::<_, bool>(9)?,
            ))
        })?;
        let mut jobs = Vec::new();
        for row in rows {
            let (
                id,
                spec,
                plan,
                fingerprint,
                workspace,
                state,
                outputs_json,
                untranslated_count,
                final_codec,
                has_subtitle_pipeline,
            ) = row?;
            let job: Job = serde_json::from_str(&spec)?;
            let outputs: Vec<OutputArtifact> = serde_json::from_str(&outputs_json)?;
            let stage_order = job.stage_order.stages().to_vec();
            let parsed_plan = if plan.is_empty() {
                None
            } else {
                serde_json::from_str::<Vec<StoredStagePlan>>(&plan).ok()
            };
            let workspace_path = Path::new(&workspace);
            let workspace_valid = fs::symlink_metadata(workspace_path)
                .is_ok_and(|metadata| metadata.is_dir() && !is_link(&metadata));

            let completed_stages = if state == "completed" {
                stage_order.clone()
            } else if state == "cancelled" || !workspace_valid {
                Vec::new()
            } else {
                let mut cp_query = db.prepare(
                    "SELECT stage_id,path FROM checkpoints WHERE job_id=?1 ORDER BY rowid",
                )?;
                let checkpoints: Vec<StoredCheckpoint> = cp_query
                    .query_map([&id], |cp_row| {
                        Ok(StoredCheckpoint {
                            stage_id: cp_row.get(0)?,
                            path: PathBuf::from(cp_row.get::<_, String>(1)?),
                        })
                    })?
                    .collect::<Result<_, _>>()?;
                let mut completed = Vec::new();
                for &stage in &stage_order {
                    let expected_stage_id = parsed_plan
                        .as_ref()
                        .and_then(|stages| {
                            stages
                                .iter()
                                .find(|entry| entry.stage == stage)
                                .map(|entry| entry.stage_id.as_str())
                        })
                        .unwrap_or_else(|| canonical_stage_id(stage));
                    let valid = checkpoints
                        .iter()
                        .find(|entry| entry.stage_id == expected_stage_id)
                        .is_some_and(|entry| {
                            ValidatedArtifact::from_existing(workspace_path, &entry.path).is_ok()
                        });
                    if valid {
                        completed.push(stage);
                    } else {
                        break;
                    }
                }
                completed
            };

            let resumable = !has_subtitle_pipeline
                && matches!(state.as_str(), "failed" | "interrupted")
                && !job.private_mode.0
                && !fingerprint.is_empty()
                && workspace_valid
                && parsed_plan
                    .as_ref()
                    .is_some_and(|stages| !stages.is_empty());

            jobs.push(StoredJobSummary {
                id,
                source_media: job.source_media.path().to_path_buf(),
                output_directory: job.output_directory,
                state,
                outputs,
                untranslated_count,
                private_mode: job.private_mode.0,
                stage_order,
                completed_stages,
                resumable,
                final_codec: (!final_codec.is_empty()).then_some(final_codec),
            });
        }
        Ok(jobs)
    }

    pub fn save_mask_preset(&self, preset: &MaskPreset) -> Result<(), StoreError> {
        self.db.lock().map_err(|_| StoreError::Invalid)?.execute(
            "INSERT OR REPLACE INTO mask_presets(name,value) VALUES(?1,?2)",
            params![preset.name, serde_json::to_string(preset)?],
        )?;
        Ok(())
    }
    pub fn mask_preset(&self, name: &str) -> Result<Option<MaskPreset>, StoreError> {
        let value: Option<String> = self
            .db
            .lock()
            .map_err(|_| StoreError::Invalid)?
            .query_row(
                "SELECT value FROM mask_presets WHERE name=?1",
                [name],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value
            .map(|value| serde_json::from_str(&value))
            .transpose()?)
    }
    pub fn save_term_dictionary(
        &self,
        name: &str,
        dictionary: &TermDictionary,
    ) -> Result<(), StoreError> {
        if name.trim().is_empty() {
            return Err(StoreError::Invalid);
        }
        self.db.lock().map_err(|_| StoreError::Invalid)?.execute(
            "INSERT OR REPLACE INTO term_dictionaries(name,value) VALUES(?1,?2)",
            params![name, serde_json::to_string(dictionary)?],
        )?;
        Ok(())
    }
    pub fn term_dictionary(&self, name: &str) -> Result<Option<TermDictionary>, StoreError> {
        let value: Option<String> = self
            .db
            .lock()
            .map_err(|_| StoreError::Invalid)?
            .query_row(
                "SELECT value FROM term_dictionaries WHERE name=?1",
                [name],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value
            .map(|value| serde_json::from_str(&value))
            .transpose()?)
    }
    pub fn load_term_dictionary(&self, name: &str) -> Result<Option<TermDictionary>, StoreError> {
        self.term_dictionary(name)
    }
    pub fn list_term_dictionaries(&self) -> Result<Vec<(String, TermDictionary)>, StoreError> {
        let db = self.db.lock().map_err(|_| StoreError::Invalid)?;
        let mut query = db.prepare("SELECT name,value FROM term_dictionaries ORDER BY name ASC")?;
        let rows = query
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut items = Vec::with_capacity(rows.len());
        for (name, value) in rows {
            items.push((name, serde_json::from_str(&value)?));
        }
        Ok(items)
    }
    pub fn delete_term_dictionary(&self, name: &str) -> Result<bool, StoreError> {
        let deleted = self
            .db
            .lock()
            .map_err(|_| StoreError::Invalid)?
            .execute("DELETE FROM term_dictionaries WHERE name=?1", [name])?;
        Ok(deleted > 0)
    }

    pub fn save_translation_profile(
        &self,
        profile: &StoredTranslationProfile,
    ) -> Result<(), StoreError> {
        if profile.id.trim().is_empty()
            || profile.name.trim().is_empty()
            || profile.base_url.trim().is_empty()
            || profile.model.trim().is_empty()
        {
            return Err(StoreError::Invalid);
        }
        if let Some(credential_id) = &profile.credential_id {
            if credential_id.trim().is_empty() || credential_id.chars().any(char::is_whitespace) {
                return Err(StoreError::Invalid);
            }
        }
        // Validate URL scheme/no embedded credentials/no query secrets and verify local vs remote honestly.
        let endpoint = TranslationEndpoint::new(
            &profile.base_url,
            &profile.model,
            profile.credential_id.clone(),
        )
        .map_err(|_| StoreError::Invalid)?;
        let actual_is_local = endpoint.location() == TranslationLocation::Local;
        if profile.is_local != actual_is_local {
            return Err(StoreError::Invalid);
        }
        self.db.lock().map_err(|_| StoreError::Invalid)?.execute(
            "INSERT OR REPLACE INTO translation_profiles(id,name,base_url,model,is_local,credential_id) VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                profile.id,
                profile.name,
                profile.base_url,
                profile.model,
                profile.is_local,
                profile.credential_id,
            ],
        )?;
        Ok(())
    }

    pub fn load_translation_profile(
        &self,
        id: &str,
    ) -> Result<Option<StoredTranslationProfile>, StoreError> {
        self.db
            .lock()
            .map_err(|_| StoreError::Invalid)?
            .query_row(
                "SELECT id,name,base_url,model,is_local,credential_id FROM translation_profiles WHERE id=?1",
                [id],
                |row| {
                    Ok(StoredTranslationProfile {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        base_url: row.get(2)?,
                        model: row.get(3)?,
                        is_local: row.get::<_, bool>(4)?,
                        credential_id: row.get(5)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn list_translation_profiles(&self) -> Result<Vec<StoredTranslationProfile>, StoreError> {
        let db = self.db.lock().map_err(|_| StoreError::Invalid)?;
        let mut query = db.prepare(
            "SELECT id,name,base_url,model,is_local,credential_id FROM translation_profiles ORDER BY id ASC",
        )?;
        let rows = query.query_map([], |row| {
            Ok(StoredTranslationProfile {
                id: row.get(0)?,
                name: row.get(1)?,
                base_url: row.get(2)?,
                model: row.get(3)?,
                is_local: row.get::<_, bool>(4)?,
                credential_id: row.get(5)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn delete_translation_profile(&self, id: &str) -> Result<bool, StoreError> {
        let deleted = self
            .db
            .lock()
            .map_err(|_| StoreError::Invalid)?
            .execute("DELETE FROM translation_profiles WHERE id=?1", [id])?;
        Ok(deleted > 0)
    }

    pub fn reconcile_startup(&self) -> Result<RecoveryReport, StoreError> {
        self.reconcile(None)
    }

    pub fn reconcile_workspaces(&self, work_root: &Path) -> Result<RecoveryReport, StoreError> {
        self.reconcile(Some(work_root.canonicalize()?))
    }

    fn reconcile(&self, work_root: Option<PathBuf>) -> Result<RecoveryReport, StoreError> {
        let mut db = self.db.lock().map_err(|_| StoreError::Invalid)?;
        let tx = db.transaction()?;
        let mut report = RecoveryReport::default();
        let mut pending_roots = Vec::new();
        if let Some(work_root) = &work_root {
            let pending: Vec<(String, String)> = {
                let mut query = tx.prepare("SELECT id,workspace FROM jobs WHERE state IN ('completed','cancelled') AND cleanup_pending=1")?;
                let rows = query
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                    .collect::<Result<_, _>>()?;
                rows
            };
            for (id, workspace) in pending {
                let workspace = PathBuf::from(workspace);
                match cleanup_workspace(&tx, &id, &workspace, work_root) {
                    Ok(()) => {}
                    Err(StoreError::Io(_) | StoreError::Invalid) => {
                        report.cleanup_pending_jobs.push(id);
                        pending_roots.extend(workspace.canonicalize().ok());
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        let jobs: Vec<(String, String, String)> = {
            let mut query = tx.prepare("SELECT id,workspace,state FROM jobs WHERE state IN ('running','queued','failed','interrupted')")?;
            let items = query
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<Result<_, _>>()?;
            items
        };
        let known_roots: Vec<PathBuf> = jobs
            .iter()
            .map(|(_, workspace, _)| PathBuf::from(workspace))
            .filter_map(|path| path.canonicalize().ok())
            .chain(pending_roots)
            .collect();
        if let Some(work_root) = &work_root {
            for entry in fs::read_dir(work_root)? {
                let entry = entry?;
                if Uuid::parse_str(&entry.file_name().to_string_lossy()).is_ok()
                    && entry.file_type()?.is_dir()
                    && !known_roots.contains(&entry.path().canonicalize()?)
                {
                    report.orphan_artifacts.push(entry.path());
                }
            }
        }
        for (id, workspace, state) in jobs {
            let root = PathBuf::from(workspace);
            if work_root.as_ref().is_some_and(|base| {
                root.canonicalize()
                    .is_ok_and(|path| !path.starts_with(base) || path == *base)
            }) {
                return Err(StoreError::Invalid);
            }
            if matches!(state.as_str(), "running" | "queued") {
                tx.execute("UPDATE jobs SET state='interrupted' WHERE id=?1", [&id])?;
                report.interrupted_jobs.push(id.clone());
            }
            let rows: Vec<(String, String)> = {
                let mut query =
                    tx.prepare("SELECT stage_id,path FROM checkpoints WHERE job_id=?1")?;
                let items = query
                    .query_map([&id], |row| Ok((row.get(0)?, row.get(1)?)))?
                    .collect::<Result<_, _>>()?;
                items
            };
            let mut valid = Vec::new();
            for (stage, path) in rows {
                match ValidatedArtifact::from_existing(&root, Path::new(&path)) {
                    Ok(artifact) => valid.push(artifact.path().to_path_buf()),
                    Err(_) => {
                        tx.execute(
                            "DELETE FROM checkpoints WHERE job_id=?1 AND stage_id=?2",
                            params![id, stage],
                        )?;
                        report.invalid_checkpoints += 1;
                    }
                }
            }
            if root.is_dir() && !is_link(&fs::symlink_metadata(&root)?) {
                for entry in fs::read_dir(&root)? {
                    let entry = entry?;
                    if Uuid::parse_str(&entry.file_name().to_string_lossy()).is_err()
                        || !entry.file_type()?.is_dir()
                        || is_link(&fs::symlink_metadata(entry.path())?)
                    {
                        continue;
                    }
                    for file in fs::read_dir(entry.path())? {
                        let file = file?;
                        if file.file_type()?.is_file()
                            && !is_link(&fs::symlink_metadata(file.path())?)
                            && !valid.contains(&file.path().canonicalize()?)
                        {
                            report.orphan_artifacts.push(file.path());
                        }
                    }
                }
            }
        }
        intermediates::discard_unused_records(&tx)?;
        tx.commit()?;
        Ok(report)
    }
}

#[derive(Default)]
pub struct MemoryStore {
    jobs: Mutex<HashMap<String, (JobState, Vec<StoredCheckpoint>)>>,
}

impl MemoryStore {
    pub fn begin(&self, job_id: &str) -> Result<(), StoreError> {
        let mut jobs = self.jobs.lock().map_err(|_| StoreError::Invalid)?;
        if jobs.contains_key(job_id) {
            return Err(StoreError::Invalid);
        }
        jobs.insert(job_id.into(), (JobState::Running, Vec::new()));
        Ok(())
    }
    pub fn commit_checkpoint(
        &self,
        job_id: &str,
        stage_id: &str,
        artifact: &ValidatedArtifact,
    ) -> Result<(), StoreError> {
        let mut jobs = self.jobs.lock().map_err(|_| StoreError::Invalid)?;
        let (_, checkpoints) = jobs.get_mut(job_id).ok_or(StoreError::Invalid)?;
        checkpoints.push(StoredCheckpoint {
            stage_id: stage_id.into(),
            path: artifact.path().into(),
        });
        Ok(())
    }
    pub fn finish(&self, job_id: &str) -> Result<(), StoreError> {
        self.jobs
            .lock()
            .map_err(|_| StoreError::Invalid)?
            .remove(job_id);
        Ok(())
    }
    pub fn job_count(&self) -> Result<usize, StoreError> {
        Ok(self.jobs.lock().map_err(|_| StoreError::Invalid)?.len())
    }
}
