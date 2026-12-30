use super::power::queue_blocks_power;
use super::{AppRuntime, EngineCatalogItem, EngineInstallProgressEvent, OperationSnapshot};
use crate::operations::{OperationKind, OperationState};
use hinomo_runtime::catalog::ResourceKind;
use hinomo_runtime::installer::{EngineFolderKind, EngineInstallStatus, InstallProgress};
use std::path::Path;

impl AppRuntime {
    pub fn save_engine_paths(
        &self,
        id: &str,
        paths: hinomo_runtime::installer::EnginePaths,
    ) -> Result<(), String> {
        self.installer
            .save_paths(id, paths)
            .map_err(|e| e.to_string())
    }

    pub fn list_engines(&self) -> Result<Vec<EngineCatalogItem>, String> {
        let mut items = Vec::with_capacity(self.catalog.entries().len());
        for entry in self.catalog.entries() {
            let status = self
                .installer
                .status(&entry.id)
                .map_err(|error| error.to_string())?;
            let installable = self.installer.installable(&entry.id);
            let weights = self.installer.weights_status(&entry.id);
            let unavailable_reason = if !self.apple_mps() {
                None
            } else if self.gpu_monitor.unified_memory_ready().is_err() {
                Some("metal_unavailable")
            } else if !self.catalog.meets_memory_requirement(&entry.id) {
                Some("insufficient_unified_memory")
            } else if !installable {
                Some("missing_resources")
            } else if !status.installed {
                Some("not_installed")
            } else if entry.stage != hinomo_core::domain::Stage::SpeechRecognition
                && self
                    .validate_video_tools(
                        None,
                        matches!(
                            entry.id.as_str(),
                            hinomo_runtime::pipeline::MOSAIC_KUKKIRI_KIYO_V4_ENGINE_ID
                                | hinomo_runtime::pipeline::MOSAIC_KUKKIRI_LTX_ENGINE_ID
                        ),
                    )
                    .is_err()
            {
                Some("missing_videotoolbox")
            } else {
                None
            };
            items.push(EngineCatalogItem {
                compute_backend: self.catalog.backend(),
                unavailable_reason,
                paths: self
                    .installer
                    .path_view(&entry.id)
                    .map_err(|e| e.to_string())?,
                weights_status: weights.weights_status,
                weights_managed: weights.weights_managed,
                estimated_weights_gb: weights.estimated_weights_gb,
                estimated_runtime_gb: (installable && entry.resource_kind == ResourceKind::Gpu)
                    .then_some(3.0),
                weights_ready: weights.weights_ready,
                weights_bytes: weights.weights_bytes,
                weights_path: weights
                    .weights_path
                    .map(|p| p.to_string_lossy().into_owned()),
                weights_note: weights.weights_note,
                id: entry.id.clone(),
                stage: entry.stage,
                display_name: entry.display_name.clone(),
                license: entry.license.clone(),
                non_commercial: entry.non_commercial,
                byob: entry.byob,
                resource_kind: entry.resource_kind,
                min_vram_mb: entry.min_vram_mb,
                entrypoint: entry.entrypoint.clone(),
                installable: installable && unavailable_reason != Some("metal_unavailable"),
                installed: status.installed,
                disk_bytes: status.disk_bytes,
                venv_path: status.venv_path,
                byob_path: status.byob_path,
            });
        }
        Ok(items)
    }

    pub async fn install_engine(
        &self,
        engine_id: String,
        accepted_license: bool,
        mut on_progress: impl FnMut(InstallProgress) + Send,
    ) -> Result<EngineInstallStatus, String> {
        self.install_engine_with_events(engine_id, accepted_license, &mut on_progress, |_| {})
            .await
    }

    pub(crate) async fn install_engine_with_events(
        &self,
        engine_id: String,
        accepted_license: bool,
        mut on_progress: impl FnMut(InstallProgress) + Send,
        mut emit: impl FnMut(EngineInstallProgressEvent) + Send,
    ) -> Result<EngineInstallStatus, String> {
        if self.apple_mps() {
            // Reject unavailable devices before starting a large dependency download.
            self.gpu_monitor
                .unified_memory_ready()
                .map_err(|error| error.to_string())?;
            self.catalog
                .check_memory_requirement(&engine_id)
                .map_err(|error| error.to_string())?;
        }
        let (handle, cancel) = self.operations.start(
            OperationKind::Install,
            &engine_id,
            "preparing_uv",
            "Preparing installation",
            None,
            true,
        )?;
        let _work = self.begin_protected_work()?;
        let id = &handle.initial.operation_id;
        emit(handle.initial.clone());
        let result = self
            .installer
            .install_cancellable(&engine_id, accepted_license, cancel, |progress| {
                if let Some(snapshot) = self.operations.update(id, |s| s.apply_install(&progress)) {
                    emit(snapshot);
                }
                on_progress(progress);
            })
            .await;
        let (state, message) = match &result {
            Ok(_) => (OperationState::Completed, "Installation completed"),
            Err(hinomo_runtime::installer::InstallerError::Cancelled) => {
                (OperationState::Cancelled, "Installation cancelled")
            }
            Err(_) => (OperationState::Failed, "Installation failed"),
        };
        if let Some(snapshot) = self.operations.finish(id, state, message) {
            emit(snapshot);
        }
        result.map_err(|error| error.to_string())
    }

    pub fn uninstall_engine(&self, engine_id: &str) -> Result<(), String> {
        self.uninstall_engine_with_events(engine_id, |_| {})
    }

    pub(crate) fn uninstall_engine_with_events(
        &self,
        engine_id: &str,
        mut emit: impl FnMut(EngineInstallProgressEvent),
    ) -> Result<(), String> {
        let (handle, _) = self.operations.start(
            OperationKind::Uninstall,
            engine_id,
            "uninstalling",
            "Uninstalling engine",
            None,
            false,
        )?;
        let _work = self.begin_protected_work()?;
        emit(handle.initial.clone());
        let result = self.installer.uninstall(engine_id);
        let (state, message) = if result.is_ok() {
            (OperationState::Completed, "Uninstall completed")
        } else {
            (OperationState::Failed, "Uninstall failed")
        };
        if let Some(snapshot) = self
            .operations
            .finish(&handle.initial.operation_id, state, message)
        {
            emit(snapshot);
        }
        result.map_err(|error| error.to_string())
    }

    pub fn list_active_operations(&self) -> Vec<OperationSnapshot> {
        self.operations.list_active()
    }

    pub fn cancel_engine_install(&self, engine_id: String) -> Result<(), String> {
        self.request_cancel_install(&engine_id).map(drop)
    }

    pub(crate) fn request_cancel_install(
        &self,
        engine_id: &str,
    ) -> Result<EngineInstallProgressEvent, String> {
        self.operations.request_cancel_install(engine_id)
    }

    pub fn clear_engine_weights(&self, engine_id: String) -> Result<u64, String> {
        // Starts register their engines before acquiring this same job-start guard.
        let _guard = self.reserve_job_start()?;
        if self.operations.uses_engine(&engine_id)
            || queue_blocks_power(&self.list_jobs()?, &[], false)
        {
            return Err("Cannot clear weights during active engine work".into());
        }
        self.installer
            .clear_managed_weights(&engine_id)
            .map_err(|e| e.to_string())
    }

    pub fn open_engine_folder(&self, engine_id: String, target: String) -> Result<(), String> {
        let kind = match target.as_str() {
            "runtime" => EngineFolderKind::Runtime,
            "weights" => EngineFolderKind::Weights,
            _ => return Err("Invalid engine folder target".into()),
        };
        let path = self
            .installer
            .resolve_engine_folder(&engine_id, kind)
            .map_err(|e| e.to_string())?;
        let opener = if cfg!(windows) {
            "explorer.exe"
        } else if cfg!(target_os = "macos") {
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

    pub fn register_byob_engine(
        &self,
        engine_id: &str,
        sdk_path: &Path,
        accepted_license: bool,
    ) -> Result<EngineInstallStatus, String> {
        let _work = self.begin_protected_work()?;
        self.installer
            .register_byob_path(engine_id, sdk_path, accepted_license)
            .map_err(|error| error.to_string())
    }
}
