//! Managed files for stopped, non-private jobs. Paths supplied by the UI are
//! snapshots for comparison only. Every action re-resolves the database entry.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::SystemTime;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CheckpointFile {
    pub job_id: String,
    pub source_name: String,
    pub stage: Stage,
    pub path: PathBuf,
    pub bytes: u64,
    pub modified_ms: u64,
}

// Only the stage and file identity are needed to manage a retained checkpoint.
// The engine settings and command arguments can go away with the history entry.
#[derive(Serialize, Deserialize)]
struct FileStage {
    stage: Stage,
    stage_id: String,
    artifact_name: PathBuf,
}

pub(super) fn discard_unused_records(tx: &Transaction<'_>) -> Result<(), StoreError> {
    tx.execute(
        "DELETE FROM jobs WHERE history_removed=1 AND cleanup_pending=0
         AND NOT EXISTS (SELECT 1 FROM checkpoints WHERE job_id=jobs.id)",
        [],
    )?;
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct JobStorage {
    pub files: Vec<CheckpointFile>,
    pub retention_days: u32,
}

fn uuid_dir(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|n| Uuid::parse_str(&n.to_string_lossy()).is_ok())
        && fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !is_link(&m))
}

fn checkpoint_file(
    root: &Path,
    workspace: &Path,
    job: &Job,
    step: &FileStage,
    path: &Path,
) -> Option<CheckpointFile> {
    if !uuid_dir(workspace) || workspace.parent()?.canonicalize().ok()? != root {
        return None;
    }
    let workspace = workspace.canonicalize().ok()?;
    let parent = path.parent()?;
    let name = path.file_name()?.to_str()?;
    // Lossless engine output lives one attempt deep. Near-lossless encodes
    // receive a fresh checkpoint UUID directly under the job workspace.
    let encoded = parent == workspace
        && name
            .strip_prefix("checkpoint-")
            .and_then(|s| s.strip_suffix(".mkv"))
            .is_some_and(|s| Uuid::parse_str(s).is_ok());
    if !(encoded
        || (parent.parent()? == workspace
            && uuid_dir(parent)
            && Path::new(name) == step.artifact_name
            && name.ends_with(".mkv")))
    {
        return None;
    }
    let artifact = ValidatedArtifact::from_existing(&workspace, path).ok()?;
    if artifact.path().parent()? != parent {
        return None;
    }
    let metadata = fs::symlink_metadata(artifact.path()).ok()?;
    let modified = metadata
        .modified()
        .ok()?
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()?;
    Some(CheckpointFile {
        job_id: job.id.clone(),
        source_name: job
            .source_media
            .path()
            .file_name()?
            .to_string_lossy()
            .into_owned(),
        stage: step.stage,
        path: artifact.path().into(),
        bytes: metadata.len(),
        modified_ms: modified.as_millis().try_into().ok()?,
    })
}

impl SqliteStore {
    pub fn job_storage(&self, work_root: &Path) -> Result<JobStorage, StoreError> {
        let root = work_root.canonicalize()?;
        let db = self.db.lock().map_err(|_| StoreError::Invalid)?;
        let retention_days = db
            .query_row("SELECT days FROM checkpoint_policy WHERE id=1", [], |r| {
                r.get(0)
            })
            .optional()?
            .unwrap_or(0);
        let mut storage = JobStorage {
            files: vec![],
            retention_days,
        };
        let mut query = db.prepare(
            "SELECT id,spec,plan,workspace FROM jobs
            WHERE state IN ('failed','interrupted') AND EXISTS (SELECT 1 FROM checkpoints WHERE job_id=jobs.id) ORDER BY rowid DESC",
        )?;
        let mut files =
            db.prepare("SELECT path FROM checkpoints WHERE job_id=?1 AND stage_id=?2")?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let job: Job = serde_json::from_str(&row.get::<_, String>(1)?)?;
            let Ok(plan) = serde_json::from_str::<Vec<FileStage>>(&row.get::<_, String>(2)?) else {
                continue;
            };
            if job.id != id || job.private_mode.0 {
                continue;
            }
            let workspace = PathBuf::from(row.get::<_, String>(3)?);
            for step in plan.iter().filter(|s| s.stage.is_video()) {
                let path: Option<String> = files
                    .query_row(params![id, step.stage_id], |r| r.get(0))
                    .optional()?;
                if let Some(file) =
                    path.and_then(|p| checkpoint_file(&root, &workspace, &job, step, Path::new(&p)))
                {
                    storage.files.push(file);
                }
            }
        }
        Ok(storage)
    }

    pub fn set_checkpoint_retention(&self, days: u32) -> Result<(), StoreError> {
        if !matches!(days, 0 | 7 | 30) {
            return Err(StoreError::Invalid);
        }
        self.db.lock().map_err(|_| StoreError::Invalid)?.execute(
            "INSERT OR REPLACE INTO checkpoint_policy(id,days) VALUES(1,?1)",
            [days],
        )?;
        Ok(())
    }

    // Called once after acquiring the scheduler lock and reconciling interrupted jobs.
    // Locked or changed files stay recoverable and can be retried on the next launch.
    pub(crate) fn expire_checkpoints(&self, work_root: &Path) -> Result<(), StoreError> {
        let days: u32 = self
            .db
            .lock()
            .map_err(|_| StoreError::Invalid)?
            .query_row("SELECT days FROM checkpoint_policy WHERE id=1", [], |r| {
                r.get(0)
            })
            .optional()?
            .unwrap_or(0);
        if !matches!(days, 7 | 30) {
            return Ok(());
        }
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_err(|_| StoreError::Invalid)?;
        let cutoff = now
            .as_millis()
            .saturating_sub(u128::from(days) * 86_400_000);
        for file in self.job_storage(work_root)?.files {
            if u128::from(file.modified_ms) <= cutoff {
                let _ = self.delete_checkpoint(work_root, &file);
            }
        }
        Ok(())
    }

    pub fn delete_checkpoint(
        &self,
        work_root: &Path,
        snapshot: &CheckpointFile,
    ) -> Result<(), StoreError> {
        let root = work_root.canonicalize()?;
        let mut db = self.db.lock().map_err(|_| StoreError::Invalid)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (spec, plan, workspace): (String,String,String) = tx.query_row(
            "SELECT spec,plan,workspace FROM jobs WHERE id=?1 AND state IN ('failed','interrupted')",
            [&snapshot.job_id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
        let job: Job = serde_json::from_str(&spec)?;
        if job.id != snapshot.job_id || job.private_mode.0 {
            return Err(StoreError::Invalid);
        }
        let plan: Vec<FileStage> = serde_json::from_str(&plan)?;
        let step = plan
            .iter()
            .find(|s| s.stage == snapshot.stage && s.stage.is_video())
            .ok_or(StoreError::Invalid)?;
        let path: String = tx.query_row(
            "SELECT path FROM checkpoints WHERE job_id=?1 AND stage_id=?2",
            params![job.id, step.stage_id],
            |r| r.get(0),
        )?;
        let workspace = Path::new(&workspace);
        check_workspace_conflicts(&tx, &job.id, &workspace.canonicalize()?)?;
        let file = checkpoint_file(&root, workspace, &job, step, Path::new(&path))
            .ok_or(StoreError::Invalid)?;
        if &file != snapshot {
            return Err(StoreError::Invalid);
        }
        tx.execute(
            "DELETE FROM checkpoints WHERE job_id=?1 AND stage_id=?2",
            params![job.id, step.stage_id],
        )?;
        discard_unused_records(&tx)?;
        // A sharing violation rolls the SQL change back. A crash before commit
        // leaves a missing file, which is already handled by startup reconciliation.
        fs::remove_file(&file.path)?;
        tx.commit()?;
        Ok(())
    }

    pub fn completed_output(
        &self,
        id: &str,
        index: usize,
    ) -> Result<(PathBuf, OutputArtifact), StoreError> {
        let (spec, outputs): (String, String) = self.db.lock().map_err(|_| StoreError::Invalid)?
            .query_row(
                "SELECT spec, outputs FROM jobs WHERE id=?1 AND state='completed' AND history_removed=0",
                [id], |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
        let job: Job = serde_json::from_str(&spec)?;
        if job.id != id || job.private_mode.0 {
            return Err(StoreError::Invalid);
        }
        let outputs: Vec<OutputArtifact> = serde_json::from_str(&outputs)?;
        Ok((
            job.output_directory,
            outputs.into_iter().nth(index).ok_or(StoreError::Invalid)?,
        ))
    }

    /// Return only owners of checkpoints detached by this transaction. A repeated
    /// request must never acquire files kept by an earlier history removal.
    pub fn remove_job_history(&self, ids: &[&str]) -> Result<HashSet<String>, StoreError> {
        let mut detached = HashSet::new();
        let mut db = self.db.lock().map_err(|_| StoreError::Invalid)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        {
            let mut lookup = tx.prepare(
                "SELECT state, plan, cleanup_pending,
                 EXISTS(SELECT 1 FROM checkpoints WHERE job_id=jobs.id)
                 FROM jobs WHERE id=?1 AND history_removed=0",
            )?;
            let mut delete = tx.prepare("DELETE FROM jobs WHERE id=?1")?;
            let mut retain = tx.prepare(
                "UPDATE jobs SET history_removed=1, source_fingerprint='', plan=?2 WHERE id=?1",
            )?;
            for id in ids {
                let Some((state, plan, pending, files)) = lookup
                    .query_row([id], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, bool>(2)?,
                            r.get::<_, bool>(3)?,
                        ))
                    })
                    .optional()?
                else {
                    // A failed submission can exist only in the desktop registry.
                    continue;
                };
                if !matches!(
                    state.as_str(),
                    "completed" | "cancelled" | "failed" | "interrupted"
                ) {
                    return Err(StoreError::Invalid);
                }
                if files || pending {
                    // Keep ownership checks and startup cleanup intact. Never cascade
                    // a history removal into the checkpoint table.
                    let stages = if files {
                        detached.insert((*id).to_owned());
                        serde_json::to_string(&serde_json::from_str::<Vec<FileStage>>(&plan)?)?
                    } else {
                        String::new()
                    };
                    retain.execute(params![id, stages])?;
                } else {
                    delete.execute([id])?;
                }
            }
        }
        tx.commit()?;
        Ok(detached)
    }
}
