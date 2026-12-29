use ed25519_dalek::{Signature, VerifyingKey};
use ring::digest::{digest, SHA256};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const EXE: &str = "hinomo-desktop.exe";
const MANIFEST: &str = "update-manifest.json";
const SIG: &str = "update-manifest.json.sig";
const MAX_ZIP: u64 = 256 << 20;
const MAX_TOTAL: u64 = 512 << 20;
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const OWNED: &[(&str, u64, [u8; 32])] = include!(concat!(env!("OUT_DIR"), "/owned.rs"));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Error {
    Security,
    Permission,
    Conflict,
    Network,
    Recovery,
    Rollback,
    Manual,
    Busy,
    Private,
    Failed,
}
use Error::*;
type Result<T> = std::result::Result<T, Error>;
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::PermissionDenied {
            Permission
        } else {
            Failed
        }
    }
}

fn require(ok: bool) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Security)
    }
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn hash(bytes: &[u8]) -> String {
    hex(digest(&SHA256, bytes).as_ref())
}
fn version(v: &str) -> Result<(u64, u64, u64)> {
    require(!v.starts_with('v'))?;
    crate::updates::parse_semver(v).ok_or(Security)
}
fn release(tag: &str) -> Result<&str> {
    let v = tag.strip_prefix('v').ok_or(Security)?;
    if version(v)? <= (1, 2, 3) {
        return Err(Manual);
    }
    require(version(v)? > version(CURRENT)?)?;
    Ok(v)
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Entry {
    path: String,
    size: u64,
    sha256: String,
}
#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Manifest {
    manifest_version: u32,
    product_id: String,
    platform: String,
    version: String,
    tag: String,
    key_id: String,
    published_at: String,
    min_updater_version: String,
    zip_filename: String,
    zip_size: u64,
    zip_sha256: String,
    files: Vec<Entry>,
}
fn valid_hash(h: &str) -> bool {
    h.len() == 64
        && h.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn path_ok(path: &str) -> bool {
    (matches!(
        path,
        "README.md" | "README.ko.md" | "LICENSE" | "NOTICE" | "THIRD-PARTY-NOTICES.md" | EXE
    ) || path.starts_with("engines/"))
        && path.len() <= 220
        && path.split('/').all(|part| {
            let stem = part
                .split('.')
                .next()
                .unwrap()
                .trim_end()
                .to_ascii_uppercase();
            !part.is_empty()
                && !part.ends_with(['.', ' '])
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._- ".contains(&c))
                && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                && !(stem.len() == 4
                    && (stem.starts_with("COM") || stem.starts_with("LPT"))
                    && stem.as_bytes()[3].is_ascii_digit())
        })
}

fn verify(
    bytes: &[u8],
    sig: &[u8],
    tag: &str,
    highest: &str,
    keys: &BTreeMap<String, String>,
) -> Result<Manifest> {
    let v = release(tag)?;
    require(bytes.len() <= 1 << 20)?;
    let m: Manifest = serde_json::from_slice(bytes).map_err(|_| Security)?;
    let key = keys
        .get(&m.key_id)
        .filter(|k| valid_hash(k))
        .ok_or(Security)?;
    let raw = std::array::from_fn(|i| u8::from_str_radix(&key[i * 2..i * 2 + 2], 16).unwrap());
    VerifyingKey::from_bytes(&raw)
        .map_err(|_| Security)?
        .verify_strict(bytes, &Signature::from_slice(sig).map_err(|_| Security)?)
        .map_err(|_| Security)?;
    require(
        m.manifest_version == 1
            && m.product_id == "hinomo-studio"
            && m.platform == "windows-x64-portable"
            && m.tag == tag
            && m.version == v
            && version(v)? >= version(highest)?
            && version(&m.min_updater_version)? <= version(CURRENT)?
            && !m.published_at.is_empty()
            && m.zip_filename == format!("HinomoStudio-{tag}-windows-x64-portable.zip")
            && valid_hash(&m.zip_sha256)
            && (1..=MAX_ZIP).contains(&m.zip_size)
            && m.files.len() <= 1024,
    )?;
    let mut seen = HashSet::new();
    let mut total = 0;
    for f in &m.files {
        require(
            path_ok(&f.path)
                && seen.insert(f.path.to_ascii_lowercase())
                && f.size <= MAX_ZIP
                && valid_hash(&f.sha256),
        )?;
        total += f.size;
    }
    require(total <= MAX_TOTAL && seen.contains(EXE))?;
    Ok(m)
}

fn reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.is_symlink()
    }
}
fn inspect(path: &Path) -> Result<Option<fs::Metadata>> {
    for part in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        match part.symlink_metadata() {
            Ok(m) if reparse(&m) => return Err(Security),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    match path.symlink_metadata() {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn read(path: &Path, limit: u64) -> Result<Vec<u8>> {
    require(inspect(path)?.is_some_and(|m| m.is_file() && m.len() <= limit))?;
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    require(bytes.len() as u64 <= limit)?;
    Ok(bytes)
}
fn directory(path: &Path) -> Result<()> {
    inspect(path)?;
    fs::create_dir_all(path)?;
    require(inspect(path)?.is_some_and(|m| m.is_dir()))
}
fn create(path: &Path, bytes: &[u8]) -> Result<()> {
    directory(path.parent().ok_or(Security)?)?;
    let mut f = fs::File::create_new(path)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}
impl Entry {
    fn checked(&self, root: &Path) -> Result<Vec<u8>> {
        let bytes = read(&root.join(&self.path), self.size)?;
        require(bytes.len() as u64 == self.size && hash(&bytes) == self.sha256)?;
        Ok(bytes)
    }
}
fn inventory(executable: &Path) -> Result<Vec<Entry>> {
    let mut files: Vec<_> = OWNED
        .iter()
        .map(|(path, size, sha)| Entry {
            path: path.to_string(),
            size: *size,
            sha256: hex(sha),
        })
        .collect();
    let exe = read(executable, MAX_ZIP)?;
    files.push(Entry {
        path: EXE.into(),
        size: exe.len() as u64,
        sha256: hash(&exe),
    });
    Ok(files)
}
fn ownership(root: &Path, old: &[Entry], new: &[Entry]) -> Result<()> {
    for entry in old {
        entry.checked(root).map_err(|_| Conflict)?;
    }
    for entry in new {
        if !old.iter().any(|o| o.path == entry.path) && inspect(&root.join(&entry.path))?.is_some()
        {
            return Err(Conflict);
        }
    }
    Ok(())
}

fn extract(bytes: &[u8], m: &Manifest, stage: &Path) -> Result<()> {
    require(bytes.len() as u64 == m.zip_size && hash(bytes) == m.zip_sha256)?;
    let mut zip = zip::ZipArchive::new(io::Cursor::new(bytes)).map_err(|_| Security)?;
    require(zip.len() == m.files.len() && !zip.has_overlapping_entries().map_err(|_| Security)?)?;
    zip.validate_header_consistency().map_err(|_| Security)?;
    let prefix = format!("{}/", m.zip_filename.strip_suffix(".zip").ok_or(Security)?);
    let mut seen = HashSet::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|_| Security)?;
        let name = f.name().map_err(|_| Security)?;
        let path = name.strip_prefix(&prefix).ok_or(Security)?.to_owned();
        let entry = m.files.iter().find(|e| e.path == path).ok_or(Security)?;
        require(
            path_ok(&path)
                && seen.insert(path.to_ascii_lowercase())
                && f.name_raw() == name.as_bytes()
                && f.is_file()
                && !f.encrypted()
                && f.external_attributes() & 0x410 == 0
                && f.unix_mode()
                    .is_none_or(|mode| matches!(mode & 0o170000, 0 | 0o100000))
                && f.size() == entry.size
                && f.size() <= MAX_ZIP
                && f.size() <= f.compressed_size().saturating_mul(500),
        )?;
        let mut out = Vec::new();
        (&mut f)
            .take(entry.size + 1)
            .read_to_end(&mut out)
            .map_err(|_| Security)?;
        require(out.len() as u64 == entry.size && hash(&out) == entry.sha256)?;
        create(&stage.join(path), &out)?;
    }
    Ok(())
}

mod download;
mod transaction;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use transaction::launch;
use transaction::{Phase, Transaction};
#[cfg(windows)]
pub use windows::helper;

fn keys() -> BTreeMap<String, String> {
    serde_json::from_str(include_str!("../../../../scripts/update-keys.json")).unwrap()
}
fn locations(exe: &Path) -> Result<(PathBuf, PathBuf)> {
    let root = exe.parent().ok_or(Security)?;
    require(exe.is_absolute() && exe.file_name().is_some_and(|name| name == EXE))?;
    if root.ends_with("target/debug") || root.ends_with("target/release") {
        return Err(Manual);
    }
    inspect(exe)?;
    let base = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(Permission)?);
    require(base.is_absolute())?;
    let id = hash(root.as_os_str().as_encoded_bytes());
    let home = base.join("HinomoStudioUpdater").join(id);
    inspect(&home)?;
    Ok((root.into(), home))
}
fn lock(home: &Path, name: &str, shared: bool) -> Result<fs::File> {
    directory(home)?;
    let path = home.join(name);
    inspect(&path)?;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    if shared {
        fs2::FileExt::try_lock_shared(&file)
    } else {
        fs2::FileExt::try_lock_exclusive(&file)
    }
    .map_err(|_| Busy)?;
    Ok(file)
}
fn production(packaged: bool) -> Result<PathBuf> {
    if !packaged
        || !cfg!(all(windows, target_arch = "x86_64", not(debug_assertions)))
        || std::env::var_os("HINOMO_OFFLINE").as_deref() == Some("1".as_ref())
    {
        return Err(Manual);
    }
    Ok(std::env::current_exe()?)
}

fn health_id() -> Result<Option<String>> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some("--hinomo-health".as_ref()) {
        return Ok(None);
    }
    let id = args
        .next()
        .and_then(|a| a.into_string().ok())
        .ok_or(Recovery)?;
    if args.next().is_some() {
        return Err(Recovery);
    }
    Ok(Some(id))
}

/// Refuse to open an interrupted official installation. Never replay its journal.
pub fn check_manual_install() -> Result<()> {
    let exe = std::env::current_exe()?;
    let marker = exe.parent().ok_or(Recovery)?.join(transaction::MARKER);
    if inspect(&marker).map_err(|_| Recovery)?.is_some() {
        return Err(Recovery);
    }
    Ok(())
}

pub fn startup() -> Result<Option<fs::File>> {
    let exe = std::env::current_exe()?;
    let parent = exe.parent().ok_or(Recovery)?;
    if exe.file_name().is_none_or(|n| n != EXE)
        || parent.ends_with("target/debug")
        || parent.ends_with("target/release")
    {
        if inspect(&parent.join(transaction::MARKER))
            .map_err(|_| Recovery)?
            .is_some()
        {
            return Err(Recovery);
        }
        return Ok(None);
    }
    let (root, home) = locations(&exe)?;
    if let Some(id) = health_id()? {
        pending_target(&root, &home, &id, CURRENT)?;
        return Ok(None);
    }
    let lease = ordinary_start(&root, &home, &keys())?;
    if std::env::args_os().nth(1).as_deref() == Some("--hinomo-rollback".as_ref()) {
        if let Some(tx) = Transaction::load(&root, &home)? {
            if tx.phase == Phase::RolledBack
                && std::env::args_os().nth(2).as_deref() == Some(tx.id.as_ref())
            {
                retire_helper(&tx);
            }
        }
    }
    Ok(Some(lease))
}

fn ordinary_start(
    root: &Path,
    home: &Path,
    trusted: &BTreeMap<String, String>,
) -> Result<fs::File> {
    let lease = lock(home, "running.lock", true)?;
    let Some(tx) = Transaction::load_for_start(root, home)? else {
        return Ok(lease);
    };
    match tx.phase {
        Phase::RecoveryRequired => Err(Recovery),
        Phase::Applying | Phase::PendingHealth => {
            // Match the helper's lock order and reload the journal after changing lock modes.
            drop(lease);
            let _update = lock(home, "update.lock", false)?;
            let exclusive = lock(home, "running.lock", false)?;
            let mut current = Transaction::load_for_start(root, home)?.ok_or(Recovery)?;
            if current.id != tx.id || current.phase != tx.phase {
                return Err(Recovery);
            }
            current
                .recover_interrupted(&root.join(EXE), trusted)
                .map_err(|_| Recovery)?;
            retire_helper(&current);
            drop(exclusive);
            lock(home, "running.lock", true)
        }
        Phase::Committed | Phase::RolledBack => {
            let owned = inventory(&root.join(EXE))?;
            ownership(root, &owned, &[]).map_err(|_| Recovery)?;
            tx.clear_completed_marker()?;
            Ok(lease)
        }
        _ => Ok(lease),
    }
}

fn pending_target(root: &Path, home: &Path, id: &str, current: &str) -> Result<Transaction> {
    let tx = Transaction::load_for_start(root, home)?.ok_or(Recovery)?;
    if tx.phase != Phase::PendingHealth
        || tx.id != id
        || tx.tag != format!("v{current}")
        || !matches!(lock(home, "update.lock", true), Err(Busy))
        || !matches!(lock(home, "running.lock", true), Err(Busy))
    {
        return Err(Recovery);
    }
    #[cfg(windows)]
    if windows::parent()?.1 != tx.dir().join(EXE) {
        return Err(Recovery);
    }
    let owned = inventory(&root.join(EXE))?;
    require(owned.len() == tx.new.len() && owned.iter().all(|e| tx.new.contains(e)))?;
    ownership(root, &owned, &[])?;
    Ok(tx)
}
fn retire_helper(tx: &Transaction) {
    let helper = tx.dir().join(EXE);
    if !tx
        .old
        .iter()
        .any(|e| e.path == EXE && e.checked(&tx.dir()).is_ok())
    {
        return;
    }
    for _ in 0..40 {
        if inspect(&helper).is_err() {
            return;
        }
        if fs::remove_file(&helper).is_ok() {
            let _ = fs::remove_dir(tx.dir());
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

pub fn health() -> Result<()> {
    let Some(id) = health_id()? else {
        return startup().map(drop);
    };
    let (root, home) = locations(&std::env::current_exe()?)?;
    confirm_target(&root, &home, &id, CURRENT)
}

fn confirm_target(root: &Path, home: &Path, id: &str, current: &str) -> Result<()> {
    let tx = pending_target(root, home, id, current)?;
    create(
        &tx.dir().join("healthy"),
        std::process::id().to_string().as_bytes(),
    )?;
    for _ in 0..200 {
        match lock(home, "running.lock", true) {
            Ok(lease) => {
                let state = Transaction::load_for_start(root, home)?.ok_or(Recovery)?;
                if state.phase != Phase::Committed || state.id != tx.id {
                    return Err(Recovery);
                }
                state.clear_completed_marker()?;
                static LEASE: std::sync::OnceLock<fs::File> = std::sync::OnceLock::new();
                let _ = LEASE.set(lease);
                retire_helper(&tx);
                return Ok(());
            }
            Err(Busy) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(e),
        }
    }
    Err(Recovery)
}
pub fn preflight(tag: &str, packaged: bool) -> Result<()> {
    release(tag)?;
    let exe = production(packaged)?;
    let (root, home) = locations(&exe)?;
    let _lock = lock(&home, "update.lock", false)?;
    Transaction::begin(&root, &home, tag, inventory(&exe)?)?;
    Ok(())
}

pub async fn prepare(
    tag: &str,
    packaged: bool,
    privacy: &crate::updates::UpdatePrivacy,
    progress: impl Fn(&str),
) -> Result<()> {
    let cancel = privacy.token(false, false);
    if cancel.is_cancelled() {
        return Err(Private);
    }
    let exe = production(packaged)?;
    let (root, home) = locations(&exe)?;
    let _lock = lock(&home, "update.lock", false)?;
    let mut tx = Transaction::begin(&root, &home, tag, inventory(&exe)?)?;
    fs::create_dir(tx.dir())?;
    tx.save()?;
    let outcome = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(Private),
        result = tokio::time::timeout(Duration::from_secs(150), download::stage(&mut tx, &progress)) => result.unwrap_or(Err(Network)),
    };
    if let Err(e) = outcome {
        tx.cleanup();
        return Err(e);
    }
    let helper = tx.dir().join(EXE);
    create(&helper, &read(&exe, MAX_ZIP)?)?;
    tx.transition(Phase::Quiescing)?;
    tx.verify_again(&helper, &keys())?;
    let mut child = std::process::Command::new(&helper)
        .current_dir(tx.dir())
        .args(["--hinomo-apply-update", &tx.id])
        .spawn()?;
    for _ in 0..300 {
        if cancel.is_cancelled() {
            return Err(Private);
        }
        if child.try_wait()?.is_some() {
            return Err(Failed);
        }
        if read(&tx.dir().join("ready"), 32).ok().as_deref()
            == Some(child.id().to_string().as_bytes())
        {
            return privacy.authorize(&cancel, || create(&tx.dir().join("go"), tx.id.as_bytes()));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err(Failed)
}

#[cfg(test)]
mod tests;
