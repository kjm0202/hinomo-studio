use super::*;
use std::{
    collections::BTreeMap,
    io::Read,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};

const MAX_BYTES: usize = 128 * 1024 * 1024;
static SETTINGS_LOCK: Mutex<()> = Mutex::new(());
pub(crate) const SEED_REV: &str = "f7362118d67db1045f4374428a0f5c814c7d0b7a";
pub(crate) const PRO_REV: &str = "2db605d5e84c879ef2e7c69f4908d90795ee9b97";

#[derive(Clone, Copy)]
struct Source {
    id: &'static str,
    repo: &'static str,
    rev: &'static str,
    archive: &'static str,
    tree: &'static str,
    entry: &'static str,
    variable: &'static str,
    managed: &'static str,
}

const SEED: Source = Source {
    id: "seedvr2",
    repo: "numz/ComfyUI-SeedVR2_VideoUpscaler",
    rev: SEED_REV,
    archive: "f12c9a0219e5f799bfe6341bddb53275ee3f7eadc1bcd79e271d0fc0c719b662",
    tree: "202fa61922e829a91cd4f57e3732059cccf9440da82d745c382241875e857dd3",
    entry: "inference_cli.py",
    variable: "HINOMO_SEEDVR2_DIR",
    managed: "HINOMO_MANAGED_SEEDVR2_DIR",
};
const PRO: Source = Source {
    id: "propainterx",
    repo: "Zarxrax/ProPainterX",
    rev: PRO_REV,
    archive: "e2d9e139ea72ffc74eed0cb2814c291900bfa01c2f32903b4cee9afdcff50cd4",
    tree: "4dd5557d0c82b3c334947cae80fccdbfcbc87aa8d062795f3cb8d5e74203f828",
    entry: "inference_propainter.py",
    variable: "HINOMO_PROPAINTERX_DIR",
    managed: "HINOMO_MANAGED_PROPAINTERX_DIR",
};

// Only the Apple video adapter uses this source. Keep the CUDA image
// pipeline and its existing model-folder setting independent.
pub(crate) const DIFFU_REV: &str = "8e6f279ac7531e27ad1849c6f8dab5372a8597e7";
const DIFFU: Source = Source {
    id: "diffueraser",
    repo: "lixiaowen-xw/DiffuEraser",
    rev: DIFFU_REV,
    archive: "a3b53ea634e49b12f6e4b7c94664a73d4bea4394ad587b80c4f60bd40ec8443d",
    tree: "ae63114a66494b1aa23b90e3986272018c78172ccbaa9eb326cee4e90fadc069",
    entry: "run_diffueraser.py",
    variable: "HINOMO_DIFFUERASER_DIR",
    managed: "HINOMO_MANAGED_DIFFUERASER_DIR",
};

fn source(id: &str) -> Option<Source> {
    match id {
        "upscale-seedvr2-3b" | "upscale-seedvr2-7b" => Some(SEED),
        "watermark-propainterx" => Some(PRO),
        _ => None,
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EnginePaths {
    pub custom_root: Option<PathBuf>,
    pub external_source_dir: Option<PathBuf>,
    pub custom_model_dir: Option<PathBuf>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PathView {
    pub settings: EnginePaths,
    pub source_dir: Option<PathBuf>,
    pub default_source_dir: Option<PathBuf>,
    pub model_dir: PathBuf,
    pub default_model_dir: PathBuf,
    pub source_origin: &'static str,
    pub env_override: Option<&'static str>,
    pub source_missing: bool,
    pub error: Option<String>,
}

pub(super) fn no_links(path: &Path) -> Result<(), InstallerError> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(InstallerError::PathEscape);
    }
    for part in path.ancestors().filter(|p| p.has_root()) {
        // macOS exposes system temp directories through these read-only aliases.
        // Do not relax checks for links created under them.
        #[cfg(target_os = "macos")]
        if (part == Path::new("/var") || part == Path::new("/tmp"))
            && fs::read_link(part)
                .is_ok_and(|target| target == Path::new("private").join(part.file_name().unwrap()))
        {
            continue;
        }
        match fs::symlink_metadata(part) {
            Ok(m) if is_link(&m) => return Err(InstallerError::PathEscape),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

pub(crate) fn state_file(data: &Path, name: &str) -> Result<PathBuf, InstallerError> {
    let path = data.join("state").join(name);
    no_links(&path)?;
    Ok(path)
}

fn settings(data: &Path) -> Result<BTreeMap<String, EnginePaths>, InstallerError> {
    match fs::read(state_file(data, "engine-paths.json")?) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(e.into()),
    }
}

fn key(id: &str) -> &str {
    source(id).map_or(id, |s| s.id)
}

fn normalized(path: &Path) -> Result<PathBuf, InstallerError> {
    no_links(path)?;
    // A model directory may be created by the downloader on first use.
    for ancestor in path.ancestors().filter(|p| p.has_root()) {
        if ancestor.try_exists()? {
            let full = ancestor.canonicalize()?.join(
                path.strip_prefix(ancestor)
                    .map_err(|_| InstallerError::PathEscape)?,
            );
            #[cfg(windows)]
            let full = PathBuf::from(full.to_string_lossy().to_lowercase());
            return Ok(full);
        }
    }
    Ok(path.to_owned())
}

fn separate_models(
    data: &Path,
    map: &BTreeMap<String, EnginePaths>,
    effective: Option<&Path>,
) -> Result<(), InstallerError> {
    let overrides = [SEED.variable, PRO.variable]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from);
    let sources = map
        .values()
        .filter_map(|p| p.external_source_dir.clone())
        .chain(overrides)
        .chain(effective.map(Path::to_owned));
    let models = [
        "upscale-seedvr2-3b",
        "upscale-seedvr2-7b",
        "watermark-propainterx",
        "watermark-diffueraser",
        "upscale-flashvsr-plus",
        "upscale-tspan",
    ]
    .into_iter()
    .map(|id| data.join("models").join(id))
    .chain(map.values().filter_map(|p| p.custom_model_dir.clone()));
    let sources: Vec<_> = sources.filter(|p| p.is_absolute()).collect();
    if sources.is_empty() {
        return Ok(());
    }
    let targets = models
        .map(|model| Ok((normalized(&model)?, model)))
        .collect::<Result<Vec<_>, InstallerError>>()?;
    for path in sources {
        let source = normalized(&path)?;
        for (target, model) in &targets {
            if target.starts_with(&source) || source.starts_with(target) {
                return Err(InstallerError::PathOverlap(path, model.clone()));
            }
        }
    }
    Ok(())
}

fn folder(path: &Path) -> Result<(), InstallerError> {
    no_links(path)?;
    if !path.is_dir() {
        return Err(InstallerError::EngineSourceMissing(
            "reconnect selected folder",
        ));
    }
    Ok(())
}

impl PathView {
    fn resolve(data: &Path, id: &str, settings: EnginePaths, env: Option<PathBuf>) -> Self {
        let spec = source(id);
        let managed = |root: &Path| spec.map(|s| root.join("sources").join(s.id).join(s.rev));
        let default_model_dir = data.join("models").join(id);
        let (source_origin, source_dir) = if let Some(path) = env {
            ("env", Some(path))
        } else if let Some(path) = settings.external_source_dir.clone() {
            ("external", Some(path))
        } else if let Some(root) = &settings.custom_root {
            ("custom_root", managed(root))
        } else {
            ("managed", managed(data))
        };
        let env_override = spec.filter(|_| source_origin == "env").map(|s| s.variable);
        Self {
            model_dir: settings
                .custom_model_dir
                .clone()
                .unwrap_or_else(|| default_model_dir.clone()),
            default_model_dir,
            settings,
            source_dir,
            default_source_dir: managed(data),
            source_origin,
            env_override,
            source_missing: false,
            error: None,
        }
    }
    pub(super) fn managed(&self) -> bool {
        matches!(self.source_origin, "managed" | "custom_root")
    }
    fn check(&self, spec: Source) -> Result<(), InstallerError> {
        let path = self
            .source_dir
            .as_deref()
            .ok_or(InstallerError::PathEscape)?;
        if self.source_origin == "custom_root" {
            folder(
                self.settings
                    .custom_root
                    .as_deref()
                    .ok_or(InstallerError::PathEscape)?,
            )?;
        }
        if self.managed() {
            no_links(path)?;
        }
        if self.managed() && !path.try_exists()? {
            return Err(InstallerError::SourceMissing);
        }
        verify_source(path, spec, self.managed()).map_err(|e| match self.env_override {
            Some(name) => InstallerError::InvalidOverride(name, path.to_owned()),
            None => e,
        })
    }
}

fn selected(map: &BTreeMap<String, EnginePaths>, id: &str) -> EnginePaths {
    let mut settings = map.get(key(id)).cloned().unwrap_or_default();
    if key(id) == SEED.id {
        settings.custom_model_dir = map
            .get(id)
            .and_then(|v| v.custom_model_dir.clone())
            .or(settings.custom_model_dir);
    }
    settings
}

pub(super) fn paths(data: &Path, engines: &Path, id: &str) -> Result<PathView, InstallerError> {
    let map = settings(data)?;
    let mut settings = selected(&map, id);
    if id == "watermark-propainterx" && !map.contains_key(key(id)) {
        let legacy = engines.join(id).join("ProPainterX");
        let managed = data.join("sources").join(PRO.id).join(PRO.rev);
        if legacy.is_dir() && !managed.try_exists()? {
            settings.external_source_dir = Some(std::path::absolute(legacy)?);
        }
    }
    let env = source(id)
        .and_then(|s| std::env::var_os(s.variable))
        .map(PathBuf::from);
    Ok(PathView::resolve(data, id, settings, env))
}

impl EngineInstaller {
    pub(super) fn data_dir(&self) -> &Path {
        self.data_root.parent().unwrap_or(&self.data_root)
    }
    pub fn saved_model(&self, id: &str) -> Result<Option<PathBuf>, InstallerError> {
        self.entry(id)?;
        Ok(selected(&settings(self.data_dir())?, id).custom_model_dir)
    }

    fn source_spec(&self, id: &str) -> Option<Source> {
        if self.catalog.backend() == ComputeBackend::AppleMps
            && id == crate::pipeline::WATERMARK_DIFFUERASER_ENGINE_ID
        {
            Some(DIFFU)
        } else {
            source(id)
        }
    }
    fn source_paths(&self, id: &str) -> Result<PathView, InstallerError> {
        let mut view = paths(self.data_dir(), &self.engines_root, id)?;
        if self.source_spec(id).is_some_and(|s| s.id == DIFFU.id) {
            // DiffuEraser permits external weights, never external Python code.
            if view.settings.custom_root.is_some() || view.settings.external_source_dir.is_some() {
                return Err(InstallerError::PathEscape);
            }
            let dir = self
                .data_dir()
                .join("sources")
                .join(DIFFU.id)
                .join(DIFFU.rev);
            view.default_source_dir = Some(dir.clone());
            view.source_dir = Some(dir);
        }
        Ok(view)
    }
    pub fn path_view(&self, id: &str) -> Result<Option<PathView>, InstallerError> {
        self.entry(id)?;
        if source(id).is_none() && id != "watermark-diffueraser" {
            return Ok(None);
        }
        let mut view = self.source_paths(id)?;
        if let Some(spec) = self.source_spec(id) {
            if let Err(e) = view.check(spec) {
                match e {
                    InstallerError::SourceMissing => view.source_missing = true,
                    _ => view.error = Some(e.to_string()),
                }
            }
        }
        if let Some(path) = &view.settings.custom_model_dir {
            if let Err(e) = folder(path) {
                view.error.get_or_insert(e.to_string());
            }
        }
        if let Err(e) = separate_models(
            self.data_dir(),
            &settings(self.data_dir())?,
            view.source_dir.as_deref(),
        ) {
            view.error.get_or_insert(e.to_string());
        }
        Ok(Some(view))
    }
    pub fn save_paths(&self, id: &str, mut new: EnginePaths) -> Result<(), InstallerError> {
        self.entry(id)?;
        let spec = source(id);
        if (spec.is_none()
            && (id != "watermark-diffueraser"
                || new.custom_root.is_some()
                || new.external_source_dir.is_some()))
            || (new.custom_root.is_some() && new.external_source_dir.is_some())
        {
            return Err(InstallerError::PathEscape);
        }
        let _guard = SETTINGS_LOCK.lock().map_err(|_| InstallerError::Busy)?;
        let _lock = self.lock_engine(if key(id) == "seedvr2" { "seedvr2" } else { id })?;
        let data = self.data_dir();
        let mut map = settings(data)?;
        let old = selected(&map, id);
        for (path, previous) in [
            (&new.custom_root, &old.custom_root),
            (&new.external_source_dir, &old.external_source_dir),
            (&new.custom_model_dir, &old.custom_model_dir),
        ] {
            if let Some(path) = path.as_ref().filter(|_| path != previous) {
                folder(path)?;
                if path
                    .canonicalize()?
                    .starts_with(self.data_root.canonicalize()?)
                {
                    return Err(InstallerError::PathEscape);
                }
            }
        }
        if self.catalog.backend() == ComputeBackend::AppleMps {
            // Mac launches protect every managed model directory against external
            // paths. Validate new selections here without reclassifying old ones.
            let models = data.join("models");
            for (path, previous, is_model) in [
                (&mut new.custom_model_dir, &old.custom_model_dir, true),
                (
                    &mut new.external_source_dir,
                    &old.external_source_dir,
                    false,
                ),
            ] {
                let Some(selected) = path.as_ref().filter(|_| path != previous) else {
                    continue;
                };
                let resolved = normalized(selected)?;
                if is_model && resolved == normalized(&models.join(id))? {
                    *path = None;
                    continue;
                }
                for entry in self.catalog.entries() {
                    let managed = normalized(&models.join(&entry.id))?;
                    if resolved.starts_with(&managed) || managed.starts_with(&resolved) {
                        return Err(InstallerError::PathOverlap(selected.clone(), managed));
                    }
                }
            }
        }
        if new.external_source_dir != old.external_source_dir {
            if let (Some(path), Some(spec)) = (&new.external_source_dir, spec) {
                verify_source(path, spec, false)?;
            }
        }
        if key(id) == SEED.id {
            map.entry(id.to_owned()).or_default().custom_model_dir = new.custom_model_dir.take();
        }
        let candidate = PathView::resolve(data, id, new.clone(), None);
        if self.source_spec(id).is_some_and(|s| s.id == DIFFU.id) {
            if let Some(path) = &new.custom_model_dir {
                let resolved = normalized(path)?;
                let src = data.join("sources").join(DIFFU.id).join(DIFFU.rev);
                let full = normalized(&src)?;
                if resolved.starts_with(&full) || full.starts_with(&resolved) {
                    return Err(InstallerError::PathOverlap(src, path.clone()));
                }
            }
        }
        map.insert(key(id).to_owned(), new);
        separate_models(data, &map, candidate.source_dir.as_deref())?;
        let file = state_file(data, "engine-paths.json")?;
        fs::create_dir_all(file.parent().unwrap())?;
        write_json_atomically(&file, &map)
    }
    pub(super) async fn prepare_source(
        &self,
        id: &str,
        progress: &mut Reporter<impl FnMut(InstallProgress) + Send>,
    ) -> Result<Option<PathView>, InstallerError> {
        let Some(spec) = self.source_spec(id) else {
            return Ok(None);
        };
        let view = self.source_paths(id)?;
        separate_models(
            self.data_dir(),
            &settings(self.data_dir())?,
            view.source_dir.as_deref(),
        )?;
        match view.check(spec) {
            Ok(()) => {}
            Err(InstallerError::SourceMissing) => {
                if std::env::var("HINOMO_OFFLINE").as_deref() == Ok("1") {
                    return Err(InstallerError::EngineSourceMissing("offline"));
                }
                let bytes = progress
                    .wait(self.source_provider.fetch(spec.repo, spec.rev))
                    .await?;
                let target = view.source_dir.clone().unwrap();
                progress
                    .blocking_source(move |cancelled| {
                        install_archive(&target, spec, &bytes, &cancelled)
                    })
                    .await?;
                view.check(spec)?;
            }
            Err(e) => return Err(e),
        }
        Ok(Some(view))
    }
    pub(super) fn protect_external(&self, directory: &Path) -> Result<(), InstallerError> {
        let target = directory.canonicalize()?;
        let overrides = [SEED, PRO]
            .into_iter()
            .filter_map(|s| std::env::var_os(s.variable).map(PathBuf::from));
        let external = settings(self.data_dir())?
            .into_values()
            .flat_map(|p| [p.external_source_dir, p.custom_model_dir])
            .flatten();
        for path in overrides.chain(external) {
            if path
                .canonicalize()
                .is_ok_and(|p| p.starts_with(&target) || target.starts_with(p))
            {
                return Err(InstallerError::PathEscape);
            }
        }
        Ok(())
    }

    pub(super) fn source_env(
        &self,
        id: &str,
        cmd: &mut EngineCommand,
    ) -> Result<(), InstallerError> {
        if matches!(
            id,
            "upscale-flashvsr-plus" | "upscale-tspan" | "watermark-diffueraser"
        ) {
            separate_models(self.data_dir(), &settings(self.data_dir())?, None)?;
        }
        if let Some(spec) = self.source_spec(id) {
            let view = self.source_paths(id)?;
            separate_models(
                self.data_dir(),
                &settings(self.data_dir())?,
                view.source_dir.as_deref(),
            )?;
            view.check(spec)?;
            let _lock = self.lock_engine(id)?;
            let directory = self.envs_root().join(id);
            self.verify_owned(&directory)?;
            let mut marker = self
                .load_marker(&directory, id)
                .ok_or(InstallerError::NotInstalled)?;
            let previous = marker.clone();
            marker.set_source(Some(&view));
            if previous != marker {
                write_json_atomically(&directory.join(MARKER_FILE), &marker)?;
            }
            let name = view.env_override.unwrap_or(spec.managed);
            let mut source_dir = view.source_dir.unwrap();
            if self.catalog.backend() == ComputeBackend::AppleMps {
                // The Python runner rejects symlinks, including macOS's /var alias.
                // Only normalize after checking the source directory and its parents.
                no_links(&source_dir)?;
                source_dir = source_dir.canonicalize()?;
            }
            cmd.env.insert(name.into(), source_dir.into_os_string());
            cmd.env
                .insert("HINOMO_SOURCE_ORIGIN".into(), view.source_origin.into());
            cmd.env.insert("PYTHONDONTWRITEBYTECODE".into(), "1".into());
            if spec.id == PRO.id {
                cmd.env
                    .insert("HINOMO_PROPAINTERX_ACCEPTED".into(), "1".into());
            }
        }
        Ok(())
    }
}

pub(crate) fn verify_launch(cmd: &EngineCommand) -> Result<(), InstallerError> {
    let Some(origin) = cmd.env.get(OsStr::new("HINOMO_SOURCE_ORIGIN")) else {
        return Ok(());
    };
    for spec in [SEED, PRO, DIFFU] {
        let name = if origin == "env" {
            spec.variable
        } else {
            spec.managed
        };
        if let Some(path) = cmd.env.get(OsStr::new(name)) {
            return verify_source(
                Path::new(path),
                spec,
                origin != "external" && origin != "env",
            );
        }
    }
    Err(InstallerError::PathEscape)
}

fn verify_source(path: &Path, spec: Source, managed: bool) -> Result<(), InstallerError> {
    folder(path)?;
    let entry = path.join(spec.entry);
    no_links(&entry)?;
    if !entry.is_file() {
        return Err(InstallerError::EngineSourceMissing(spec.entry));
    }
    let root = path.canonicalize()?;
    if entry.canonicalize()?.parent() != Some(root.as_path()) {
        return Err(InstallerError::PathEscape);
    }
    if managed && tree_hash(&root)? != spec.tree {
        return Err(InstallerError::EngineSourceMissing(
            "source checksum mismatch",
        ));
    }
    Ok(())
}

fn tree_hash(root: &Path) -> Result<String, InstallerError> {
    // The pinned digest covers sorted UTF-8 relative paths, NUL separators and raw SHA-256 file digests.
    let mut pending = vec![root.to_owned()];
    let mut files = BTreeMap::new();
    let mut total = 0u64;
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            let meta = fs::symlink_metadata(&path)?;
            if is_link(&meta) || !path.canonicalize()?.starts_with(root) {
                return Err(InstallerError::PathEscape);
            }
            if meta.is_dir() {
                pending.push(path);
                continue;
            }
            total = total.saturating_add(meta.len());
            if !meta.is_file() || total > MAX_BYTES as u64 {
                return Err(InstallerError::PathEscape);
            }
            let relative = path
                .strip_prefix(root)
                .map_err(|_| InstallerError::PathEscape)?
                .to_string_lossy()
                .replace('\\', "/");
            files.insert(
                relative,
                ring::digest::digest(&ring::digest::SHA256, &fs::read(path)?),
            );
        }
    }
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    for (name, digest) in files {
        hash.update(name.as_bytes());
        hash.update(&[0]);
        hash.update(digest.as_ref());
    }
    Ok(hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn install_archive(
    target: &Path,
    spec: Source,
    bytes: &[u8],
    cancelled: &AtomicBool,
) -> Result<(), InstallerError> {
    if bytes.len() > MAX_BYTES || sha256_hex(bytes) != spec.archive {
        return Err(InstallerError::Download("source SHA-256 mismatch".into()));
    }
    no_links(target)?;
    let parent = target.parent().ok_or(InstallerError::PathEscape)?;
    fs::create_dir_all(parent)?;
    no_links(parent)?;
    let base = parent.canonicalize()?;
    let temp = tempfile::tempdir_in(&base)?;
    let root = temp.path().canonicalize()?;
    if root.parent() != Some(base.as_path()) {
        return Err(InstallerError::PathEscape);
    }
    let mut archive =
        zip::ZipArchive::new(io::Cursor::new(bytes)).map_err(|_| InstallerError::PathEscape)?;
    let mut remaining = MAX_BYTES as u64;
    let prefix = format!(
        "{}-{}/",
        spec.repo.split('/').next_back().unwrap(),
        spec.rev
    );
    for i in 0..archive.len() {
        if cancelled.load(Ordering::Acquire) {
            return Err(InstallerError::Cancelled);
        }
        let file = archive
            .by_index(i)
            .map_err(|_| InstallerError::PathEscape)?;
        let name = file.name().map_err(|_| InstallerError::PathEscape)?;
        let relative = name
            .strip_prefix(&prefix)
            .ok_or(InstallerError::PathEscape)?;
        if file.is_symlink()
            || file.enclosed_name().is_none()
            || relative.contains(['\\', ':', '\0'])
            || relative.split('/').any(|p| p.ends_with(['.', ' ']))
            || relative.starts_with('/')
        {
            return Err(InstallerError::PathEscape);
        }
        if relative.is_empty() {
            continue;
        }
        let dest = root.join(relative);
        no_links(&dest)?;
        let dir = if file.is_dir() {
            dest.as_path()
        } else {
            dest.parent().ok_or(InstallerError::PathEscape)?
        };
        fs::create_dir_all(dir)?;
        no_links(dir)?;
        if !dir.canonicalize()?.starts_with(&root) {
            return Err(InstallerError::PathEscape);
        }
        if !file.is_dir() {
            remaining = remaining
                .checked_sub(file.size())
                .ok_or(InstallerError::PathEscape)?;
            let size = file.size();
            let mut out = File::create_new(&dest)?;
            if io::copy(&mut file.take(size + 1), &mut out)? != size {
                return Err(InstallerError::PathEscape);
            }
        }
    }
    verify_source(&root, spec, true)?;
    no_links(target)?;
    if target.try_exists()? || parent.canonicalize()? != base {
        return Err(InstallerError::PathEscape);
    }
    if cancelled.load(Ordering::Acquire) {
        return Err(InstallerError::Cancelled);
    }
    fs::rename(&root, target)?;
    verify_source(target, spec, true)
}

#[async_trait]
pub(super) trait SourceProvider: Send + Sync {
    async fn fetch(&self, repo: &str, rev: &str) -> Result<Vec<u8>, InstallerError>;
}

pub(super) struct GithubSource;

#[async_trait]
impl SourceProvider for GithubSource {
    async fn fetch(&self, repo: &str, rev: &str) -> Result<Vec<u8>, InstallerError> {
        let failure = |e: reqwest::Error| InstallerError::Download(e.without_url().to_string());
        let client = reqwest::Client::builder()
            .https_only(true)
            .timeout(Duration::from_secs(120))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.previous().len() < 4
                    && attempt.url().scheme() == "https"
                    && matches!(
                        attempt.url().host_str(),
                        Some("github.com" | "codeload.github.com")
                    )
                {
                    attempt.follow()
                } else {
                    attempt.error("invalid source redirect")
                }
            }))
            .build()
            .map_err(failure)?;
        let mut response = client
            .get(format!("https://github.com/{repo}/archive/{rev}.zip"))
            .send()
            .await
            .map_err(failure)?
            .error_for_status()
            .map_err(failure)?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(failure)? {
            if bytes.len() + chunk.len() > MAX_BYTES {
                return Err(InstallerError::Download("source archive too large".into()));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn archive(spec: Source, name: &str) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        let prefix = spec.repo.split('/').next_back().unwrap();
        zip.start_file(
            format!("{prefix}-{}/{name}", spec.rev),
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(b"fixture").unwrap();
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn pinned_sources_and_zip_slip() {
        for mut spec in [SEED, PRO, DIFFU] {
            let tmp = tempfile::tempdir().unwrap();
            let target = tmp.path().join(spec.id).join(spec.rev);
            let bytes = archive(spec, spec.entry);
            assert!(install_archive(&target, spec, &bytes, &AtomicBool::new(false)).is_err());
            let expected = tmp.path().join("expected");
            fs::create_dir(&expected).unwrap();
            fs::write(expected.join(spec.entry), b"fixture").unwrap();
            spec.tree = Box::leak(
                tree_hash(&expected.canonicalize().unwrap())
                    .unwrap()
                    .into_boxed_str(),
            );
            for name in [
                "../escape",
                "/escape",
                "C:/escape",
                "src/../escape",
                r"..\escape",
            ] {
                let bad = archive(spec, name);
                spec.archive = Box::leak(sha256_hex(&bad).into_boxed_str());
                assert!(matches!(
                    install_archive(&target, spec, &bad, &AtomicBool::new(false)),
                    Err(InstallerError::PathEscape)
                ));
                assert!(!target.exists());
            }
            spec.archive = Box::leak(sha256_hex(&bytes).into_boxed_str());
            assert!(matches!(
                install_archive(&target, spec, &bytes, &AtomicBool::new(true)),
                Err(InstallerError::Cancelled)
            ));
            assert!(!target.exists());
            install_archive(&target, spec, &bytes, &AtomicBool::new(false)).unwrap();
            fs::write(target.join("unexpected.py"), b"extra").unwrap();
            assert!(verify_source(&target, spec, true).is_err());
        }
    }

    #[test]
    fn only_apple_diffueraser_requires_a_managed_source() {
        let mut fixture = crate::installer::tests::fixture(false);
        let installer = &mut fixture.installer;
        let id = crate::pipeline::WATERMARK_DIFFUERASER_ENGINE_ID;
        assert!(installer.source_spec(id).is_none());
        assert!(installer
            .path_view(id)
            .unwrap()
            .unwrap()
            .source_dir
            .is_none());
        installer.catalog = EngineCatalog::for_backend(ComputeBackend::AppleMps).unwrap();
        let view = installer.path_view(id).unwrap().unwrap();
        let path = installer
            .data_dir()
            .join("sources/diffueraser")
            .join(DIFFU_REV);
        assert_eq!(view.source_dir.as_deref(), Some(path.as_path()));
        assert!(view.source_missing);
        assert!(view.managed());
        for settings in [
            EnginePaths {
                custom_root: Some(path.clone()),
                ..Default::default()
            },
            EnginePaths {
                external_source_dir: Some(path.clone()),
                ..Default::default()
            },
        ] {
            assert!(matches!(
                installer.save_paths(id, settings),
                Err(InstallerError::PathEscape)
            ));
        }
        fs::create_dir_all(&path).unwrap();
        assert!(installer
            .save_paths(
                id,
                EnginePaths {
                    custom_model_dir: Some(path),
                    ..Default::default()
                }
            )
            .is_err());
        assert!(installer.path_view(id).unwrap().unwrap().error.is_some());
    }

    #[test]
    fn diffueraser_source_archive_and_tree_are_pinned() {
        let Some(dir) = std::env::var_os("HINOMO_TEST_ARCHIVES") else {
            return;
        };
        let archive = PathBuf::from(dir).join(format!("{DIFFU_REV}.zip"));
        if !archive.exists() && std::env::var_os("HINOMO_STRICT_TESTS").is_none() {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join(DIFFU.id).join(DIFFU_REV);
        let bytes = fs::read(archive).unwrap();
        install_archive(&target, DIFFU, &bytes, &AtomicBool::new(false)).unwrap();
        verify_source(&target, DIFFU, true).unwrap();
        fs::write(
            target.join("diffueraser/diffueraser.py"),
            b"unexpected edit",
        )
        .unwrap();
        assert!(verify_source(&target, DIFFU, true).is_err());
    }

    #[test]
    fn apple_model_selection_preserves_external_files_and_allows_default() {
        let mut fixture = crate::installer::tests::fixture(false);
        let installer = &mut fixture.installer;
        installer.catalog = EngineCatalog::for_backend(ComputeBackend::AppleMps).unwrap();
        let data = installer.data_dir();
        for id in [
            "upscale-seedvr2-3b",
            "watermark-propainterx",
            "watermark-diffueraser",
        ] {
            let default = data.join("models").join(id);
            let external = data.join("external").join(id);
            fs::create_dir_all(&default).unwrap();
            fs::create_dir_all(&external).unwrap();
            let file = external.join(if id == "upscale-seedvr2-3b" {
                "ema_vae_fp16.safetensors"
            } else {
                "ProPainter.pth"
            });
            fs::write(&file, b"owned by user").unwrap();
            let choose = |path| EnginePaths {
                custom_model_dir: Some(path),
                ..Default::default()
            };
            installer.save_paths(id, choose(external.clone())).unwrap();
            assert_eq!(installer.saved_model(id).unwrap(), Some(external.clone()));
            assert!(matches!(
                installer.clear_managed_weights(id),
                Err(InstallerError::UnmanagedWeights)
            ));
            installer
                .save_paths(id, choose(default.canonicalize().unwrap()))
                .unwrap();
            assert_eq!(installer.saved_model(id).unwrap(), None);
            installer.protect_external(&default).unwrap();
            assert_eq!(fs::read(&file).unwrap(), b"owned by user");
        }
    }

    #[test]
    fn apple_rejects_external_paths_overlapping_managed_models_before_save() {
        let mut fixture = crate::installer::tests::fixture(false);
        let installer = &mut fixture.installer;
        installer.catalog = EngineCatalog::for_backend(ComputeBackend::AppleMps).unwrap();
        let data = installer.data_dir();
        let models = data.join("models");
        let other = models.join("mosaic-kukkiri-kiyo-v4/kiyo-v4");
        let external = data.join("external");
        fs::create_dir_all(&other).unwrap();
        fs::create_dir(&external).unwrap();
        let id = "upscale-seedvr2-3b";
        let choose = |path| EnginePaths {
            custom_model_dir: Some(path),
            ..Default::default()
        };
        installer.save_paths(id, choose(external.clone())).unwrap();
        for path in [
            data.to_owned(),
            models.clone(),
            other.clone(),
            models.join(id).join("sub"),
        ] {
            fs::create_dir_all(&path).unwrap();
            assert!(matches!(
                installer.save_paths(id, choose(path)),
                Err(InstallerError::PathOverlap(..))
            ));
        }
        fs::write(other.join(SEED.entry), b"fixture").unwrap();
        assert!(matches!(
            installer.save_paths(
                id,
                EnginePaths {
                    external_source_dir: Some(other.clone()),
                    ..Default::default()
                }
            ),
            Err(InstallerError::PathOverlap(..))
        ));
        assert_eq!(installer.saved_model(id).unwrap(), Some(external));
        installer.protect_external(&other).unwrap();

        // A selection saved by an older build stays protected until explicitly reset.
        write_json_atomically(
            &data.join("state/engine-paths.json"),
            &serde_json::json!({(id): choose(models)}),
        )
        .unwrap();
        assert!(installer.protect_external(&other).is_err());
        installer.save_paths(id, EnginePaths::default()).unwrap();
        installer.protect_external(&other).unwrap();
    }

    #[test]
    fn path_priority_and_portability() {
        let tmp = tempfile::tempdir().unwrap();
        let id = "upscale-seedvr2-3b";
        let data = tmp.path();
        let ui = EnginePaths {
            external_source_dir: Some(data.into()),
            ..Default::default()
        };
        fs::write(data.join(SEED.entry), "").unwrap();
        let view = PathView::resolve(data, id, ui.clone(), Some(data.join("missing")));
        assert_eq!(view.env_override, Some(SEED.variable));
        assert!(matches!(
            view.check(SEED),
            Err(InstallerError::InvalidOverride(..))
        ));
        PathView::resolve(data, id, ui, None).check(SEED).unwrap();
        let other = data.join("portable");
        let view = PathView::resolve(
            &other,
            id,
            EnginePaths {
                custom_root: Some(data.into()),
                ..Default::default()
            },
            None,
        );
        assert_eq!(
            view.source_dir.unwrap(),
            data.join("sources/seedvr2").join(SEED.rev)
        );
        assert_eq!(
            view.default_source_dir.unwrap(),
            other.join("sources/seedvr2").join(SEED.rev)
        );
    }
}
