use super::*;
#[cfg(windows)]
use std::process::Child;
use std::{thread, time::Instant};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) enum Phase {
    Preflight,
    Downloading,
    Verified,
    Staged,
    Quiescing,
    Applying,
    PendingHealth,
    Committed,
    RolledBack,
    RecoveryRequired,
}
use Phase::*;

pub(super) const MARKER: &str = ".hinomo-update-pending.json";

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct PendingMarker {
    transaction_id: String,
    target_tag: String,
    updater_home_id: String,
}

impl PendingMarker {
    fn read(root: &Path) -> Result<Option<Self>> {
        let path = root.join(MARKER);
        if inspect(&path).map_err(|_| Recovery)?.is_none() {
            return Ok(None);
        }
        serde_json::from_slice(&read(&path, 4096).map_err(|_| Recovery)?)
            .map(Some)
            .map_err(|_| Recovery)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Transaction {
    #[serde(skip)]
    pub root: PathBuf,
    #[serde(skip)]
    pub home: PathBuf,
    pub id: String,
    pub tag: String,
    pub phase: Phase,
    pub highest: String,
    pub old: Vec<Entry>,
    pub new: Vec<Entry>,
    pub changed: Vec<String>,
    pub rejected: Option<String>,
}
fn replace(path: &Path, bytes: &[u8], exists: bool) -> Result<()> {
    let parent = path.parent().ok_or(Security)?;
    directory(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    if exists {
        tmp.persist(path)
    } else {
        tmp.persist_noclobber(path)
    }
    .map_err(|e| e.error)?;
    Ok(())
}

impl Transaction {
    fn marker(&self) -> Result<PendingMarker> {
        Ok(PendingMarker {
            transaction_id: self.id.clone(),
            target_tag: self.tag.clone(),
            updater_home_id: self
                .home
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or(Recovery)?
                .into(),
        })
    }
    fn require_marker(&self) -> Result<()> {
        if PendingMarker::read(&self.root)? != Some(self.marker()?) {
            return Err(Recovery);
        }
        Ok(())
    }
    pub(super) fn clear_completed_marker(&self) -> Result<()> {
        if !matches!(self.phase, Committed | RolledBack) {
            return Err(Recovery);
        }
        if let Some(found) = PendingMarker::read(&self.root)? {
            if found != self.marker()? {
                return Err(Recovery);
            }
            fs::remove_file(self.root.join(MARKER)).map_err(|_| Recovery)?;
        }
        Ok(())
    }
    pub(super) fn load_for_start(root: &Path, home: &Path) -> Result<Option<Self>> {
        let journal = Self::load(root, home).map_err(|_| Recovery)?;
        if let Some(marker) = PendingMarker::read(root)? {
            let tx = journal.as_ref().ok_or(Recovery)?;
            if marker != tx.marker()?
                || !matches!(
                    tx.phase,
                    Applying | PendingHealth | RecoveryRequired | Committed | RolledBack
                )
            {
                return Err(Recovery);
            }
        } else if journal
            .as_ref()
            .is_some_and(|tx| matches!(tx.phase, Applying | PendingHealth))
        {
            return Err(Recovery);
        }
        Ok(journal)
    }

    pub fn load(root: &Path, home: &Path) -> Result<Option<Self>> {
        let path = home.join("transaction.json");
        if inspect(&path)?.is_none() {
            return Ok(None);
        }
        let mut tx: Self = serde_json::from_slice(&read(&path, 4 << 20)?).map_err(|_| Recovery)?;
        require(uuid::Uuid::parse_str(&tx.id).is_ok_and(|v| v.to_string() == tx.id))?;
        tx.root = root.into();
        tx.home = home.into();
        Ok(Some(tx))
    }
    pub fn begin(root: &Path, home: &Path, tag: &str, old: Vec<Entry>) -> Result<Self> {
        if !root.is_dir() {
            return Err(Permission);
        }
        if inspect(&root.join(MARKER)).map_err(|_| Recovery)?.is_some() {
            return Err(Recovery);
        }
        let v = release(tag)?;
        let mut highest = CURRENT.to_owned();
        let mut rejected = None;
        if let Some(previous) = Self::load(root, home)? {
            match previous.phase {
                Applying | PendingHealth | RecoveryRequired => return Err(Recovery),
                Quiescing if previous.dir().join("go").try_exists()? => return Err(Recovery),
                _ => {}
            }
            highest = previous.highest;
            rejected = previous.rejected;
            if rejected.as_deref() == Some(tag) {
                return Err(Rollback);
            }
            require(version(v)? >= version(&highest)?)?;
        }
        ownership(root, &old, &[])?;
        tempfile::NamedTempFile::new_in(root).map_err(|_| Permission)?;
        Ok(Self {
            root: root.into(),
            home: home.into(),
            tag: tag.into(),
            id: uuid::Uuid::new_v4().to_string(),
            old,
            new: vec![],
            changed: vec![],
            phase: Preflight,
            highest,
            rejected,
        })
    }
    pub fn dir(&self) -> PathBuf {
        self.home.join(format!("tx-{}", self.id))
    }
    pub fn save(&self) -> Result<()> {
        let path = self.home.join("transaction.json");
        let bytes = serde_json::to_vec(self).map_err(|_| Failed)?;
        let start = Instant::now();
        loop {
            inspect(&path)?;
            match replace(&path, &bytes, true) {
                // Windows may deny replacement while a status reader still holds the previous file.
                Err(Permission) if start.elapsed() < Duration::from_secs(1) => {
                    thread::sleep(Duration::from_millis(25))
                }
                result => return result,
            }
        }
    }
    pub fn transition(&mut self, phase: Phase) -> Result<()> {
        match phase {
            Applying => {
                let bytes = serde_json::to_vec(&self.marker()?).map_err(|_| Failed)?;
                replace(&self.root.join(MARKER), &bytes, false)?;
            }
            PendingHealth => self.require_marker()?,
            Committed | RolledBack => {
                self.require_marker()?;
                let installed = if phase == Committed {
                    &self.new
                } else {
                    &self.old
                };
                ownership(&self.root, installed, &[])?;
            }
            _ => {}
        }
        self.phase = phase;
        self.save()?;
        if matches!(phase, Committed | RolledBack) {
            self.clear_completed_marker()?;
        }
        Ok(())
    }
    pub fn verify_again(
        &self,
        helper: &Path,
        trusted: &BTreeMap<String, String>,
    ) -> Result<Manifest> {
        require(
            self.phase == Quiescing
                && self.changed.is_empty()
                && self.new.is_empty()
                && self.rejected.as_deref() != Some(&self.tag),
        )?;
        let m = self.verified_manifest(helper, trusted)?;
        ownership(&self.root, &self.old, &m.files)?;
        for entry in &m.files {
            entry.checked(&self.dir().join("stage"))?;
        }
        Ok(m)
    }

    fn verified_manifest(
        &self,
        helper: &Path,
        trusted: &BTreeMap<String, String>,
    ) -> Result<Manifest> {
        let m = verify(
            &read(&self.dir().join(MANIFEST), 1 << 20)?,
            &read(&self.dir().join(SIG), 64)?,
            &self.tag,
            &self.highest,
            trusted,
        )?;
        require(m.version == self.highest && inventory(helper)? == self.old)?;
        Ok(m)
    }

    pub(super) fn recover_interrupted(
        &mut self,
        exe: &Path,
        trusted: &BTreeMap<String, String>,
    ) -> Result<()> {
        if self.phase == Applying
            && self.validate_restore(exe, trusted).is_ok()
            && self.restore().is_ok()
        {
            self.rejected = Some(self.tag.clone());
            self.transition(RolledBack)?;
            self.cleanup();
            return Ok(());
        }
        self.transition(RecoveryRequired)?;
        Err(Recovery)
    }

    fn validate_restore(&self, exe: &Path, trusted: &BTreeMap<String, String>) -> Result<()> {
        let manifest = self.verified_manifest(exe, trusted)?;
        let order = self.install_order();
        require(self.new == manifest.files && order.starts_with(&self.changed))?;
        ownership(&self.dir().join("backup"), &self.old, &[])?;
        // The journal records each intent before renaming. Only its last operation may be incomplete.
        for path in order {
            let old = self.old.iter().find(|e| e.path == path);
            let new = self.new.iter().find(|e| e.path == path);
            let matches = |expected: Option<&Entry>| match expected {
                Some(entry) => entry.checked(&self.root).is_ok(),
                None => matches!(inspect(&self.root.join(&path)), Ok(None)),
            };
            if self.changed.contains(&path) {
                require(matches(new) || (self.changed.last() == Some(&path) && matches(old)))?;
            } else {
                require(matches(old))?;
            }
        }
        Ok(())
    }

    #[cfg(windows)]
    fn backup(&self) -> Result<()> {
        let backup = self.dir().join("backup");
        for e in &self.old {
            create(&backup.join(&e.path), &e.checked(&self.root)?)?;
            e.checked(&backup)?;
        }
        Ok(())
    }

    fn install_order(&self) -> Vec<String> {
        let mut order: Vec<_> = self
            .old
            .iter()
            .chain(&self.new)
            .map(|e| e.path.clone())
            .collect();
        order.sort();
        order.dedup();
        order.sort_by_key(|path| path == EXE);
        order
    }

    #[cfg(windows)]
    fn install(&mut self) -> Result<()> {
        for path in self.install_order() {
            let old = self.old.iter().find(|f| f.path == path);
            let new = self.new.iter().find(|f| f.path == path);
            let destination = self.root.join(&path);
            let bytes = new
                .map(|e| e.checked(&self.dir().join("stage")))
                .transpose()?;
            if let Some(e) = old {
                e.checked(&self.root)?;
            } else if inspect(&destination)?.is_some() {
                return Err(Conflict);
            }
            self.changed.push(path);
            self.save()?;
            if let Some(data) = bytes {
                replace(&destination, &data, old.is_some())?;
            } else {
                fs::remove_file(destination)?;
            }
        }
        ownership(&self.root, &self.new, &[])
    }

    fn restore(&self) -> Result<()> {
        for path in self.changed.iter().rev() {
            let dest = self.root.join(path);
            let old = self.old.iter().find(|e| &e.path == path);
            let new = self.new.iter().find(|e| &e.path == path);
            let exists = inspect(&dest)?.is_some();
            if exists {
                if old.is_some_and(|e| e.checked(&self.root).is_ok()) {
                    continue;
                }
                new.ok_or(Conflict)?.checked(&self.root)?;
            }
            if let Some(e) = old {
                replace(&dest, &e.checked(&self.dir().join("backup"))?, exists)?;
            } else if exists {
                fs::remove_file(dest)?;
            }
        }
        ownership(&self.root, &self.old, &[])
    }

    #[cfg(windows)]
    fn test_launch(
        &mut self,
        launch: &mut impl FnMut(bool) -> io::Result<Child>,
        timeout: Duration,
    ) -> Result<()> {
        self.transition(PendingHealth)?;
        let mut child = launch(true)?;
        let start = Instant::now();
        let signal = self.dir().join("healthy");
        loop {
            match child.try_wait() {
                Ok(Some(_)) => return Err(Failed),
                Err(_) => return Err(Recovery),
                Ok(None) => {}
            }
            if read(&signal, 32).ok().as_deref() == Some(child.id().to_string().as_bytes()) {
                return match child.try_wait() {
                    Ok(None) => Ok(()),
                    Ok(Some(_)) => Err(Failed),
                    Err(_) => Err(Recovery),
                };
            }
            if start.elapsed() >= timeout {
                return Err(Recovery);
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    #[cfg(windows)]
    pub fn apply(
        &mut self,
        new: Vec<Entry>,
        mut launch: impl FnMut(bool) -> io::Result<Child>,
        timeout: Duration,
    ) -> Result<()> {
        ownership(&self.root, &self.old, &new)?;
        self.new = new;
        self.backup()?;
        self.transition(Applying)?;
        let result = self
            .install()
            .and_then(|_| self.test_launch(&mut launch, timeout));
        match result {
            Ok(()) => self.transition(Committed)?,
            Err(Recovery) => {
                self.transition(RecoveryRequired)?;
                return Err(Recovery);
            }
            Err(_) => {
                if self.restore().is_err() {
                    self.transition(RecoveryRequired)?;
                    return Err(Recovery);
                }
                self.rejected = Some(self.tag.clone());
                self.transition(RolledBack)?;
                let _child = launch(false)?;
            }
        }
        self.cleanup();
        Ok(())
    }
    pub fn cleanup(&self) {
        for name in [MANIFEST, SIG, "ready", "go", "healthy"] {
            let path = self.dir().join(name);
            if inspect(&path).is_ok_and(|m| m.is_some_and(|v| v.is_file())) {
                let _ = fs::remove_file(path);
            }
        }
        for name in ["backup", "stage"] {
            let dir = self.dir().join(name);
            if inspect(&dir).is_ok_and(|m| m.is_some_and(|v| v.is_dir())) {
                let _ = fs::remove_dir_all(dir);
            }
        }
    }
}
#[cfg(windows)]
pub(super) fn launch(root: &Path, id: &str, health: bool) -> io::Result<Child> {
    let mut cmd = std::process::Command::new(root.join(EXE));
    cmd.current_dir(root);
    cmd.args([
        if health {
            "--hinomo-health"
        } else {
            "--hinomo-rollback"
        },
        id,
    ]);
    cmd.spawn()
}
