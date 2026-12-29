use crate::supervisor::{is_link, SharedMediaTools};
use fs2::FileExt;
use hinomo_core::domain::{ClipRange, Stage, SubtitleOutputOptions};
use hinomo_media::{MediaError, MediaTools, NvencCodec};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

const PRIVATE_OWNER: &str = ".hinomo-private-session";
const ACTIVE_LOCK: &str = ".active";
const OWNER_CONTENT: &[u8] = b"hinomo-private-session-v1\n";

fn owned_session(path: &Path) -> io::Result<bool> {
    let marker = path.join(PRIVATE_OWNER);
    let metadata = match fs::symlink_metadata(&marker) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    Ok(metadata.is_file()
        && !is_link(&metadata)
        && metadata.len() == OWNER_CONTENT.len() as u64
        && fs::read(marker)? == OWNER_CONTENT)
}

fn lock_file(path: &Path) -> io::Result<File> {
    if fs::symlink_metadata(path).is_ok_and(|metadata| is_link(&metadata)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "linked lock file",
        ));
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

fn open_session_lock(path: &Path) -> io::Result<Option<File>> {
    let lock_path = path.join(ACTIVE_LOCK);
    let metadata = match fs::symlink_metadata(&lock_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || is_link(&metadata) {
        return Ok(None);
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(lock_path)
        .map(Some)
}

fn remove_session_entry(parent: &Path, entry: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(entry)?;
    if metadata.is_dir() && !is_link(&metadata) {
        let resolved = entry.canonicalize()?;
        if resolved.parent() != Some(parent) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "workspace entry escaped its parent",
            ));
        }
        return fs::remove_dir_all(&resolved);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if is_link(&metadata) && metadata.file_attributes() & 0x10 != 0 {
            return fs::remove_dir(entry);
        }
    }
    fs::remove_file(entry)
}

fn cleanup_owned_session(path: &Path, lock: File) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir()
        || is_link(&metadata)
        || path.canonicalize()? != path
        || !owned_session(path)?
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid private workspace",
        ));
    }

    // Retain the ownership marker and lock until every data entry has been removed.
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_name() == PRIVATE_OWNER || entry.file_name() == ACTIVE_LOCK {
            continue;
        }
        remove_session_entry(path, &entry.path())?;
    }
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_name() != PRIVATE_OWNER && entry.file_name() != ACTIVE_LOCK {
            return Err(io::Error::new(
                io::ErrorKind::DirectoryNotEmpty,
                "private workspace still contains data",
            ));
        }
    }

    fs::remove_file(path.join(PRIVATE_OWNER))?;
    drop(lock);
    let result = fs::remove_file(path.join(ACTIVE_LOCK)).and_then(|()| fs::remove_dir(path));
    if result.is_err()
        && path.canonicalize().is_ok_and(|resolved| resolved == path)
        && fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir() && !is_link(&metadata))
    {
        // A failure during control-file removal must also leave a discoverable owned session.
        let lock_path = path.join(ACTIVE_LOCK);
        if matches!(fs::symlink_metadata(&lock_path), Err(error) if error.kind() == io::ErrorKind::NotFound)
        {
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)?;
        }
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path.join(PRIVATE_OWNER))?
            .write_all(OWNER_CONTENT)?;
    }
    result
}

#[derive(Debug, Clone)]
pub struct PrivateWorkspaces {
    pub(crate) media_tools: SharedMediaTools,
    root: PathBuf,
}

impl PrivateWorkspaces {
    pub fn new(root: impl Into<PathBuf>) -> io::Result<Self> {
        let root = root.into();
        fs::create_dir_all(&root)?;
        if is_link(&fs::symlink_metadata(&root)?) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "linked private root",
            ));
        }
        Ok(Self {
            root: root.canonicalize()?,
            media_tools: SharedMediaTools::default(),
        })
    }

    fn guard(&self) -> io::Result<File> {
        if is_link(&fs::symlink_metadata(&self.root)?) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let lock = lock_file(&self.root.join(".workspace-lock"))?;
        FileExt::lock_exclusive(&lock)?;
        Ok(lock)
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub fn create(&self) -> io::Result<PrivateWorkspace> {
        let _guard = self.guard()?;
        let path = self.root.join(Uuid::new_v4().to_string());
        fs::create_dir(&path)?;
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path.join(ACTIVE_LOCK))?;
        FileExt::lock_exclusive(&lock)?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path.join(PRIVATE_OWNER))?
            .write_all(OWNER_CONTENT)?;
        Ok(PrivateWorkspace {
            manager: self.clone(),
            path,
            lock: Some(lock),
        })
    }

    fn acquire(&self, id: &str) -> io::Result<Option<RecoverySession>> {
        if !Uuid::parse_str(id).is_ok_and(|uuid| uuid.to_string() == id) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let path = self.root.join(id);
        let metadata = match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            result => result?,
        };
        if !metadata.is_dir()
            || is_link(&metadata)
            || path.canonicalize()? != path
            || !owned_session(&path)?
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let lock = open_session_lock(&path)?.ok_or(io::ErrorKind::InvalidData)?;
        FileExt::try_lock_exclusive(&lock)?;
        Ok(Some(RecoverySession {
            manager: self.clone(),
            path,
            lock,
        }))
    }

    pub fn recovery_session(&self, id: &str) -> io::Result<Option<RecoverySession>> {
        let _guard = self.guard()?;
        self.acquire(id)
    }

    fn scan(&self, cleanup: bool) -> io::Result<(usize, Vec<RecoveryInfo>)> {
        let _guard = self.guard()?;
        let mut removed = 0;
        let mut sessions = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            let id = entry?.file_name();
            let session = match self.acquire(&id.to_string_lossy()) {
                Ok(Some(session)) => session,
                Ok(None) => continue,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::InvalidInput
                            | io::ErrorKind::InvalidData
                            | io::ErrorKind::WouldBlock
                    ) || e.raw_os_error() == Some(33) =>
                {
                    continue
                }
                Err(e) => return Err(e),
            };
            let info = session.inspect()?;
            if info.checkpoint.is_some() {
                sessions.push(info);
            } else if cleanup {
                cleanup_owned_session(&session.path, session.lock)?;
                removed += 1;
            }
        }
        Ok((removed, sessions))
    }

    pub fn cleanup_orphans(&self) -> io::Result<usize> {
        Ok(self.scan(true)?.0)
    }

    pub fn recoverable_sessions(&self) -> io::Result<Vec<RecoveryInfo>> {
        Ok(self.scan(false)?.1)
    }
}

const CLEANUP_PENDING: u64 = 1;

pub struct RecoverySession {
    manager: PrivateWorkspaces,
    path: PathBuf,
    lock: File,
}

#[derive(Default)]
pub struct RecoveryInfo {
    pub session_id: String,
    pub total_bytes: u64,
    pub updated_epoch_s: u64,
    pub checkpoint: Option<KukkiriCheckpoint>,
}

pub enum RecoveryStage {
    Parts(PathBuf),
    Restored(PathBuf),
}

pub struct KukkiriCheckpoint {
    pub stage: RecoveryStage,
    pub contract: OutputContract,
    pub blocked: Option<&'static str>,
    pub source: PathBuf,
    pub clip_range: Option<ClipRange>,
    pub has_audio: bool,
    pub sensitivity: String,
    pub completed_parts: u32,
    pub total_parts: u32,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OutputContract {
    pub final_codec: NvencCodec,
    pub stage_order: Vec<Stage>,
    pub expected_stage_count: usize,
    pub completed_stage_count: usize,
    pub final_video_artifact: Option<PathBuf>,
    pub has_subtitle_pipeline: bool,
    pub completed_subtitles: Option<PathBuf>,
    pub subtitle_options: Option<SubtitleOutputOptions>,
}

impl Default for OutputContract {
    fn default() -> Self {
        Self {
            final_codec: NvencCodec::Hevc,
            stage_order: vec![Stage::MosaicRestoration],
            expected_stage_count: 1,
            completed_stage_count: 0,
            final_video_artifact: None,
            has_subtitle_pipeline: false,
            completed_subtitles: None,
            subtitle_options: None,
        }
    }
}

impl OutputContract {
    fn incomplete(&self) -> bool {
        let standalone = self.stage_order == [Stage::MosaicRestoration]
            && !self.has_subtitle_pipeline
            && self.expected_stage_count == 1;
        !standalone
            && (self.expected_stage_count != self.completed_stage_count
                || self.expected_stage_count
                    < self.stage_order.len() + usize::from(self.has_subtitle_pipeline)
                || self.final_video_artifact.is_none()
                || (self.has_subtitle_pipeline && self.subtitle_options.is_none()))
    }
}

fn session_file(root: &Path, relative: &Path) -> Option<PathBuf> {
    if !relative
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)))
    {
        return None;
    }
    let file = root.join(relative);
    let m = file.symlink_metadata().ok()?;
    (m.is_file() && !is_link(&m) && m.len() > 0 && file.canonicalize().ok()?.starts_with(root))
        .then_some(file)
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct RecoveryMeta {
    #[serde(flatten)]
    pub contract: OutputContract,
    original_source_media: PathBuf,
    clip_range: Option<ClipRange>,
    pub has_audio: bool,
    size: u64,
    mtime_ns: u64,
}

const META: &str = "recovery-meta.json";

fn mtime_ns(meta: &fs::Metadata) -> io::Result<u64> {
    meta.modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|t| t.as_nanos().try_into().ok())
        .ok_or(io::ErrorKind::InvalidData.into())
}

impl RecoveryMeta {
    pub fn capture(
        tools: &MediaTools,
        source: &Path,
        clip_range: Option<ClipRange>,
        contract: OutputContract,
    ) -> io::Result<Self> {
        let meta = source.metadata()?;
        let info = tools
            .probe(source)
            .map_err(|_| io::ErrorKind::InvalidData)?;
        Ok(Self {
            contract,
            original_source_media: source.canonicalize()?,
            clip_range,
            has_audio: !info.audio_codecs.is_empty(),
            size: meta.len(),
            mtime_ns: mtime_ns(&meta)?,
        })
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(dir.join(META))?;
        serde_json::to_writer(&mut file, self)?;
        file.sync_all()
    }

    pub fn complete(
        &mut self,
        root: &Path,
        video: &Path,
        subtitles: &impl serde::Serialize,
    ) -> io::Result<()> {
        let relative = video
            .strip_prefix(root)
            .map_err(|_| io::ErrorKind::InvalidData)?;
        session_file(root, relative).ok_or(io::ErrorKind::InvalidData)?;
        if self.contract.has_subtitle_pipeline {
            let path = PathBuf::from("completed-subtitles.json");
            let mut file = File::create_new(root.join(&path))?;
            serde_json::to_writer(&mut file, subtitles)?;
            file.sync_all()?;
            self.contract.completed_subtitles = Some(path);
        }
        self.contract.final_video_artifact = Some(relative.to_owned());
        self.contract.completed_stage_count = self.contract.expected_stage_count;
        let tmp = root.join("recovery-meta.tmp");
        let mut file = File::create_new(&tmp)?;
        serde_json::to_writer(&mut file, self)?;
        file.sync_all()?;
        drop(file);
        fs::rename(tmp, root.join(META))
    }

    pub(crate) fn valid(&self, private_root: &Path) -> bool {
        let path = &self.original_source_media;
        path.is_absolute()
            && path
                .canonicalize()
                .is_ok_and(|p| !p.starts_with(private_root))
            && path.metadata().is_ok_and(|m| {
                m.is_file() && m.len() == self.size && mtime_ns(&m).ok() == Some(self.mtime_ns)
            })
    }
}

fn read_json(path: &Path) -> Option<serde_json::Value> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || is_link(&meta) || meta.len() > 8 * 1024 * 1024 {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn checkpoint(dir: &Path, session: &Path, job_dir: Option<PathBuf>) -> Option<KukkiriCheckpoint> {
    let private_root = session.parent()?;
    let meta_path = [session.join(META), dir.join(META)]
        .into_iter()
        .find(|p| p.symlink_metadata().is_ok());
    let meta = match meta_path {
        Some(path) => {
            let meta: RecoveryMeta = serde_json::from_value(read_json(&path)?).ok()?;
            if !meta.valid(private_root) {
                return None;
            }
            Some(meta)
        }
        None => None,
    };
    let incomplete = "Private recovery blocked: the requested pipeline is incomplete";
    let Some(job_dir) = job_dir else {
        let meta = meta?;
        let contract = meta.contract;
        let final_video = contract
            .final_video_artifact
            .as_deref()
            .filter(|_| dir == session)
            .and_then(|relative| session_file(session, relative));
        let lower_stage = contract.final_video_artifact.is_some() && final_video.is_none();
        let video = final_video.or_else(|| session_file(dir, Path::new("restored.mp4")))?;
        let missing_subtitles = contract.has_subtitle_pipeline
            && contract
                .completed_subtitles
                .as_deref()
                .and_then(|p| session_file(session, p))
                .is_none();
        let blocked =
            (lower_stage || contract.incomplete() || missing_subtitles).then_some(incomplete);
        return Some(KukkiriCheckpoint {
            stage: RecoveryStage::Restored(video),
            contract,
            blocked,
            source: meta.original_source_media,
            clip_range: meta.clip_range,
            has_audio: meta.has_audio,
            sensitivity: "high".into(),
            completed_parts: 1,
            total_parts: 1,
        });
    };
    if is_link(&job_dir.symlink_metadata().ok()?) {
        return None;
    }
    let job = read_json(&job_dir.join("job.json"))?;
    let identity = &job["identity"];
    let config = identity.get("config").unwrap_or(&job["config"]);
    if !matches!(
        config["version"].as_str(),
        Some("ltx-v1.2" | "kiyo-ltx-v1.2")
    ) {
        return None;
    }
    let sensitivity = match config["sensitivity"].as_str()? {
        "normal" => "medium",
        other => other,
    };
    if !matches!(sensitivity, "low" | "medium" | "high") {
        return None;
    }
    let codec = config["codec"].as_str()?;
    if !matches!(codec, "h264" | "hevc" | "h265" | "av1") {
        return None;
    }
    let source = PathBuf::from(identity["source"].as_str()?);
    let total_parts = u32::try_from(job["parts"].as_array()?.len()).ok()?;
    let mut completed_parts = 0;
    for entry in fs::read_dir(&job_dir).ok()?.flatten() {
        let name = entry.file_name();
        let Some(index) = name
            .to_str()
            .and_then(|n| n.strip_prefix("part"))
            .and_then(|n| n.strip_suffix(".json"))
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        if index >= total_parts || name != std::ffi::OsStr::new(&format!("part{index:03}.json")) {
            continue;
        }
        let Some(part) = read_json(&entry.path()).filter(|p| p.is_object()) else {
            continue;
        };
        let Some(bytes) = part["output_bytes"].as_u64() else {
            continue;
        };
        if bytes == 0
            || !fs::symlink_metadata(entry.path().with_extension(codec))
                .is_ok_and(|m| !is_link(&m) && m.is_file() && m.len() == bytes)
        {
            continue;
        }
        if part["completed"] == false || part["status"] == "failed" {
            continue;
        }
        completed_parts += 1;
    }
    if completed_parts == 0 {
        return None;
    }
    let valid = source.is_absolute()
        && source.metadata().is_ok_and(|m| {
            m.is_file()
                && identity["size"].as_u64().is_none_or(|size| size == m.len())
                && identity["mtime"]
                    .as_u64()
                    .is_none_or(|time| modified_seconds(&m) == time)
        });
    if !valid {
        return None;
    }
    let prepared = source.canonicalize().ok()?;
    let (source, clip_range, has_audio, contract) = match meta {
        Some(meta) => {
            if prepared != meta.original_source_media.canonicalize().ok()?
                && !prepared.starts_with(session)
            {
                return None;
            }
            (
                meta.original_source_media,
                meta.clip_range,
                meta.has_audio,
                meta.contract,
            )
        }
        None if !prepared.starts_with(private_root) => {
            (prepared, None, false, OutputContract::default())
        }
        None => return None,
    };
    Some(KukkiriCheckpoint {
        stage: RecoveryStage::Parts(job_dir),
        blocked: (contract.final_video_artifact.is_some() || contract.incomplete())
            .then_some(incomplete),
        contract,
        source,
        clip_range,
        has_audio,
        sensitivity: sensitivity.into(),
        completed_parts,
        total_parts,
    })
}

fn modified_seconds(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |t| t.as_secs())
}

impl RecoverySession {
    pub(crate) fn prepare_parts(&self, meta: &RecoveryMeta) -> io::Result<()> {
        let invalid = io::ErrorKind::InvalidData;
        let cp = self.inspect()?.checkpoint.ok_or(invalid)?;
        let RecoveryStage::Parts(dir) = cp.stage else {
            return Err(invalid.into());
        };
        if cp.blocked.is_some()
            || cp.contract.final_codec != meta.contract.final_codec
            || cp.source.canonicalize()? != meta.original_source_media
            || cp.clip_range != meta.clip_range
            || (cp.has_audio && !meta.has_audio)
        {
            return Err(invalid.into());
        }
        if !self.path.join(META).try_exists()?
            && !dir.parent().ok_or(invalid)?.join(META).try_exists()?
        {
            meta.save(&self.path)?;
        }
        Ok(())
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub fn discard(self) -> io::Result<()> {
        let _guard = self.manager.guard()?;
        cleanup_owned_session(&self.path, self.lock)
    }

    pub fn inspect(&self) -> io::Result<RecoveryInfo> {
        let mut info = RecoveryInfo {
            session_id: self
                .path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            ..Default::default()
        };
        let mut pending = vec![self.path.clone()];
        let mut linked = false;
        let tools = self.manager.media_tools.get();
        let mut ffprobe_valid = None;
        let mut probe_block = None;
        while let Some(dir) = pending.pop() {
            let restored = ((dir == self.path && dir.join(META).exists())
                || dir.join("restored.mp4").exists())
            .then(|| checkpoint(&dir, &self.path, None))
            .flatten();
            let job_dir = dir.join("restored.mp4.kukkiri-job");
            let parts = job_dir
                .exists()
                .then(|| checkpoint(&dir, &self.path, Some(job_dir)))
                .flatten();
            for mut candidate in [restored, parts].into_iter().flatten() {
                let usable = match &candidate.stage {
                    RecoveryStage::Parts(_) => true,
                    RecoveryStage::Restored(video) => {
                        let valid = *ffprobe_valid.get_or_insert_with(|| tools.has_valid_ffprobe());
                        match valid.then(|| tools.probe(video)) {
                            Some(Ok(_)) => true,
                            Some(Err(MediaError::MissingVideo))
                                if tools
                                    .confirms_missing_video(video, self.manager.root.parent()) =>
                            {
                                false
                            }
                            None | Some(Err(_)) => {
                                probe_block = Some("FFprobe could not verify the video. Check FFprobe and file access, then retry.");
                                candidate.blocked = probe_block;
                                true
                            }
                        }
                    }
                };
                let rank = |cp: &KukkiriCheckpoint| {
                    (
                        cp.blocked.is_none(),
                        matches!(cp.stage, RecoveryStage::Restored(_)),
                        cp.completed_parts,
                    )
                };
                if usable
                    && info
                        .checkpoint
                        .as_ref()
                        .is_none_or(|old| rank(&candidate) > rank(old))
                {
                    info.checkpoint = Some(candidate);
                }
            }
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                let path = entry.path();
                let meta = fs::symlink_metadata(&path)?;
                if is_link(&meta) {
                    linked = true;
                    continue;
                }
                let name = entry.file_name();
                if meta.is_dir() {
                    pending.push(path);
                } else if meta.is_file()
                    && meta.len() > 0
                    && name != PRIVATE_OWNER
                    && name != ACTIVE_LOCK
                    && !name.to_string_lossy().ends_with(".lock")
                {
                    info.total_bytes = info.total_bytes.saturating_add(meta.len());
                    info.updated_epoch_s = info.updated_epoch_s.max(modified_seconds(&meta));
                }
            }
        }
        if linked || self.lock.metadata()?.len() == CLEANUP_PENDING {
            info.checkpoint = None;
        } else if let Some(checkpoint) = &mut info.checkpoint {
            checkpoint.blocked = probe_block.or(checkpoint.blocked);
        }
        Ok(info)
    }
}

pub struct PrivateWorkspace {
    manager: PrivateWorkspaces,
    path: PathBuf,
    lock: Option<File>,
}

impl PrivateWorkspace {
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub(crate) fn preserve_unconfirmed(&mut self) {
        drop(self.lock.take());
    }

    pub(crate) fn retain_recoverable(&mut self) -> io::Result<()> {
        let session = RecoverySession {
            manager: self.manager.clone(),
            path: self.path.clone(),
            lock: self.lock.take().ok_or(io::ErrorKind::InvalidData)?,
        };
        if session.inspect()?.checkpoint.is_none() {
            session.discard()?;
        }
        Ok(())
    }

    pub fn cleanup(&mut self) -> io::Result<()> {
        let _guard = self.manager.guard()?;
        let metadata = match fs::symlink_metadata(&self.path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                drop(self.lock.take());
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        if !metadata.is_dir()
            || is_link(&metadata)
            || self.path.canonicalize()? != self.path
            || !owned_session(&self.path)?
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid private workspace",
            ));
        }
        let lock = match self.lock.take() {
            Some(lock) => lock,
            None => {
                let lock = open_session_lock(&self.path)?.ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "missing private workspace lock")
                })?;
                FileExt::try_lock_exclusive(&lock)?;
                lock
            }
        };
        // A failed normal teardown must retry deletion on restart, even with media left.
        lock.set_len(CLEANUP_PENDING)?;
        cleanup_owned_session(&self.path, lock)
    }
}

impl Drop for PrivateWorkspace {
    fn drop(&mut self) {
        if self.lock.is_some() {
            let _ = self.cleanup();
        }
    }
}

pub fn redact_diagnostic(private: bool, message: &str) -> String {
    if private {
        "[private]".into()
    } else {
        message.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn orphan(root: &Path, compound: bool) -> (PrivateWorkspaces, PathBuf, PathBuf) {
        let source = root.join("original.mp4");
        assert!(hinomo_core::background_command("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=160x120:duration=1",
                "-c:v",
                "libx264"
            ])
            .arg(&source)
            .status()
            .unwrap()
            .success());
        let manager = PrivateWorkspaces::new(root.join("private")).unwrap();
        let mut workspace = manager.create().unwrap();
        let session = workspace.path().to_owned();
        let restored = session.join("attempt/.kukkiri-ltx-job/restored.mp4");
        fs::create_dir_all(restored.parent().unwrap()).unwrap();
        fs::copy(&source, &restored).unwrap();
        let mut contract = OutputContract::default();
        if compound {
            contract.stage_order.push(Stage::Upscaling);
            contract.expected_stage_count = 2;
            contract.completed_stage_count = 2;
            contract.final_video_artifact = Some("upscale-tspan.mkv".into());
        }
        RecoveryMeta::capture(&manager.media_tools.get(), &source, None, contract)
            .unwrap()
            .save(&session)
            .unwrap();
        drop(workspace.lock.take());
        (manager, session, restored)
    }

    fn inspected(manager: &PrivateWorkspaces) -> KukkiriCheckpoint {
        manager
            .recoverable_sessions()
            .unwrap()
            .pop()
            .unwrap()
            .checkpoint
            .unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn recovery_sharing_violation_preserves_video_until_probe_succeeds() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = tempfile::tempdir().unwrap();
        let (manager, session, video) = orphan(root.path(), false);
        let lock = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&video)
            .unwrap();
        assert!(matches!(
            MediaTools::default().probe(&video),
            Err(MediaError::ToolFailed(_))
        ));
        assert_eq!(manager.cleanup_orphans().unwrap(), 0);
        assert!(inspected(&manager).blocked.unwrap().contains("FFprobe"));
        drop(lock);
        assert!(video.is_file() && inspected(&manager).blocked.is_none());
        fs::write(&video, []).unwrap();
        assert_eq!(manager.cleanup_orphans().unwrap(), 1);
        assert!(!session.exists());
    }

    #[test]
    fn recovery_audio_only_is_confirmed_invalid() {
        let root = tempfile::tempdir().unwrap();
        let (manager, session, video) = orphan(root.path(), false);
        assert!(hinomo_core::background_command("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "sine=duration=1",
                "-c:a",
                "aac"
            ])
            .arg(&video)
            .status()
            .unwrap()
            .success());
        assert!(matches!(
            MediaTools::default().probe(&video),
            Err(MediaError::MissingVideo)
        ));
        assert_eq!(manager.cleanup_orphans().unwrap(), 1);
        assert!(!session.exists());
    }

    fn write_job(root: &Path, job: &Path) {
        fs::write(
            job.join("job.json"),
            serde_json::json!({
                "identity":{"source":root.join("original.mp4"),
                    "config":{"version":"ltx-v1.2","sensitivity":"high","codec":"hevc"}},
                "parts":[[0,10]]
            })
            .to_string(),
        )
        .unwrap();
    }

    enum PartState {
        Empty,
        Corrupt,
        MissingFiles,
    }

    fn check_coexistence(compound: bool, state: PartState) {
        let root = tempfile::tempdir().unwrap();
        let (manager, session, restored) = orphan(root.path(), compound);
        let job = restored.with_file_name("restored.mp4.kukkiri-job");
        fs::create_dir(&job).unwrap();
        match state {
            PartState::Empty => {}
            PartState::Corrupt => fs::write(job.join("job.json"), b"{").unwrap(),
            PartState::MissingFiles => write_job(root.path(), &job),
        }
        let before = fs::read(&restored).unwrap();
        assert_eq!(manager.cleanup_orphans().unwrap(), 0);
        assert!(session.is_dir());
        assert_eq!(fs::read(&restored).unwrap(), before);
        let cp = inspected(&manager);
        assert!(matches!(cp.stage, RecoveryStage::Restored(path) if path == restored));
        assert_eq!(cp.blocked.is_some(), compound);
    }

    #[test]
    fn coexistence_standalone_empty_job() {
        check_coexistence(false, PartState::Empty);
    }

    #[test]
    fn coexistence_standalone_corrupt_job() {
        check_coexistence(false, PartState::Corrupt);
    }

    #[test]
    fn coexistence_standalone_missing_parts() {
        check_coexistence(false, PartState::MissingFiles);
    }

    #[test]
    fn coexistence_missing_final_empty_job() {
        check_coexistence(true, PartState::Empty);
    }

    #[test]
    fn coexistence_missing_final_corrupt_job() {
        check_coexistence(true, PartState::Corrupt);
    }

    #[test]
    fn coexistence_missing_final_missing_parts() {
        check_coexistence(true, PartState::MissingFiles);
    }

    #[test]
    fn recovery_missing_final_keeps_lower_stage_blocked() {
        let root = tempfile::tempdir().unwrap();
        let (manager, session, restored) = orphan(root.path(), true);
        let final_video = session.join("upscale-tspan.mkv");
        fs::copy(&restored, &final_video).unwrap();
        let cp = inspected(&manager);
        assert!(cp.blocked.is_none());
        assert!(matches!(cp.stage, RecoveryStage::Restored(path) if path == final_video));
        fs::remove_file(&final_video).unwrap();
        assert_eq!(manager.cleanup_orphans().unwrap(), 0);
        let cp = inspected(&manager);
        assert!(cp.blocked.is_some() && restored.is_file());
        assert!(matches!(cp.stage, RecoveryStage::Restored(path) if path == restored));

        fs::remove_file(&restored).unwrap();
        let job = restored.with_file_name("restored.mp4.kukkiri-job");
        fs::create_dir(&job).unwrap();
        write_job(root.path(), &job);
        fs::write(job.join("part000.json"), br#"{"output_bytes":4}"#).unwrap();
        fs::write(job.join("part000.hevc"), b"data").unwrap();
        assert_eq!(manager.cleanup_orphans().unwrap(), 0);
        let cp = inspected(&manager);
        assert!(cp.blocked.is_some() && matches!(cp.stage, RecoveryStage::Parts(_)));
    }
}
