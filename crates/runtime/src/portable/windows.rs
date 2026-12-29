use super::*;
use std::{
    ffi::OsString,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
};
use windows_sys::Win32::{
    Foundation::{INVALID_HANDLE_VALUE, WAIT_OBJECT_0},
    System::{Diagnostics::ToolHelp::*, Threading::*},
};

pub(super) fn parent() -> Result<(OwnedHandle, PathBuf)> {
    // The kernel parent and its open process handle bind this request to the running installation.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        require(snapshot != INVALID_HANDLE_VALUE)?;
        let snapshot = OwnedHandle::from_raw_handle(snapshot);
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..std::mem::zeroed()
        };
        let mut found = Process32FirstW(snapshot.as_raw_handle(), &mut entry);
        while found != 0 && entry.th32ProcessID != std::process::id() {
            found = Process32NextW(snapshot.as_raw_handle(), &mut entry);
        }
        require(found != 0)?;
        let process = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            entry.th32ParentProcessID,
        );
        require(!process.is_null())?;
        let handle = OwnedHandle::from_raw_handle(process);
        let mut path = vec![0u16; 32768];
        let mut len = path.len() as u32;
        require(QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len) != 0)?;
        Ok((handle, OsString::from_wide(&path[..len as usize]).into()))
    }
}

pub fn helper(id: &str) -> Result<()> {
    run(id, &keys(), launch)
}

pub(super) fn run(
    id: &str,
    trusted: &BTreeMap<String, String>,
    launch: impl Fn(&Path, &str, bool) -> io::Result<std::process::Child>,
) -> Result<()> {
    let (process, exe) = parent()?;
    let (root, home) = locations(&exe)?;
    let mut tx = Transaction::load(&root, &home)?.ok_or(Security)?;
    let helper = std::env::current_exe()?;
    require(tx.id == id && helper == tx.dir().join(EXE))?;
    tx.verify_again(&helper, trusted)?;
    create(
        &tx.dir().join("ready"),
        std::process::id().to_string().as_bytes(),
    )?;
    if unsafe { WaitForSingleObject(process.as_raw_handle(), 30000) } != WAIT_OBJECT_0 {
        if let Ok(_guard) = lock(&home, "update.lock", false) {
            if Transaction::load(&root, &home)?
                .is_some_and(|t| t.id == id && t.phase == Phase::Quiescing)
            {
                tx.transition(Phase::Staged)?;
            }
        }
        return Err(Busy);
    }
    drop(process);
    let _lock = lock(&home, "update.lock", false)?;
    require(read(&tx.dir().join("go"), 64)? == id.as_bytes())?;
    let lease = match lock(&home, "running.lock", false) {
        Ok(l) => l,
        Err(e) => {
            tx.transition(Phase::Staged)?;
            return Err(e);
        }
    };
    let result = (|| {
        let m = tx.verify_again(&helper, trusted)?;
        let mut lease = Some(lease);
        let outcome = tx.apply(
            m.files,
            |health| {
                if !health {
                    lease.take();
                }
                launch(&root, id, health)
            },
            Duration::from_secs(60),
        );
        drop(lease);
        outcome
    })();
    if result.is_err() && !matches!(tx.phase, Phase::RolledBack | Phase::Committed) {
        tx.transition(Phase::RecoveryRequired)?;
    }
    result
}
