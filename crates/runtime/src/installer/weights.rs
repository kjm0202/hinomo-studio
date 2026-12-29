use super::*;
use std::sync::OnceLock;

const LTX: &str = "mosaic-kukkiri-kiyo-ltx-v12";
const V4: &str = "mosaic-kukkiri-kiyo-v4";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeightsState {
    Unknown,
    Missing,
    Partial,
    Ready,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineFolderKind {
    Runtime,
    Weights,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WeightsStatus {
    pub weights_status: WeightsState,
    pub weights_managed: bool,
    pub estimated_weights_gb: Option<f64>,
    pub weights_ready: bool,
    pub weights_bytes: u64,
    pub weights_path: Option<PathBuf>,
    pub weights_note: String,
}

fn model_bytes(path: &Path, depth: u8) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if is_link(&meta) {
        return 0;
    }
    if meta.is_file() {
        return match path.extension().and_then(OsStr::to_str) {
            Some(
                "pth" | "pt" | "safetensors" | "bin" | "ckpt" | "onnx" | "jit" | "torchscript",
            ) => meta.len(),
            _ => 0,
        };
    }
    if depth == 0 {
        return 0;
    }
    fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| model_bytes(&entry.path(), depth - 1))
        .sum()
}

fn cached_speech_model(repo: &str) -> Option<WeightsStatus> {
    let hub = std::env::var_os("HF_HUB_CACHE")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HF_HOME").map(|p| PathBuf::from(p).join("hub")))
        .or_else(|| std::env::home_dir().map(|p| p.join(".cache/huggingface/hub")))?;
    let root = hub.join(repo);
    let revision = fs::read_to_string(root.join("refs/main")).ok()?;
    let rev = revision.trim();
    if rev.is_empty() || !rev.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let model = root.join("snapshots").join(rev).join("model.bin");
    let actual = model.canonicalize().ok()?;
    let metadata = actual.metadata().ok()?;
    if !actual.starts_with(root.canonicalize().ok()?)
        || !metadata.is_file()
        || metadata.len() < 1024
    {
        return None;
    }
    Some(WeightsStatus {
        weights_status: WeightsState::Ready,
        weights_managed: false,
        estimated_weights_gb: None,
        weights_ready: true,
        weights_bytes: metadata.len(),
        weights_path: Some(model),
        weights_note: "Cached speech model found (alignment models unchecked)".into(),
    })
}

fn weight_digest(path: &Path) -> io::Result<String> {
    use std::io::Read;
    let mut file = File::open(path)?;
    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buffer = vec![0; 1024 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(hash
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn missing_weights(note: &str) -> WeightsStatus {
    WeightsStatus {
        weights_status: WeightsState::Missing,
        weights_managed: false,
        estimated_weights_gb: None,
        weights_ready: false,
        weights_bytes: 0,
        weights_path: None,
        weights_note: note.into(),
    }
}

pub(super) fn check_weight_set(
    root: &Path,
    required: &[(&str, Option<&str>)],
    variant: &str,
) -> WeightsStatus {
    let mut status = missing_weights("Missing model files");
    let mut missing = Vec::new();
    for &(name, _) in required {
        let size = model_bytes(&root.join(name), 0);
        status.weights_bytes += size;
        if size < 1024 {
            missing.push(name);
        }
    }
    if status.weights_bytes > 0 {
        status.weights_path = Some(root.to_owned());
        status.weights_status = WeightsState::Partial;
    }
    if !missing.is_empty() {
        status.weights_note = format!("{variant}: missing or undersized: {}", missing.join(", "));
        return status;
    }
    for &(name, digest) in required {
        if let Some(expected) = digest {
            if weight_digest(&root.join(name)).ok().as_deref() != Some(expected) {
                status.weights_note = format!("{variant}: invalid checksum: {name}");
                return status;
            }
        }
    }
    status.weights_status = WeightsState::Ready;
    status.weights_ready = true;
    status.weights_note = format!("{variant}: required files present");
    status
}

pub(super) fn upscale_status(
    root: &Path,
    variants: &[&str],
    manifest: &serde_json::Value,
) -> WeightsStatus {
    let mut best = missing_weights("No matching weights");
    for &variant in variants {
        let Some(files) = manifest[variant].as_object() else {
            continue;
        };
        let required: Vec<_> = files
            .iter()
            .map(|(name, digest)| (name.as_str(), digest.as_str()))
            .collect();
        let status = check_weight_set(root, &required, variant);
        if status.weights_ready {
            return status;
        }
        if best.weights_bytes == 0 || status.weights_bytes > best.weights_bytes {
            best = status;
        }
    }
    best
}

fn diffueraser_weights(root: &Path) -> Option<u64> {
    sources::no_links(root).ok()?;
    if !root.join("model_index.json").is_file() {
        return None;
    }
    let mut pending = vec![root.to_owned()];
    let mut bytes = 0u64;
    while let Some(dir) = pending.pop() {
        for item in fs::read_dir(dir).ok()? {
            let path = item.ok()?.path();
            let metadata = fs::symlink_metadata(&path).ok()?;
            if is_link(&metadata) {
                return None;
            }
            let extension = path
                .extension()
                .and_then(OsStr::to_str)
                .unwrap_or_default()
                .to_ascii_lowercase();
            if matches!(extension.as_str(), "py" | "pyc" | "pyd" | "so" | "dll") {
                return None;
            }
            if metadata.is_dir() {
                pending.push(path);
            } else if metadata.is_file() && extension == "safetensors" {
                bytes = bytes.saturating_add(metadata.len());
            }
        }
    }
    (bytes >= 1024).then_some(bytes)
}

pub fn local_weights_status(data_dir: &Path, engine_id: &str) -> WeightsStatus {
    engine_weights_status(data_dir, Path::new("engines"), engine_id)
}

fn variants(id: &str) -> &'static [&'static str] {
    match id {
        "upscale-flashvsr-plus" => &["flash-turbo", "flash-base"],
        "upscale-seedvr2-3b" => &["seed-3b-fp8", "seed-3b-fp16"],
        "upscale-seedvr2-7b" => &["seed-7b-fp8", "seed-7b-fp16"],
        "upscale-tspan" => &["upscale-tspan"],
        "watermark-propainterx" => &["watermark-propainterx"],
        _ => &[],
    }
}

fn managed_files(id: &str, dir: &Path) -> Result<Vec<(PathBuf, u64)>, InstallerError> {
    let manifest: serde_json::Value =
        serde_json::from_str(include_str!("../../../../engines/sdk/upscale_weights.json"))
            .expect("embedded weight manifest");
    let mut names = std::collections::BTreeSet::new();
    for &variant in variants(id) {
        names.extend(
            manifest[variant]
                .as_object()
                .expect("weight variant")
                .keys(),
        );
    }
    let mut files = Vec::new();
    for name in names {
        let path = dir.join(name);
        sources::no_links(&path)?;
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() && !is_link(&meta) => files.push((path, meta.len())),
            Ok(_) => return Err(InstallerError::PathEscape),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(files)
}

fn existing_weights(engine_id: &str, root: &Path, view: Option<&PathView>) -> WeightsStatus {
    let variants = variants(engine_id);
    if !variants.is_empty() && engine_id != "watermark-propainterx" {
        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../../../../engines/sdk/upscale_weights.json"))
                .expect("embedded weight manifest");
        if engine_id == "upscale-tspan" {
            for scale in [2, 4] {
                let name = format!("tspan_{scale}x.pth");
                if root.join(&name).is_file() {
                    let Some(digest) = manifest[engine_id][&name].as_str() else {
                        return missing_weights("Missing TSPAN SHA-256 checksum");
                    };
                    return check_weight_set(
                        root,
                        &[(&name, Some(digest))],
                        &format!("TSPAN {scale}x"),
                    );
                }
            }
            return missing_weights("No official TSPAN weights detected");
        }
        return upscale_status(root, variants, &manifest);
    }
    match engine_id {
        "watermark-propainterx" => {
            let view = view.unwrap();
            let status = propainter_weights(root);
            if status.weights_ready || view.settings.custom_model_dir.is_some() {
                return status;
            }
            let checkout = view.source_dir.as_ref().unwrap();
            let local = propainter_weights(&checkout.join("weights"));
            return if local.weights_ready || status.weights_bytes == 0 {
                local
            } else {
                status
            };
        }
        "watermark-lama" => {
            if let Some(torch) = std::env::var_os("TORCH_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::home_dir().map(|p| p.join(".cache/torch")))
            {
                return check_weight_set(
                    &torch.join("hub/checkpoints"),
                    &[("big-lama.pt", None)],
                    "LaMa",
                );
            }
        }
        "watermark-diffueraser" => {
            if let Some(bytes) = diffueraser_weights(root) {
                return WeightsStatus {
                    weights_status: WeightsState::Ready,
                    weights_managed: false,
                    estimated_weights_gb: None,
                    weights_ready: true,
                    weights_bytes: bytes,
                    weights_path: Some(root.to_owned()),
                    weights_note: "Diffusers model index and weights found (integrity unchecked)"
                        .into(),
                };
            }
            let bytes = model_bytes(root, 8);
            if bytes > 0 {
                return WeightsStatus {
                    weights_status: WeightsState::Partial,
                    weights_bytes: bytes,
                    weights_path: Some(root.to_owned()),
                    ..missing_weights("Incomplete or invalid Diffusers model")
                };
            }
        }
        "stt-whisperx" | "stt-kotoba-whisper" => {
            let repo = if engine_id == "stt-whisperx" {
                "models--Systran--faster-whisper-large-v3"
            } else {
                "models--kotoba-tech--kotoba-whisper-v2.0-faster"
            };
            if let Some(status) = cached_speech_model(repo) {
                return status;
            }
        }
        _ => {
            return unknown_weights("Engine-managed weights or external SDK; readiness unverified")
        }
    }
    missing_weights("No complete local model detected")
}

pub(super) fn propainter_weights(root: &Path) -> WeightsStatus {
    let manifest =
        serde_json::from_str(include_str!("../../../../engines/sdk/upscale_weights.json"))
            .expect("embedded weight manifest");
    let nested = root.join("weights");
    upscale_status(
        if nested.is_dir() { &nested } else { root },
        &["watermark-propainterx"],
        &manifest,
    )
}

fn unknown_weights(note: &str) -> WeightsStatus {
    WeightsStatus {
        weights_status: WeightsState::Unknown,
        ..missing_weights(note)
    }
}

fn estimate(id: &str) -> Option<f64> {
    static CATALOG: OnceLock<EngineCatalog> = OnceLock::new();
    let catalog =
        CATALOG.get_or_init(|| EngineCatalog::builtin().expect("embedded engine catalog"));
    let value = catalog.get(id)?.default_params.get("weights_download_gb")?;
    value
        .as_float()
        .or_else(|| value.as_integer().map(|n| n as f64))
}

fn env_dir(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

fn hubs(root: &Path) -> [(Option<PathBuf>, bool); 4] {
    [
        (env_dir("HF_HUB_CACHE"), false),
        (env_dir("HF_HOME").map(|p| p.join("hub")), false),
        (Some(root.join("hf-cache")), true),
        (
            std::env::home_dir().map(|p| p.join(".cache/huggingface/hub")),
            false,
        ),
    ]
}

fn candidate_repo(name: &str, id: &str) -> bool {
    let Some((_, repo)) = name
        .strip_prefix("models--")
        .and_then(|name| name.split_once("--"))
    else {
        return false;
    };
    let mut parts = repo.split(['-', '_']);
    parts.clone().any(|p| p == "kiyo") && parts.any(|p| p == if id == LTX { "ltx" } else { "v4" })
}

fn is_incomplete(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().ends_with(".incomplete"))
}

fn is_weight_file(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "safetensors" | "bin" | "pt" | "pth" | "onnx" | "gguf"
    )
}

#[derive(Default)]
struct Contents {
    weight_bytes: u64,
    incomplete: bool,
}

fn inspect_hub(root: &Path) -> Result<Contents, InstallerError> {
    sources::no_links(root)?;
    let mut contents = Contents::default();
    let mut pending = vec![root.to_owned()];
    let snapshots = root.join("snapshots");
    let blobs = root.join("blobs");
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            let meta = fs::symlink_metadata(&path)?;
            if is_link(&meta) {
                // HF snapshot links refer to blobs already counted in this repository.
                if !path.starts_with(&snapshots) || !meta.file_type().is_symlink() {
                    return Err(InstallerError::PathEscape);
                }
                sources::no_links(&blobs)?;
                let target = path
                    .canonicalize()
                    .map_err(|_| InstallerError::PathEscape)?;
                if !target.starts_with(blobs.canonicalize()?) || !target.is_file() {
                    return Err(InstallerError::PathEscape);
                }
            } else if meta.is_dir() {
                pending.push(path);
            } else if meta.is_file() {
                let incomplete = is_incomplete(&path);
                contents.incomplete |= incomplete;
                if is_weight_file(&path) || incomplete || path.starts_with(&blobs) {
                    contents.weight_bytes = contents.weight_bytes.saturating_add(meta.len());
                }
            } else {
                return Err(InstallerError::PathEscape);
            }
        }
    }
    Ok(contents)
}

fn kukkiri_weights(root: &Path, id: &str) -> Result<WeightsStatus, InstallerError> {
    for (hub, managed) in hubs(root) {
        let Some(hub) = hub else { continue };
        if !hub.is_absolute() {
            continue;
        }
        if managed {
            sources::no_links(&hub)?;
        }
        let entries = match fs::read_dir(&hub) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        let mut repos = Vec::new();
        let mut has_repos = false;
        let mut direct_model = false;
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if !name.starts_with("models--") {
                if managed {
                    direct_model |= matches!(name.as_str(), "snapshots" | "blobs")
                        || is_incomplete(&entry.path())
                        || is_weight_file(&entry.path());
                }
                continue;
            }
            has_repos = true;
            if candidate_repo(&name, id) {
                let meta = fs::symlink_metadata(entry.path())?;
                if is_link(&meta) {
                    if managed {
                        return Err(InstallerError::PathEscape);
                    }
                } else if meta.is_dir() {
                    repos.push(entry.path());
                }
            }
        }
        repos.sort();
        if direct_model && !has_repos {
            repos.push(hub);
        }
        if let Some(repo) = repos.into_iter().next() {
            let info = inspect_hub(&repo)?;
            // The pinned CLI has no bundled HF repository and required-file manifest.
            return Ok(WeightsStatus {
                weights_status: WeightsState::Partial,
                weights_ready: false,
                weights_managed: false,
                weights_bytes: info.weight_bytes,
                weights_path: Some(repo),
                weights_note: if info.incomplete {
                    "Incomplete model download"
                } else {
                    "Cached model identity and completeness unverified"
                }
                .into(),
                estimated_weights_gb: None,
            });
        }
    }
    Ok(missing_weights("No matching cached model detected"))
}

fn verify_managed(root: &Path, path: &Path) -> Result<(), InstallerError> {
    sources::no_links(path)?;
    if !path.starts_with(root) || !path.is_dir() {
        return Err(InstallerError::PathEscape);
    }
    let actual = path.canonicalize()?;
    if !actual.starts_with(root.canonicalize()?) {
        return Err(InstallerError::PathEscape);
    }
    for shared in hubs(root)
        .into_iter()
        .filter_map(|(p, managed)| if managed { None } else { p })
        .chain(env_dir("TORCH_HOME"))
        .chain(std::env::home_dir().map(|home| home.join(".cache/torch")))
    {
        if shared
            .canonicalize()
            .is_ok_and(|p| p.starts_with(&actual) || actual.starts_with(&p))
        {
            return Err(InstallerError::UnmanagedWeights);
        }
    }
    Ok(())
}

struct DetectedWeights {
    status: WeightsStatus,
    files: Vec<(PathBuf, u64)>,
}

fn detect(data: &Path, engines: &Path, id: &str) -> Result<DetectedWeights, InstallerError> {
    let root = data.join("models").join(id);
    let mut files = Vec::new();
    let status = match id {
        LTX | V4 => kukkiri_weights(&root, id)?,
        "watermark-diffueraser"
        | "watermark-propainterx"
        | "upscale-seedvr2-3b"
        | "upscale-seedvr2-7b"
        | "upscale-tspan"
        | "upscale-flashvsr-plus" => {
            let view = sources::paths(data, engines, id)?;
            sources::no_links(&view.model_dir)?;
            if id == "watermark-propainterx" {
                sources::no_links(&view.model_dir.join("weights"))?;
            }
            let mut status = existing_weights(id, &view.model_dir, Some(&view));
            if !variants(id).is_empty()
                && view.settings.custom_model_dir.is_none()
                && view.model_dir == root
            {
                let dir = if id == "watermark-propainterx" && root.join("weights").is_dir() {
                    root.join("weights")
                } else {
                    root.clone()
                };
                if dir.is_dir() && status.weights_path.as_ref().is_none_or(|p| *p == dir) {
                    match verify_managed(&root, &dir) {
                        Ok(()) => files = managed_files(id, &dir)?,
                        Err(InstallerError::UnmanagedWeights) => (),
                        Err(e) => return Err(e),
                    }
                    if !files.is_empty() {
                        status.weights_managed = true;
                        status.weights_path = Some(dir);
                        status.weights_bytes = files.iter().map(|(_, size)| *size).sum();
                        if !status.weights_ready {
                            status.weights_status = WeightsState::Partial;
                        }
                    }
                }
            }
            status
        }
        _ => existing_weights(id, &root, None),
    };
    Ok(DetectedWeights { status, files })
}

pub fn engine_weights_status(data_dir: &Path, engines: &Path, engine_id: &str) -> WeightsStatus {
    let mut status = detect(data_dir, engines, engine_id)
        .map(|result| result.status)
        .unwrap_or_else(|_| unknown_weights("Model path or cache could not be verified"));
    status.estimated_weights_gb = estimate(engine_id);
    status
}

impl EngineInstaller {
    pub fn clear_managed_weights(&self, engine_id: &str) -> Result<u64, InstallerError> {
        let entry = self.entry(engine_id)?;
        if entry.byob {
            return Err(InstallerError::UnmanagedWeights);
        }
        let _locks = self.lock_installation(engine_id)?;
        let DetectedWeights { status, files } =
            detect(self.data_dir(), &self.engines_root, engine_id)?;
        if !status.weights_managed {
            return Err(InstallerError::UnmanagedWeights);
        }
        let path = status
            .weights_path
            .ok_or(InstallerError::UnmanagedWeights)?;
        let root = self.data_dir().join("models").join(engine_id);
        self.protect_external(&path)?;
        verify_managed(&root, &path)?;
        let mut bytes = 0;
        let mut dirs = std::collections::BTreeSet::new();
        for (file, size) in files {
            sources::no_links(&file)?;
            fs::remove_file(&file)?;
            bytes += size;
            dirs.extend(
                file.ancestors()
                    .skip(1)
                    .take_while(|dir| dir.starts_with(&path))
                    .map(Path::to_owned),
            );
        }
        for dir in dirs.into_iter().rev() {
            sources::no_links(&dir)?;
            if fs::read_dir(&dir)?.next().is_none() {
                match fs::remove_dir(dir) {
                    Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty => (),
                    result => result?,
                }
            }
        }
        Ok(bytes)
    }

    pub fn resolve_engine_folder(
        &self,
        engine_id: &str,
        target: EngineFolderKind,
    ) -> Result<PathBuf, InstallerError> {
        let entry = self.entry(engine_id)?;
        if entry.byob {
            return Err(InstallerError::ByobNotPython);
        }
        let path = match target {
            EngineFolderKind::Runtime => {
                let directory = self.envs_root().join(engine_id);
                if !directory.try_exists()? {
                    return Err(InstallerError::NotInstalled);
                }
                self.verify_owned(&directory)?;
                directory
            }
            EngineFolderKind::Weights => {
                let mut path = detect(self.data_dir(), &self.engines_root, engine_id)?
                    .status
                    .weights_path
                    .ok_or(InstallerError::NotInstalled)?;
                if path.is_file() {
                    path.pop();
                }
                sources::no_links(&path)?;
                path
            }
        };
        if !path.is_dir() {
            return Err(InstallerError::NotInstalled);
        }
        Ok(simplified(path.canonicalize()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::installer::tests::{fixture, make_directory_link};

    fn write(path: &Path, contents: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    #[test]
    fn hf_discovery_ownership_and_deletion() {
        const CHILD: &str = "HINOMO_HF_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let home = tempfile::tempdir().unwrap();
            let output = hinomo_core::background_command(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "installer::weights::tests::hf_discovery_ownership_and_deletion",
                    "--nocapture",
                ])
                .env(CHILD, home.path())
                .env("HOME", home.path())
                .env("USERPROFILE", home.path())
                .env("HF_HOME", home.path().join("hf-home"))
                .env("HF_HUB_CACHE", home.path().join("shared"))
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "{stdout}\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }
        let f = fixture(true);
        let installer = &f.installer;
        let data = installer.data_dir();
        let status = || local_weights_status(data, LTX);
        let managed = data.join("models").join(LTX).join("hf-cache");
        let repo = managed.join("models--test--kiyo-ltx-v1.2");
        let snapshot = "snapshots/abc/model.safetensors";
        let home_dir = env_dir(CHILD).unwrap();
        let shared = home_dir.join("shared");
        assert_eq!(env_dir("HF_HUB_CACHE"), Some(shared.clone()));
        assert_eq!(env_dir("HF_HOME"), Some(home_dir.join("hf-home")));
        write(
            &shared.join("models--unrelated--other").join(snapshot),
            b"unrelated",
        );
        let v4 = shared.join("models--test--kukkiri-kiyo-v4");
        write(&v4.join("snapshots/rev/net.pth"), b"v4");
        assert_eq!(
            local_weights_status(data, V4).weights_status,
            WeightsState::Partial
        );
        assert_eq!(status().weights_status, WeightsState::Missing);
        assert_eq!(status().estimated_weights_gb, Some(17.0));
        write(&managed.join("model.incomplete"), b"first");
        assert_eq!(status().weights_status, WeightsState::Partial);
        assert_eq!(status().weights_bytes, 5);
        assert!(matches!(
            installer.clear_managed_weights(LTX),
            Err(InstallerError::UnmanagedWeights)
        ));
        assert_eq!(
            fs::read(managed.join("model.incomplete")).unwrap(),
            b"first"
        );
        let partial = repo.join("blobs/file.incomplete");
        write(&partial, b"partial");
        assert_eq!(status().weights_status, WeightsState::Partial);
        assert_eq!(status().weights_bytes, 7);
        write(&repo.join(snapshot), b"good");
        assert_eq!(status().weights_status, WeightsState::Partial);
        fs::remove_file(partial).unwrap();
        let cached = status();
        assert_eq!(cached.weights_status, WeightsState::Partial);
        assert!(!cached.weights_managed && !cached.weights_ready);
        assert_eq!(cached.estimated_weights_gb, Some(17.0));
        assert_eq!(cached.weights_bytes, 4);
        assert_eq!(
            installer
                .resolve_engine_folder(LTX, EngineFolderKind::Weights)
                .unwrap()
                .canonicalize()
                .unwrap(),
            repo.canonicalize().unwrap()
        );
        let lock = installer.lock_engine(LTX).unwrap();
        assert!(matches!(
            installer.clear_managed_weights(LTX),
            Err(InstallerError::Busy)
        ));
        drop(lock);
        let outside = data.join("external");
        write(&outside.join(snapshot), b"preserve");
        let link = repo.join("linked");
        make_directory_link(&link, &outside);
        assert!(!status().weights_managed);
        assert!(matches!(
            installer.clear_managed_weights(LTX),
            Err(InstallerError::PathEscape)
        ));
        assert!(matches!(
            installer.resolve_engine_folder(LTX, EngineFolderKind::Weights),
            Err(InstallerError::PathEscape)
        ));
        assert_eq!(fs::read(outside.join(snapshot)).unwrap(), b"preserve");
        #[cfg(windows)]
        fs::remove_dir(link).unwrap();
        #[cfg(unix)]
        fs::remove_file(link).unwrap();
        let sibling = managed.join("models--unrelated--another").join(snapshot);
        write(&sibling, b"other");
        assert!(installer.clear_managed_weights(LTX).is_err());
        assert_eq!(fs::read(repo.join(snapshot)).unwrap(), b"good");
        assert_eq!(fs::read(sibling).unwrap(), b"other");
        write(&repo.join("blobs/large"), &[0; 4096]);
        write(&repo.join("snapshots/rev/empty.bin"), &[]);
        assert_eq!(status().weights_status, WeightsState::Partial);
        let home = env_dir("HF_HOME")
            .unwrap()
            .join("hub/models--test--kiyo-ltx");
        write(&home.join(snapshot), b"home");
        assert_eq!(status().weights_path.as_ref(), Some(&home));
        let external = shared.join("models--test--kiyo-ltx");
        write(&external.join(snapshot), b"external");
        let found = status();
        assert!(!found.weights_ready && !found.weights_managed);
        assert_eq!(found.weights_bytes, 8);
        assert_eq!(found.weights_path.as_ref(), Some(&external));
        assert!(matches!(
            installer.clear_managed_weights(LTX),
            Err(InstallerError::UnmanagedWeights)
        ));
        assert_eq!(fs::read(external.join(snapshot)).unwrap(), b"external");
        assert_eq!(fs::read(home.join(snapshot)).unwrap(), b"home");
        assert_eq!(fs::read(repo.join("blobs/large")).unwrap(), vec![0; 4096]);
    }

    #[test]
    fn custom_model_is_readable_but_never_managed() {
        let f = fixture(false);
        let installer = &f.installer;
        let data = installer.data_dir();
        let id = "watermark-diffueraser";
        let external = data.join("custom");
        write(&external.join("model_index.json"), b"{}");
        write(&external.join("net.safetensors"), &[1; 2048]);
        installer
            .save_paths(
                id,
                EnginePaths {
                    custom_model_dir: Some(external.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
        let status = local_weights_status(data, id);
        assert!(status.weights_ready && !status.weights_managed);
        assert_eq!(
            installer
                .resolve_engine_folder(id, EngineFolderKind::Weights)
                .unwrap()
                .canonicalize()
                .unwrap(),
            external.canonicalize().unwrap()
        );
        assert!(matches!(
            installer.clear_managed_weights(id),
            Err(InstallerError::UnmanagedWeights)
        ));
        assert_eq!(
            fs::read(external.join("net.safetensors")).unwrap(),
            vec![1; 2048]
        );
        let _lock = installer.lock_engine("seedvr2").unwrap();
        assert!(matches!(
            installer.clear_managed_weights("upscale-seedvr2-3b"),
            Err(InstallerError::Busy)
        ));
    }

    #[test]
    fn manifest_cleanup_preserves_unrelated_files_and_counts_only_removed_bytes() {
        let f = fixture(false);
        let installer = &f.installer;
        for (id, files) in [
            ("upscale-tspan", &["tspan_2x.pth"][..]),
            (
                "upscale-flashvsr-plus",
                &[
                    "turbo/dit.safetensors",
                    "base/dit.safetensors",
                    "posi_prompt.pth",
                ],
            ),
            ("upscale-seedvr2-3b", &["ema_vae_fp16.safetensors"]),
            ("upscale-seedvr2-7b", &["ema_vae_fp16.safetensors"]),
            ("watermark-propainterx", &["weights/ProPainter.pth"]),
        ] {
            let root = installer.data_dir().join("models").join(id);
            let folder = root.join(files[0]).parent().unwrap().to_owned();
            let user_files = [
                "notes.txt",
                "user.safetensors",
                "other.tmp",
                "random.part",
                ".tspan-dl-backup01.part",
            ];
            let original = b"\x00preserve\xff";
            for name in user_files {
                write(&folder.join(name), original);
            }
            let unmanaged = local_weights_status(installer.data_dir(), id);
            assert!(!unmanaged.weights_managed, "{id}");
            assert_eq!(unmanaged.weights_bytes, 0);
            assert!(matches!(
                installer.clear_managed_weights(id),
                Err(InstallerError::UnmanagedWeights)
            ));
            for name in user_files {
                assert_eq!(fs::read(folder.join(name)).unwrap(), original);
            }
            for name in files {
                write(&root.join(name), b"official");
            }
            let displayed = local_weights_status(installer.data_dir(), id).weights_bytes;
            let bytes = installer.clear_managed_weights(id).unwrap();
            assert_eq!(displayed, bytes);
            assert_eq!(bytes, files.len() as u64 * 8, "{id}");
            for name in files {
                assert!(!root.join(name).exists());
            }
            for name in user_files {
                assert_eq!(fs::read(folder.join(name)).unwrap(), original);
            }
            assert!(!local_weights_status(installer.data_dir(), id).weights_managed);
        }
    }

    #[test]
    fn manual_diffueraser_is_never_deletable() {
        let f = fixture(false);
        let installer = &f.installer;
        let id = "watermark-diffueraser";
        let root = installer.data_dir().join("models").join(id);
        write(&root.join("model_index.json"), b"{}");
        write(&root.join("network.safetensors"), &[1; 2048]);
        assert!(!local_weights_status(installer.data_dir(), id).weights_managed);
        assert!(matches!(
            installer.clear_managed_weights(id),
            Err(InstallerError::UnmanagedWeights)
        ));
        assert_eq!(
            fs::read(root.join("network.safetensors")).unwrap(),
            vec![1; 2048]
        );
        assert_eq!(fs::read(root.join("model_index.json")).unwrap(), b"{}");
    }

    #[test]
    fn unrelated_and_incomplete_snapshots_cannot_prove_readiness() {
        let f = fixture(false);
        for id in [LTX, V4] {
            let data = f.installer.data_dir();
            let root = data.join("models").join(id).join("hf-cache");
            for (name, size) in [
                ("example--ltx-video-1.0", 8192),
                ("demo--kiyo-unrelated", 1),
                ("demo--kiyo-v4", 0),
                ("test--kiyo-ltx-v1.2", 8192),
            ] {
                let path = root.join(format!("models--{name}/snapshots/rev/model.bin"));
                write(&path, &vec![0; size]);
                let status = local_weights_status(data, id);
                assert!(
                    !status.weights_ready && status.weights_status != WeightsState::Ready,
                    "{name}"
                );
                assert!(!status.weights_managed);
                fs::remove_file(path).unwrap();
            }
        }
    }

    #[test]
    fn folder_requires_catalog_and_real_directory() {
        let f = fixture(false);
        let installer = &f.installer;
        assert!(matches!(
            installer.resolve_engine_folder("../", EngineFolderKind::Weights),
            Err(InstallerError::UnknownEngine(_))
        ));
        assert_eq!(
            local_weights_status(installer.data_dir(), "upscale-rtx-byob").weights_status,
            WeightsState::Unknown
        );
        let id = "upscale-tspan";
        let root = installer.data_dir().join("models").join(id);
        let external = installer.data_dir().join("external");
        write(&external.join("tspan_2x.pth"), &[1; 2048]);
        fs::create_dir_all(root.parent().unwrap()).unwrap();
        make_directory_link(&root, &external);
        assert!(!local_weights_status(installer.data_dir(), id).weights_managed);
        assert!(matches!(
            installer.clear_managed_weights(id),
            Err(InstallerError::PathEscape)
        ));
        assert_eq!(
            fs::read(external.join("tspan_2x.pth")).unwrap(),
            vec![1; 2048]
        );
    }
}
