use super::AppRuntime;
use hinomo_core::domain::{OutputArtifact, OutputArtifactKind};
use hinomo_runtime::persistence::{CheckpointFile, JobStorage};
use std::path::{Path, PathBuf};

#[derive(serde::Deserialize)]
pub struct HistoryEntry {
    id: String,
    run_generation: u64,
}

#[cfg(windows)]
fn open_path(path: &Path) -> Result<(), String> {
    use std::{os::windows::ffi::OsStrExt, ptr};
    use windows_sys::{
        core::w,
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    };

    let path: Vec<u16> = dunce::simplified(path)
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    // SAFETY: path and verb are NUL-terminated and live for the entire call.
    // Pass the resolved file directly, without a shell command or arguments.
    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            w!("open"),
            path.as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        return Err("Unable to open the selected item".into());
    }
    Ok(())
}

#[cfg(not(windows))]
fn open_path(path: &Path) -> Result<(), String> {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    hinomo_core::background_command(opener)
        .arg(path)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn output_target(directory: &Path, output: &OutputArtifact, folder: bool) -> Option<PathBuf> {
    let path = &output.path;
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let allowed = match output.kind {
        OutputArtifactKind::Video => matches!(extension.as_str(), "mp4" | "mkv"),
        OutputArtifactKind::SubtitleTrack => extension == "srt",
    };
    if !allowed || !path.is_absolute() || directory.as_os_str().is_empty() {
        return None;
    }
    let directory = directory.canonicalize().ok()?;
    if !directory.is_dir() || path.parent()?.canonicalize().ok()? != directory {
        return None;
    }
    if folder {
        // The containing directory is still useful if a file was moved.
        return Some(directory);
    }
    let file = path.canonicalize().ok()?;
    if !file.is_file() || file.parent()? != directory || file.file_name()? != path.file_name()? {
        return None;
    }
    Some(file)
}

impl AppRuntime {
    pub fn job_storage(&self) -> Result<JobStorage, String> {
        self.sqlite
            .job_storage(&self.data_dir.join("work"))
            .map_err(|e| e.to_string())
    }

    pub(super) fn resolve_checkpoint(
        &self,
        snapshot: &CheckpointFile,
    ) -> Result<CheckpointFile, String> {
        self.job_storage()?
            .files
            .into_iter()
            .find(|item| item == snapshot)
            .ok_or_else(|| "Checkpoint changed or unavailable".into())
    }

    pub fn open_checkpoint_folder(&self, snapshot: CheckpointFile) -> Result<(), String> {
        let file = self.resolve_checkpoint(&snapshot)?;
        let folder = file.path.parent().ok_or("Invalid checkpoint path")?;
        open_path(folder)
    }

    pub fn open_job_output(&self, job_id: &str, index: usize, folder: bool) -> Result<(), String> {
        // The UI supplies only an ID and index, never a path to launch.
        let current = self
            .jobs
            .lock()
            .map_err(|_| "Job registry unavailable")?
            .get(job_id)
            .cloned();
        let (directory, output) = if let Some(entry) = current {
            if entry.summary.state != "completed" {
                return Err("Job is not complete".into());
            }
            let mut output = entry
                .summary
                .outputs
                .into_iter()
                .nth(index)
                .ok_or("Missing output")?;
            let mut directory = entry.summary.output_directory;
            if let Some(parent) = entry.hidden_output_parent {
                directory = parent;
                output.path = directory.join(output.path);
            }
            (directory, output)
        } else {
            self.sqlite
                .completed_output(job_id, index)
                .map_err(|e| e.to_string())?
        };
        let target = output_target(&directory, &output, folder).ok_or("Output unavailable")?;
        open_path(&target)
    }

    pub fn delete_checkpoint(&self, file: &CheckpointFile) -> Result<(), String> {
        // Resume reserves this entry before changing the SQLite state. Keep
        // that reservation and file deletion mutually exclusive.
        let jobs = self.jobs.lock().map_err(|_| "Job registry unavailable")?;
        if jobs
            .get(&file.job_id)
            .is_some_and(|j| j.summary.state == "running" || j.summary.private_mode)
        {
            return Err("Job is active or private".into());
        }
        self.sqlite
            .delete_checkpoint(&self.data_dir.join("work"), file)
            .map_err(|e| e.to_string())
    }

    pub fn remove_job_history(
        &self,
        entries: &[HistoryEntry],
        files: &[CheckpointFile],
    ) -> Result<usize, String> {
        let _work = self.begin_protected_work()?;
        let mut jobs = self.jobs.lock().map_err(|_| "Job registry unavailable")?;
        let mut stored = Vec::new();
        // Resume reserves this same lock and increments the generation. Don't
        // remove a new run that finished while the confirmation was open.
        for entry in entries {
            if let Some(current) = jobs.get(&entry.id) {
                let summary = &current.summary;
                if summary.run_generation != entry.run_generation
                    || !matches!(
                        summary.state.as_str(),
                        "completed" | "failed" | "interrupted" | "cancelled"
                    )
                {
                    return Err("Job changed".into());
                }
                if summary.private_mode {
                    continue;
                }
            } else if entry.run_generation != 0 {
                return Err("Job changed".into());
            }
            stored.push(entry.id.as_str());
        }
        let detached = if stored.is_empty() {
            Default::default()
        } else {
            self.sqlite
                .remove_job_history(&stored)
                .map_err(|e| e.to_string())?
        };
        for entry in entries {
            jobs.remove(&entry.id);
        }
        drop(jobs);

        // A failed history transaction cannot unlink any media. Each successful
        // unlink removes its own record, so locked files remain manageable.
        let root = self.data_dir.join("work");
        let mut failed = 0;
        for file in files {
            if !detached.contains(&file.job_id)
                || self.sqlite.delete_checkpoint(&root, file).is_err()
            {
                failed += 1;
            }
        }
        Ok(failed)
    }

    pub fn set_checkpoint_retention(&self, days: u32) -> Result<(), String> {
        self.sqlite
            .set_checkpoint_retention(days)
            .map_err(|e| e.to_string())
    }
}
