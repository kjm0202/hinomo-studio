use super::*;
use ed25519_dalek::{Signer, SigningKey};
#[cfg(windows)]
use std::process::Command;
use zip::write::SimpleFileOptions;

const TAG: &str = "v9.0.0";

// The portable updater refuses symlinks anywhere in the path, including
// macOS's /var -> private/var alias. Keep that production check intact.
fn fixture_directory() -> tempfile::TempDir {
    #[cfg(target_os = "macos")]
    let directory = std::env::temp_dir().canonicalize().unwrap();
    #[cfg(not(target_os = "macos"))]
    let directory = std::env::temp_dir();
    tempfile::tempdir_in(directory).unwrap()
}

fn entry(path: &str, data: &[u8]) -> Entry {
    Entry {
        path: path.into(),
        size: data.len() as u64,
        sha256: hash(data),
    }
}

fn package(paths: &[&str]) -> (Manifest, Vec<u8>) {
    let name = format!("HinomoStudio-{TAG}-windows-x64-portable");
    let mut zip = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
    for path in paths {
        zip.start_file(format!("{name}/{path}"), SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"test").unwrap();
    }
    let bytes = zip.finish().unwrap().into_inner();
    (
        Manifest {
            manifest_version: 1,
            product_id: "hinomo-studio".into(),
            platform: "windows-x64-portable".into(),
            version: "9.0.0".into(),
            tag: TAG.into(),
            key_id: "ci".into(),
            published_at: "2026-01-01T00:00:00Z".into(),
            min_updater_version: CURRENT.into(),
            zip_filename: format!("{name}.zip"),
            zip_size: bytes.len() as u64,
            zip_sha256: hash(&bytes),
            files: paths.iter().map(|p| entry(p, b"test")).collect(),
        },
        bytes,
    )
}

#[test]
fn signed_bytes_key_and_version_floor() {
    let key = SigningKey::from_bytes(
        &ring::rand::generate(&ring::rand::SystemRandom::new())
            .unwrap()
            .expose(),
    );
    let keys = BTreeMap::from([("ci".to_owned(), hex(key.verifying_key().as_bytes()))]);
    let (mut m, _) = package(&[EXE, "engines/new.py"]);
    let mut bytes = serde_json::to_vec(&m).unwrap();
    let sig = key.sign(&bytes).to_bytes();
    assert!(verify(&bytes, &sig, TAG, CURRENT, &keys).is_ok());
    assert!(verify(&bytes, &[], TAG, CURRENT, &keys).is_err());
    assert!(verify(&[], &sig, TAG, CURRENT, &keys).is_err());
    assert!(verify(&bytes, &sig, TAG, CURRENT, &super::keys()).is_err());
    assert!(verify(&bytes, &sig, TAG, "10.0.0", &keys).is_err());
    assert!(verify(
        &bytes,
        &sig,
        TAG,
        CURRENT,
        &BTreeMap::from([("ci".into(), "aa".repeat(32))])
    )
    .is_err());
    bytes.push(b' ');
    assert!(verify(&bytes, &sig, TAG, CURRENT, &keys).is_err());
    for v in [CURRENT, "1.2.2", "01.3.0", "9.0.0/evil"] {
        m.version = v.into();
        m.tag = format!("v{v}");
        m.zip_filename = format!("HinomoStudio-{}-windows-x64-portable.zip", m.tag);
        let bytes = serde_json::to_vec(&m).unwrap();
        assert!(verify(&bytes, &key.sign(&bytes).to_bytes(), &m.tag, CURRENT, &keys).is_err());
    }
}

#[test]
fn zip_policy_rejects_unsafe_names_and_collisions() {
    for path in [
        "../bad",
        "engines/../x",
        "engines/C:x",
        "C:/a",
        "/absolute",
        r"\\share\x",
        "engines//file",
        "engines/PRN.txt",
        "engines/lpt1",
        "engines/a.",
        "engines/a ",
        "engines/a.exe:ads",
        "portable.txt",
        "data/jobs",
        "other.exe",
        "engines/COM¹.log",
    ] {
        assert!(!path_ok(path), "{path}");
    }
    let tmp = fixture_directory();
    let (mut m, mut bytes) = package(&[EXE, "engines/A", "engines/a"]);
    assert!(extract(&bytes, &m, &tmp.path().join("case")).is_err());
    while let Some(i) = bytes.windows(9).position(|w| w == b"engines/A") {
        bytes[i + 8] = b'a';
    }
    m.zip_sha256 = hash(&bytes);
    assert!(extract(&bytes, &m, &tmp.path().join("duplicate")).is_err());
}

#[test]
fn zip_hash_attributes_and_contents_are_bound_to_manifest() {
    let tmp = fixture_directory();
    let (mut m, bytes) = package(&[EXE, "engines/test"]);
    extract(&bytes, &m, &tmp.path().join("good")).unwrap();
    assert!(extract(&bytes[1..], &m, tmp.path()).is_err());
    for attr in [0x400u32, 0o120777u32 << 16] {
        let mut link = bytes.clone();
        let pos = link.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        link[pos + 5] = 3;
        link[pos + 38..pos + 42].copy_from_slice(&attr.to_le_bytes());
        m.zip_sha256 = hash(&link);
        assert!(extract(&link, &m, &tmp.path().join(format!("{attr}"))).is_err());
    }
    m.zip_sha256 = hash(&bytes);
    m.files[0].sha256 = hash(b"bad");
    assert!(extract(&bytes, &m, tmp.path()).is_err());
    m.files.remove(0);
    assert!(extract(&bytes, &m, tmp.path()).is_err());
}

#[test]
fn user_modifications_and_new_path_collisions_block() {
    let tmp = fixture_directory();
    let root = tmp.path();
    let old = [entry("README.md", b"old")];
    create(&root.join("README.md"), b"edit").unwrap();
    assert_eq!(ownership(root, &old, &[]), Err(Conflict));
    fs::write(root.join("README.md"), b"old").unwrap();
    create(&root.join("engines/custom"), b"mine").unwrap();
    assert_eq!(
        ownership(root, &old, &[entry("engines/custom", b"mine")]),
        Err(Conflict)
    );
    assert!(matches!(
        Transaction::begin(&root.join("README.md"), root, TAG, vec![]),
        Err(Permission)
    ));
}

#[cfg(windows)]
#[test]
fn windows_junction_is_not_a_distribution_directory() {
    let tmp = fixture_directory();
    let root = tmp.path();
    fs::create_dir(root.join("real")).unwrap();
    let status = Command::new("powershell.exe")
        .current_dir(root)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "New-Item -ItemType Junction -Path engines -Target (Resolve-Path real).Path | Out-Null",
        ])
        .status()
        .unwrap();
    assert!(status.success());
    assert!(matches!(inspect(&root.join("engines/new")), Err(Security)));
    fs::remove_dir(root.join("engines")).unwrap();
}

#[test]
fn private_and_development_builds_cannot_apply() {
    let privacy = crate::updates::UpdatePrivacy::default();
    let token = privacy.token(false, false);
    privacy.set_private(true);
    assert!(privacy.is_private());
    privacy.set_private(false);
    assert_eq!(privacy.authorize(&token, || Ok(())), Err(Private));
    assert_eq!(preflight(TAG, false), Err(Manual));
}

#[cfg(windows)]
#[test]
fn windows_health_commit_rollback_partial_and_hung_child() {
    use std::time::Instant;
    let tmp = fixture_directory();
    let base = tmp.path();
    let src = base.join("mock.rs");
    fs::write(
        &src,
        r#"
 fn main(){
 let mut args=std::env::args().skip(1);
 let mode=args.next().unwrap();
 if mode=="exit"{std::process::exit(1)}
 if mode=="good"{std::fs::write(args.next().unwrap(),std::process::id().to_string()).unwrap();}
 if mode=="old"{std::fs::write("restarted","ok").unwrap();return}
 std::thread::sleep(std::time::Duration::from_millis(800));
 }
 "#,
    )
    .unwrap();
    let exe = base.join("mock.exe");
    assert!(Command::new("rustc")
        .current_dir(base)
        .arg(&src)
        .arg("-o")
        .arg(&exe)
        .status()
        .unwrap()
        .success());
    let old = fs::read(&exe).unwrap();
    let mut new = old.clone();
    new.extend_from_slice(b"new version");
    for (mode, expected) in [
        ("good", Phase::Committed),
        ("exit", Phase::RolledBack),
        ("partial", Phase::RolledBack),
        ("hang", Phase::RecoveryRequired),
    ] {
        let root = base.join(mode);
        let home = base.join(format!("{mode}-state"));
        for p in ["portable.txt", "data/jobs", "extra.dat", "engines/custom"] {
            create(&root.join(p), b"user").unwrap();
        }
        create(&root.join(EXE), &old).unwrap();
        create(&root.join("README.md"), b"old").unwrap();
        let owned = vec![entry(EXE, &old), entry("README.md", b"old")];
        let mut tx = Transaction::begin(&root, &home, TAG, owned.clone()).unwrap();
        let dir = tx.dir();
        let stage = dir.join("stage");
        let files = vec![
            entry(EXE, &new),
            entry("README.md", b"new"),
            entry("engines/new", b"x"),
        ];
        create(&stage.join("engines/new"), b"x").unwrap();
        create(&stage.join("README.md"), b"new").unwrap();
        if mode != "partial" {
            create(&stage.join(EXE), &new).unwrap();
        }
        let mut launches = vec![];
        let now = Instant::now();
        let result = tx.apply(
            files,
            |health| {
                launches.push(health);
                let state = Transaction::load(&root, &home).unwrap().unwrap();
                assert_eq!(
                    state.phase,
                    if health {
                        Phase::PendingHealth
                    } else {
                        Phase::RolledBack
                    }
                );
                assert_eq!(
                    fs::read(root.join(EXE)).unwrap(),
                    if health { &new } else { &old }.as_slice()
                );
                Command::new(root.join(EXE))
                    .current_dir(&root)
                    .arg(if health { mode } else { "old" })
                    .arg(dir.join("healthy"))
                    .spawn()
            },
            if mode == "hang" {
                Duration::from_millis(100)
            } else {
                Duration::from_secs(5)
            },
        );
        assert_eq!(
            Transaction::load(&root, &home).unwrap().unwrap().phase,
            expected
        );
        assert_eq!(root.join(transaction::MARKER).exists(), mode == "hang");
        assert_eq!(dir.join("backup").exists(), mode == "hang");
        if expected == Phase::RolledBack {
            assert_eq!(
                launches,
                if mode == "partial" {
                    vec![false]
                } else {
                    vec![true, false]
                }
            );
            assert_eq!(fs::read(root.join("README.md")).unwrap(), b"old");
            assert!(!root.join("engines/new").exists());
            assert!(matches!(
                Transaction::begin(&root, &home, TAG, owned),
                Err(Rollback)
            ));
            while !root.join("restarted").exists() && now.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(root.join("restarted").exists());
        } else {
            assert_eq!(launches, [true]);
            assert_eq!(fs::read(root.join(EXE)).unwrap(), new);
        }
        assert_eq!(result.is_err(), mode == "hang");
        for p in ["portable.txt", "data/jobs", "extra.dat", "engines/custom"] {
            assert_eq!(fs::read(root.join(p)).unwrap(), b"user");
        }
    }
    std::thread::sleep(Duration::from_millis(900));
}

#[cfg(windows)]
#[test]
fn windows_parent_handoff_verifies_staged_release_before_exit() {
    const TEST: &str =
        "portable::tests::windows_parent_handoff_verifies_staged_release_before_exit";
    let exe = std::env::current_exe().unwrap();
    if let Ok(id) = std::env::var("HINOMO_FIXTURE_HELPER") {
        let public = std::env::var("HINOMO_FIXTURE_PUBLIC").unwrap();
        windows::run(
            &id,
            &BTreeMap::from([("ci".into(), public)]),
            |root, id, health| {
                assert!(health, "unexpected rollback");
                launch(root, id, true)
            },
        )
        .unwrap();
        return;
    }
    if std::env::var_os("HINOMO_FIXTURE_PARENT").is_some() {
        let _lease = startup().unwrap().unwrap();
        let (root, home) = locations(&exe).unwrap();
        let mut tx = Transaction::begin(&root, &home, TAG, inventory(&exe).unwrap()).unwrap();
        let dir = tx.dir();
        let mut manifest = package(&[EXE]).0;
        let new = fs::read(root.parent().unwrap().join("new.exe")).unwrap();
        manifest.files = vec![entry(EXE, &new), entry("README.md", b"replacement")];
        for e in &manifest.files {
            create(
                &dir.join("stage").join(&e.path),
                if e.path == EXE { &new } else { b"replacement" },
            )
            .unwrap();
        }
        let key = SigningKey::from_bytes(
            &ring::rand::generate(&ring::rand::SystemRandom::new())
                .unwrap()
                .expose(),
        );
        let bytes = serde_json::to_vec(&manifest).unwrap();
        create(&dir.join(MANIFEST), &bytes).unwrap();
        create(&dir.join(SIG), &key.sign(&bytes).to_bytes()).unwrap();
        tx.highest = manifest.version;
        tx.transition(Phase::Quiescing).unwrap();
        let helper = dir.join(EXE);
        fs::copy(&exe, &helper).unwrap();
        let mut child = Command::new(helper)
            .current_dir(&dir)
            .args(["--exact", TEST, "--nocapture"])
            .stdout(std::process::Stdio::null())
            .env("HINOMO_FIXTURE_HELPER", &tx.id)
            .env("HINOMO_FIXTURE_PUBLIC", hex(key.verifying_key().as_bytes()))
            .spawn()
            .unwrap();
        for _ in 0..300 {
            assert!(child.try_wait().unwrap().is_none());
            if dir.join("ready").exists() {
                ownership(&root, &tx.old, &manifest.files).unwrap();
                create(&dir.join("go"), tx.id.as_bytes()).unwrap();
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("helper did not acknowledge parent")
    }
    let tmp = fixture_directory();
    let base = tmp.path();
    let root = base.join("install");
    for (path, _, _) in OWNED {
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path);
        create(&root.join(path), &fs::read(source).unwrap()).unwrap();
    }
    let parent = root.join(EXE);
    fs::copy(&exe, &parent).unwrap();
    let source = base.join("new.rs");
    fs::write(
        &source,
        r#"
 fn main(){
 let id=std::env::args().nth(2).unwrap();
 let dir=std::env::current_exe().unwrap().parent().unwrap().to_owned();
 let state=dir.parent().unwrap().join("local/HinomoStudioUpdater");
 let home=std::fs::read_dir(state).unwrap().next().unwrap().unwrap().path();
 std::fs::write(home.join(format!("tx-{id}/healthy")),std::process::id().to_string()).unwrap();
 std::thread::sleep(std::time::Duration::from_millis(450));
 }
 "#,
    )
    .unwrap();
    assert!(Command::new("rustc")
        .current_dir(base)
        .arg(source)
        .args(["-o", "new.exe"])
        .status()
        .unwrap()
        .success());
    assert!(Command::new(&parent)
        .current_dir(&root)
        .args(["--exact", TEST, "--nocapture"])
        .stdout(std::process::Stdio::null())
        .env("LOCALAPPDATA", base.join("local"))
        .env("HINOMO_FIXTURE_PARENT", "1")
        .status()
        .unwrap()
        .success());
    let home = fs::read_dir(base.join("local/HinomoStudioUpdater"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    for _ in 0..300 {
        let state = Transaction::load(&root, &home).unwrap().unwrap();
        if state.phase == Phase::Committed {
            assert_eq!(fs::read(root.join("README.md")).unwrap(), b"replacement");
            assert!(!root.join("NOTICE").exists());
            std::thread::sleep(Duration::from_millis(550));
            return;
        }
        assert!(
            !matches!(state.phase, Phase::RolledBack | Phase::RecoveryRequired),
            "{:?}",
            state.phase
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("handoff failed")
}

#[cfg(windows)]
#[test]
fn interrupted_install_never_starts_mixed_adapters() {
    let exe = std::env::current_exe().unwrap();
    if std::env::var_os("HINOMO_TEST_INTERRUPTED").is_some() {
        let (root, home) = locations(&exe).unwrap();
        let owned = inventory(&exe).unwrap();
        assert_eq!(owned.len(), 35);
        let mut tx = Transaction::begin(&root, &home, TAG, owned.clone()).unwrap();
        tx.new = owned.clone();
        for e in tx
            .new
            .iter_mut()
            .filter(|e| e.path.starts_with("engines/"))
            .take(11)
        {
            *e = entry(&e.path, b"replacement");
            fs::write(root.join(&e.path), b"replacement").unwrap();
            tx.changed.push(e.path.clone());
        }
        assert_eq!(tx.changed.len(), 11);
        let user = ["portable.txt", "data/jobs", "extra.txt", "engines/local.py"];
        for name in user {
            create(&root.join(name), b"user").unwrap();
        }
        for phase in [
            Phase::Applying,
            Phase::RecoveryRequired,
            Phase::PendingHealth,
        ] {
            tx.transition(phase).unwrap();
            let start = startup();
            let confirmation = health();
            assert!(
                matches!(start, Err(Recovery)),
                "{phase:?} startup {start:?}, health {confirmation:?}"
            );
            assert_eq!(confirmation, Err(Recovery));
            assert_eq!(
                Transaction::load(&root, &home).unwrap().unwrap().phase,
                Phase::RecoveryRequired
            );
            for name in user {
                assert_eq!(fs::read(root.join(name)).unwrap(), b"user");
            }
        }
        return;
    }
    let tmp = fixture_directory();
    let root = tmp.path().join("install");
    for (path, _, _) in OWNED {
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path);
        create(&root.join(path), &fs::read(source).unwrap()).unwrap();
    }
    let app = root.join(EXE);
    fs::copy(exe, &app).unwrap();
    let result = Command::new(app)
        .current_dir(&root)
        .args([
            "--exact",
            "portable::tests::interrupted_install_never_starts_mixed_adapters",
            "--nocapture",
        ])
        .env("LOCALAPPDATA", tmp.path().join("local"))
        .env("HINOMO_TEST_INTERRUPTED", "1")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn interrupted_restore_requires_signed_order_backup_and_ownership() {
    // This fixture drops an exclusive lock and immediately tries to reacquire
    // it. Run in isolation on macOS so a parallel test spawning a child cannot
    // temporarily hold an inherited descriptor across that transition.
    #[cfg(target_os = "macos")]
    if std::env::var_os("HINOMO_PORTABLE_RESTORE_CHILD").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "portable::tests::interrupted_restore_requires_signed_order_backup_and_ownership",
                "--nocapture",
            ])
            .env("HINOMO_PORTABLE_RESTORE_CHILD", "1")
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
    let key = SigningKey::from_bytes(
        &ring::rand::generate(&ring::rand::SystemRandom::new())
            .unwrap()
            .expose(),
    );
    let trusted = BTreeMap::from([("ci".into(), hex(key.verifying_key().as_bytes()))]);
    for fault in ["backup", "journal", "changed", "signature", "none"] {
        let tmp = fixture_directory();
        let root = tmp.path().join("install");
        let home = tmp.path().join("journal");
        for (path, _, _) in OWNED {
            let source = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(path);
            create(&root.join(path), &fs::read(source).unwrap()).unwrap();
        }
        let exe = root.join(EXE);
        create(&exe, b"old exe").unwrap();
        let owned = inventory(&exe).unwrap();
        let mut tx = Transaction::begin(&root, &home, TAG, owned.clone()).unwrap();
        let mut m = package(&[EXE]).0;
        m.files = owned.iter().map(|f| entry(&f.path, b"new")).collect();
        let bytes = serde_json::to_vec(&m).unwrap();
        create(&tx.dir().join(MANIFEST), &bytes).unwrap();
        let mut sig = key.sign(&bytes).to_bytes();
        if fault == "signature" {
            sig[0] ^= 1;
        }
        create(&tx.dir().join(SIG), &sig).unwrap();
        tx.new = m.files;
        tx.highest = m.version;
        for f in &owned {
            create(
                &tx.dir().join("backup").join(&f.path),
                &f.checked(&root).unwrap(),
            )
            .unwrap();
        }
        let mut paths: Vec<_> = owned
            .iter()
            .filter(|f| f.path != EXE)
            .map(|f| f.path.clone())
            .collect();
        paths.sort();
        tx.changed = paths[..12].to_vec();
        for path in &paths[..11] {
            fs::write(root.join(path), b"new").unwrap();
        }
        let extras = ["data/local", "portable.txt", "engines/custom"];
        for path in extras {
            create(&root.join(path), b"user").unwrap();
        }
        match fault {
            "backup" => fs::write(tx.dir().join("backup/NOTICE"), b"broken").unwrap(),
            "journal" => tx.changed[0] = "data/local".into(),
            "changed" => fs::write(root.join(&paths[0]), b"user edit").unwrap(),
            _ => {}
        }
        tx.transition(Phase::Applying).unwrap();
        let guard = lock(&home, "update.lock", false).unwrap();
        assert!(matches!(ordinary_start(&root, &home, &trusted), Err(Busy)));
        drop(guard);
        let result = ordinary_start(&root, &home, &trusted);
        let journal = Transaction::load(&root, &home).unwrap().unwrap();
        if fault == "none" {
            result.unwrap();
            assert_eq!(journal.phase, Phase::RolledBack);
            assert_eq!(journal.rejected.as_deref(), Some(TAG));
            ownership(&root, &owned, &[]).unwrap();
        } else {
            assert!(
                matches!(result, Err(Recovery)),
                "expected recovery for {fault}, got {result:?}"
            );
            assert_eq!(journal.phase, Phase::RecoveryRequired);
            assert!(tx.dir().join("backup").is_dir());
            assert_eq!(fs::read(root.join(&paths[10])).unwrap(), b"new");
            if fault == "changed" {
                assert_eq!(fs::read(root.join(&paths[0])).unwrap(), b"user edit");
            }
        }
        for path in extras {
            assert_eq!(fs::read(root.join(path)).unwrap(), b"user");
        }
    }
}

#[cfg(windows)]
#[test]
fn pending_health_requires_helper_target_and_commit() {
    const TEST: &str = "portable::tests::pending_health_requires_helper_target_and_commit";
    let exe = std::env::current_exe().unwrap();
    if let Ok(id) = std::env::var("HINOMO_CONFIRM_TEST_ID") {
        let (root, home) = locations(&exe).unwrap();
        assert!(matches!(ordinary_start(&root, &home, &keys()), Err(Busy)));
        assert!(pending_target(&root, &home, "wrong", CURRENT).is_err());
        pending_target(&root, &home, &id, CURRENT).unwrap();
        let result = confirm_target(&root, &home, &id, CURRENT);
        if std::env::var_os("HINOMO_CONFIRM_TEST_FAIL").is_some() {
            assert_eq!(result, Err(Recovery));
        } else {
            result.unwrap();
        }
        return;
    }
    if let Ok(root) = std::env::var("HINOMO_CONFIRM_TEST_ROOT") {
        let (root, home) = locations(&Path::new(&root).join(EXE)).unwrap();
        let mut tx = Transaction::load(&root, &home).unwrap().unwrap();
        let _guard = lock(&home, "update.lock", false).unwrap();
        let lease = lock(&home, "running.lock", false).unwrap();
        let mut child = Command::new(root.join(EXE))
            .args(["--exact", TEST])
            .env("HINOMO_CONFIRM_TEST_ID", &tx.id)
            .spawn()
            .unwrap();
        let start = std::time::Instant::now();
        while !tx.dir().join("healthy").exists() {
            assert!(
                child.try_wait().unwrap().is_none() && start.elapsed() < Duration::from_secs(12)
            );
            std::thread::sleep(Duration::from_millis(25));
        }
        tx.transition(if std::env::var_os("HINOMO_CONFIRM_TEST_FAIL").is_some() {
            Phase::RecoveryRequired
        } else {
            Phase::Committed
        })
        .unwrap();
        drop(lease);
        assert!(child.wait().unwrap().success());
        return;
    }
    for fail in [false, true] {
        let tmp = fixture_directory();
        let root = tmp.path().join("install");
        let local = tmp.path().join("local");
        let home = local
            .join("HinomoStudioUpdater")
            .join(hash(root.as_os_str().as_encoded_bytes()));
        for (path, _, _) in OWNED {
            let source = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(path);
            create(&root.join(path), &fs::read(source).unwrap()).unwrap();
        }
        let app = root.join(EXE);
        fs::copy(&exe, &app).unwrap();
        let mut tx = Transaction::begin(&root, &home, TAG, inventory(&app).unwrap()).unwrap();
        tx.tag = format!("v{CURRENT}");
        tx.new = tx.old.clone();
        tx.old = vec![entry(EXE, b"older executable")];
        tx.transition(Phase::Applying).unwrap();
        tx.transition(Phase::PendingHealth).unwrap();
        directory(&tx.dir()).unwrap();
        let helper = tx.dir().join(EXE);
        fs::copy(&exe, &helper).unwrap();
        let mut cmd = Command::new(helper);
        cmd.args(["--exact", TEST, "--nocapture"])
            .env("LOCALAPPDATA", &local)
            .env("HINOMO_CONFIRM_TEST_ROOT", &root);
        if fail {
            cmd.env("HINOMO_CONFIRM_TEST_FAIL", "1");
        }
        let result = cmd.output().unwrap();
        assert!(
            result.status.success(),
            "{} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }
}

#[cfg(windows)]
#[test]
fn moved_install_blocks_incomplete_updates_and_accepts_verified_completion() {
    use Phase::*;
    let exe = std::env::current_exe().unwrap();
    let user = ["portable.txt", "data/jobs", "extra.txt", "engines/local.py"];
    if let Ok(expected) = std::env::var("HINOMO_TEST_MOVED") {
        let root = exe.parent().unwrap();
        let start = startup();
        let confirmation = health();
        if expected == "blocked" {
            assert!(
                matches!(start, Err(Recovery)),
                "startup {start:?}, health {confirmation:?}"
            );
            assert_eq!(confirmation, Err(Recovery));
        } else {
            assert!(start.unwrap().is_some());
            confirmation.unwrap();
        }
        for name in user {
            assert_eq!(fs::read(root.join(name)).unwrap(), b"user");
        }
        return;
    }
    for phase in [Applying, RecoveryRequired, Committed, RolledBack] {
        let tmp = fixture_directory();
        let root = tmp.path().join("install");
        let local = tmp.path().join("local");
        let home = local
            .join("HinomoStudioUpdater")
            .join(hash(root.as_os_str().as_encoded_bytes()));
        for (path, _, _) in OWNED {
            let source = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(path);
            create(&root.join(path), &fs::read(source).unwrap()).unwrap();
        }
        for name in user {
            create(&root.join(name), b"user").unwrap();
        }
        let app = root.join(EXE);
        fs::copy(&exe, &app).unwrap();
        let owned = inventory(&app).unwrap();
        assert_eq!(owned.len(), 35);
        let mut tx = Transaction::begin(&root, &home, TAG, owned.clone()).unwrap();
        tx.new = owned.clone();
        for e in tx
            .new
            .iter_mut()
            .filter(|e| e.path.starts_with("engines/"))
            .take(11)
        {
            *e = entry(&e.path, b"replacement");
        }
        tx.transition(Applying).unwrap();
        let replacement = hash(b"replacement");
        for e in tx.new.iter().filter(|e| e.sha256 == replacement) {
            tx.changed.push(e.path.clone());
            tx.save().unwrap();
            fs::write(root.join(&e.path), b"replacement").unwrap();
        }
        assert_eq!(tx.changed.len(), 11);
        match phase {
            Applying => {}
            RecoveryRequired => tx.transition(RecoveryRequired).unwrap(),
            Committed => {
                tx.transition(PendingHealth).unwrap();
                tx.transition(Committed).unwrap();
            }
            RolledBack => {
                for e in &owned {
                    if tx.changed.contains(&e.path) {
                        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
                            .join("../..")
                            .join(&e.path);
                        fs::copy(source, root.join(&e.path)).unwrap();
                    }
                }
                tx.transition(RolledBack).unwrap();
            }
            _ => unreachable!(),
        }
        let moved = tmp.path().join("renamed");
        fs::rename(&root, &moved).unwrap();
        let blocked = matches!(phase, Applying | RecoveryRequired);
        let result=Command::new(moved.join(EXE)).current_dir(&moved)
            .args(["--exact","portable::tests::moved_install_blocks_incomplete_updates_and_accepts_verified_completion","--nocapture"])
            .env("LOCALAPPDATA",&local).env("HINOMO_TEST_MOVED",if blocked{"blocked"}else{"ready"})
            .output().unwrap();
        assert!(
            result.status.success(),
            "{phase:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(moved.join(transaction::MARKER).exists(), blocked);
        for name in user {
            assert_eq!(fs::read(moved.join(name)).unwrap(), b"user");
        }
    }
}

#[test]
fn pending_marker_must_match_the_journal_and_never_replace_user_files() {
    let tmp = fixture_directory();
    let root = tmp.path().join("install");
    let home = tmp.path().join("journal");
    let marker = root.join(transaction::MARKER);
    create(&root.join(EXE), b"desktop").unwrap();
    let mut tx = Transaction::begin(&root, &home, TAG, vec![entry(EXE, b"desktop")]).unwrap();
    tx.new = tx.old.clone();
    create(&marker, b"user").unwrap();
    assert!(tx.transition(Phase::Applying).is_err());
    assert_eq!(fs::read(&marker).unwrap(), b"user");
    assert!(matches!(
        ordinary_start(&root, &home, &keys()),
        Err(Recovery)
    ));
    fs::remove_file(&marker).unwrap();
    tx.transition(Phase::Applying).unwrap();
    tx.transition(Phase::PendingHealth).unwrap();
    let valid = fs::read(&marker).unwrap();
    for field in ["transaction_id", "target_tag", "updater_home_id"] {
        let mut data: serde_json::Value = serde_json::from_slice(&valid).unwrap();
        data[field] = "mismatch".into();
        let bytes = serde_json::to_vec(&data).unwrap();
        fs::write(&marker, &bytes).unwrap();
        assert!(matches!(
            ordinary_start(&root, &home, &keys()),
            Err(Recovery)
        ));
        assert!(matches!(
            Transaction::load_for_start(&root, &home),
            Err(Recovery)
        ));
        assert_eq!(tx.transition(Phase::Committed), Err(Recovery));
        assert_eq!(fs::read(&marker).unwrap(), bytes);
    }
    fs::write(&marker, b"{").unwrap();
    assert!(matches!(
        ordinary_start(&root, &home, &keys()),
        Err(Recovery)
    ));
    fs::remove_file(&marker).unwrap();
    assert!(matches!(
        Transaction::load_for_start(&root, &home),
        Err(Recovery)
    ));
    fs::write(&marker, valid).unwrap();
    fs::write(root.join(EXE), b"modified").unwrap();
    assert_eq!(tx.transition(Phase::Committed), Err(Conflict));
    assert!(marker.is_file());
    fs::write(root.join(EXE), b"desktop").unwrap();
    tx.transition(Phase::Committed).unwrap();
    assert!(!marker.exists());
}
