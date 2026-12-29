use super::{tail_text, InstallerError, STDERR_TAIL_BYTES};
use serde::{Deserialize, Serialize};
use std::{
    ffi::{OsStr, OsString},
    future::Future,
    io,
    path::Path,
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    time::{self, Instant},
};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallPhase {
    PreparingUv,
    CreatingEnvironment,
    InstallingPackages,
    Finalizing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProgressScope {
    Overall,
    CurrentFile,
    Indeterminate,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstallProgress {
    pub phase: InstallPhase,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_total: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress_scope: Option<ProgressScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub downloaded_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_bytes_per_sec: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eta_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_item: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancellable: Option<bool>,
}

impl InstallProgress {
    pub fn simple(phase: InstallPhase, message: impl Into<String>) -> Self {
        Self {
            phase,
            message: message.into(),
            step_index: None,
            step_total: None,
            percent: None,
            progress_scope: None,
            downloaded_bytes: None,
            total_bytes: None,
            speed_bytes_per_sec: None,
            eta_seconds: None,
            current_item: None,
            target_path: None,
            cancellable: None,
        }
    }

    fn set_download(&mut self, sizes: Option<&str>) {
        self.progress_scope = Some(ProgressScope::Indeterminate);
        self.percent = None;
        self.downloaded_bytes = None;
        self.total_bytes = None;
        let Some(sizes) = sizes else { return };
        let (done, total) = match sizes.split_once('/') {
            Some((done, total)) => (parse_size(done), total),
            None => (None, sizes),
        };
        let Some(total) = parse_size(total).filter(|n| *n > 0) else {
            return;
        };
        self.progress_scope = Some(ProgressScope::CurrentFile);
        self.total_bytes = Some(total);
        if let Some(done) = done.filter(|n| *n <= total) {
            self.downloaded_bytes = Some(done);
            self.percent = Some(100.0 * (done as f64 / total as f64));
        }
    }
}

fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim();
    let (number, unit) = text.split_at(text.find(char::is_alphabetic)?);
    let scale: u64 = match unit {
        "B" | "bytes" => 1,
        "KiB" => 1 << 10,
        "MiB" => 1 << 20,
        "GiB" => 1 << 30,
        _ => return None,
    };
    let bytes = number.trim().parse::<f64>().ok()? * scale as f64;
    (0.0..u64::MAX as f64)
        .contains(&bytes)
        .then(|| bytes.round() as u64)
}

pub(super) struct Reporter<F> {
    cancel: CancellationToken,
    emit: F,
    current: InstallProgress,
    started: Instant,
    next: Instant,
}

const HEARTBEAT: Duration = Duration::from_secs(2);

impl<F: FnMut(InstallProgress)> Reporter<F> {
    pub(super) fn new(cancel: CancellationToken, target: &Path, emit: F) -> Self {
        let started = Instant::now();
        let mut current = InstallProgress::simple(InstallPhase::PreparingUv, "locating uv");
        current.target_path = Some(target.to_string_lossy().into_owned());
        current.step_total = Some(4);
        current.progress_scope = Some(ProgressScope::Indeterminate);
        current.cancellable = Some(true);
        Self {
            cancel,
            emit,
            current,
            started,
            next: started + HEARTBEAT,
        }
    }

    pub(super) fn check(&self) -> Result<(), InstallerError> {
        if self.cancel.is_cancelled() {
            Err(InstallerError::Cancelled)
        } else {
            Ok(())
        }
    }

    pub(super) fn phase(
        &mut self,
        phase: InstallPhase,
        message: impl Into<String>,
    ) -> Result<(), InstallerError> {
        self.check()?;
        self.current.phase = phase;
        self.current.step_index = Some(match phase {
            InstallPhase::PreparingUv => 1,
            InstallPhase::CreatingEnvironment => 2,
            InstallPhase::InstallingPackages => 3,
            InstallPhase::Finalizing => 4,
        });
        self.current.message = message.into();
        self.current.current_item = None;
        self.current.set_download(None);
        self.send();
        self.check()
    }

    fn send(&mut self) {
        (self.emit)(self.current.clone());
        self.next = Instant::now() + HEARTBEAT;
    }

    pub(super) async fn wait<T>(
        &mut self,
        future: impl Future<Output = Result<T, InstallerError>>,
    ) -> Result<T, InstallerError> {
        tokio::pin!(future);
        loop {
            tokio::select! {
                biased;
                _ = self.cancel.cancelled() => return Err(InstallerError::Cancelled),
                _ = time::sleep_until(self.next) => {
                    let mut update = self.current.clone();
                    update.message.push_str(&format!(" ({}s elapsed)", self.started.elapsed().as_secs()));
                    (self.emit)(update);
                    self.next = Instant::now() + HEARTBEAT;
                }
                result = &mut future => return result,
            }
        }
    }

    pub(super) async fn blocking_source(
        &mut self,
        work: impl FnOnce(Arc<AtomicBool>) -> Result<(), InstallerError> + Send + 'static,
    ) -> Result<(), InstallerError> {
        self.check()?;
        let flag = Arc::new(AtomicBool::new(false));
        let worker_flag = flag.clone();
        let mut task = tokio::task::spawn_blocking(move || work(worker_flag));
        let result = self.wait(async { Ok((&mut task).await) }).await;
        match result {
            Ok(joined) => joined.map_err(|_| InstallerError::PathEscape)?,
            Err(cancelled) => {
                // Dropping a blocking task detaches it and would release the installation lock too early.
                flag.store(true, Ordering::Release);
                match task.await.map_err(|_| InstallerError::PathEscape)? {
                    Ok(()) | Err(InstallerError::Cancelled) => Err(cancelled),
                    Err(other) => Err(other),
                }
            }
        }
    }

    fn line(&mut self, bytes: &[u8]) {
        let text = String::from_utf8_lossy(bytes);
        let line = text.trim();
        let mut words = line.split_whitespace();
        let (Some(action), Some(item)) = (words.next(), words.next()) else {
            return;
        };
        let package = match action {
            "Downloading" | "Downloaded" | "Installing" | "Building" | "Built" => {
                Some(item.to_owned())
            }
            "Resolved" | "Prepared" | "Installed" | "Audited" | "Uninstalled" => None,
            _ => return,
        };
        if line.contains("://") || line.chars().any(char::is_control) {
            return;
        }
        let sizes = line
            .strip_suffix(')')
            .and_then(|s| s.rsplit_once('('))
            .map(|(_, sizes)| sizes);
        self.current
            .set_download(sizes.filter(|_| action == "Downloading"));
        self.current.message = line.to_owned();
        self.current.current_item = package;
        self.send();
    }

    pub(super) async fn run_uv_streaming(
        &mut self,
        uv: &Path,
        step: &'static str,
        args: &[OsString],
        environment: &[(&str, &OsStr)],
    ) -> Result<(), InstallerError> {
        self.check()?;
        let mut command = crate::background_command(uv);
        command
            .args(args)
            .envs(environment.iter().copied())
            .env_remove("VIRTUAL_ENV")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn()?;
        let pid = child
            .id()
            .ok_or_else(|| io::Error::other("uv process ID unavailable"))?;
        #[cfg(windows)]
        let job = attach_job(&child);
        let mut stdout = child.stdout.take().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let mut out = Output::default();
        let mut err = Output::default();
        let mut tail = Vec::new();
        let result = async {
            while !out.eof || !err.eof {
                let (is_err, n) = self
                    .wait(async {
                        tokio::select! {
                            n = stdout.read(&mut out.buffer), if !out.eof => Ok((false, n?)),
                            n = stderr.read(&mut err.buffer), if !err.eof => Ok((true, n?)),
                        }
                    })
                    .await?;
                if is_err {
                    tail.extend_from_slice(&err.buffer[..n]);
                    tail.drain(..tail.len().saturating_sub(STDERR_TAIL_BYTES));
                    err.consume(n, |line| self.line(line));
                } else {
                    out.consume(n, |line| self.line(line));
                }
            }
            self.wait(async { Ok(child.wait().await?) }).await
        }
        .await;
        let status = match result {
            Ok(status) => status,
            Err(error) => {
                #[cfg(windows)]
                if let Some(job) = job {
                    drop(job);
                } else {
                    let system =
                        std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
                    let result =
                        crate::background_command(Path::new(&system).join("System32/taskkill.exe"))
                            .args(["/T", "/F", "/PID", &pid.to_string()])
                            .kill_on_drop(true)
                            .output()
                            .await?;
                    if !result.status.success() && child.try_wait()?.is_none() {
                        child.kill().await?;
                        return Err(io::Error::other("failed to terminate uv process tree").into());
                    }
                }
                #[cfg(unix)]
                unsafe {
                    libc::kill(-(pid as i32), libc::SIGKILL);
                }
                let _ = child.kill().await;
                return Err(error);
            }
        };
        if !status.success() {
            return Err(InstallerError::UvFailed {
                step,
                code: status.code(),
                stderr_tail: tail_text(&tail),
            });
        }
        self.check()
    }
}

struct Output {
    buffer: [u8; 4096],
    line: Vec<u8>,
    eof: bool,
}

impl Default for Output {
    fn default() -> Self {
        Self {
            buffer: [0; 4096],
            line: Vec::new(),
            eof: false,
        }
    }
}

impl Output {
    fn consume(&mut self, n: usize, mut emit: impl FnMut(&[u8])) {
        self.eof = n == 0;
        for &byte in &self.buffer[..n] {
            if matches!(byte, b'\n' | b'\r') {
                emit(&self.line);
                self.line.clear();
            } else if self.line.len() < STDERR_TAIL_BYTES {
                self.line.push(byte);
            }
        }
        if self.eof {
            emit(&self.line);
        }
    }
}

#[cfg(windows)]
fn attach_job(child: &tokio::process::Child) -> Option<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::*;
    let process = child.raw_handle()?;
    // The job also owns descendants that outlive the uv wrapper.
    unsafe {
        let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if raw.is_null() {
            return None;
        }
        let job = OwnedHandle::from_raw_handle(raw);
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            &info as *const _ as _,
            std::mem::size_of_val(&info) as u32,
        ) == 0
            || AssignProcessToJobObject(raw, process) == 0
        {
            return None;
        }
        Some(job)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::installer::{tests::fixture, EngineFolderKind, MARKER_FILE};
    use std::fs;

    #[tokio::test]
    async fn cancellation_joins_source_worker_before_retry() {
        let f = fixture(false);
        let id = "watermark-lama";
        let lock = f.installer.lock_engine(id).unwrap();
        let cancel = CancellationToken::new();
        let mut progress = Reporter::new(cancel.clone(), Path::new("source"), |_| {});
        let finished = Arc::new(AtomicBool::new(false));
        let worker_done = finished.clone();
        let result = progress
            .blocking_source(move |flag| {
                cancel.cancel();
                let start = Instant::now();
                while !flag.load(Ordering::Acquire) {
                    assert!(start.elapsed() < Duration::from_secs(5));
                    std::thread::sleep(Duration::from_millis(1));
                }
                std::thread::sleep(Duration::from_millis(20));
                worker_done.store(true, Ordering::Release);
                Err(InstallerError::Cancelled)
            })
            .await;
        assert!(matches!(result, Err(InstallerError::Cancelled)));
        assert!(finished.load(Ordering::Acquire));
        drop(lock);
        assert!(f.installer.lock_engine(id).is_ok());
    }

    #[test]
    fn simple_progress_is_wire_compatible() {
        let old = serde_json::json!({"phase":"installing_packages","message":"busy"});
        let event = InstallProgress::simple(InstallPhase::InstallingPackages, "busy");
        assert_eq!(
            serde_json::from_value::<InstallProgress>(old.clone()).unwrap(),
            event
        );
        assert_eq!(serde_json::to_value(event).unwrap(), old);
    }

    #[test]
    fn file_progress_uses_only_reported_sizes() {
        let mut events = Vec::new();
        let mut reporter = Reporter::new(CancellationToken::new(), Path::new("test"), |p| {
            events.push(p)
        });
        reporter.line(b"Downloading torch (12.5MiB)");
        reporter.line(b"Downloading torch (2MiB/8MiB)");
        reporter.line(b"Prepared 1 package");
        assert_eq!(events[0].total_bytes, Some(13_107_200));
        assert_eq!(events[0].percent, None);
        assert_eq!(events[1].progress_scope, Some(ProgressScope::CurrentFile));
        assert_eq!(events[1].percent, Some(25.0));
        assert_eq!(events[2].progress_scope, Some(ProgressScope::Indeterminate));
        assert_eq!(events[2].total_bytes, None);
        assert_eq!(events[2].percent, None);
    }

    #[cfg(windows)]
    fn running(pid: u32) -> bool {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, GetLastError, WAIT_TIMEOUT},
            System::Threading::{OpenProcess, WaitForSingleObject},
        };
        unsafe {
            let handle = OpenProcess(0x00100000, 0, pid);
            if handle.is_null() {
                assert_eq!(GetLastError(), 87);
                return false;
            }
            let status = WaitForSingleObject(handle, 0);
            CloseHandle(handle);
            assert!(matches!(status, 0 | WAIT_TIMEOUT));
            status == WAIT_TIMEOUT
        }
    }

    #[cfg(unix)]
    fn running(pid: u32) -> bool {
        #[cfg(target_os = "linux")]
        if fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| {
            s.rsplit_once(") ")
                .is_some_and(|(_, rest)| rest.starts_with('Z'))
        }) {
            return false;
        }
        unsafe { libc::kill(pid as i32, 0) == 0 }
    }

    #[tokio::test]
    async fn cancel_silent_uv_tree_and_retry_with_cache() {
        let fixture = fixture(true);
        let installer = &fixture.installer;
        let id = "watermark-lama";
        let script = fixture.fake_dir().join("uv_fake.py");
        let original = fs::read_to_string(&script).unwrap();
        fs::write(
            &script,
            format!(
                r#"{original}
if args[0] == "sync":
    import subprocess, time
    cache = Path(os.environ["UV_CACHE_DIR"])
    cache.mkdir(exist_ok=True)
    (cache / "partial").write_bytes(b"reusable")
    child = subprocess.Popen([sys.executable, "-c", """
import subprocess, sys, os, time
from pathlib import Path
grandchild = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(30)'])
Path(sys.argv[1]).write_text(str(os.getpid()) + ' ' + str(grandchild.pid))
time.sleep(30)
""", str(here / "descendants")])
    while not (here / "descendants").exists():
        time.sleep(0.01)
    (here / "parent").write_text(str(os.getpid()))
    print("Resolved 3 packages", flush=True)
    print("Downloading torch (12MiB)", file=sys.stderr, flush=True)
    time.sleep(30)
"#
            ),
        )
        .unwrap();
        let dir = installer.envs_root().join(id);
        let cache = installer.data_root.join("uv-cache/partial");
        let token = CancellationToken::new();
        let mut events = Vec::new();
        let result = time::timeout(
            Duration::from_secs(12),
            installer.install_cancellable(id, true, token.clone(), |e| {
                if e.message.contains("elapsed") && fixture.fake_dir().join("parent").exists() {
                    assert!(dir.join(".venv/payload.bin").is_file());
                    token.cancel();
                }
                events.push(e);
            }),
        )
        .await
        .unwrap();
        assert!(
            matches!(result, Err(InstallerError::Cancelled)),
            "{result:?}"
        );
        assert!(events.iter().any(|e| e.message == "Resolved 3 packages"));
        assert!(events
            .iter()
            .any(|e| e.current_item.as_deref() == Some("torch") && e.step_index == Some(3)));
        assert!(events.iter().all(|e| e.step_total == Some(4)
            && e.percent.is_none()
            && e.cancellable == Some(true)
            && e.target_path.as_deref() == dir.to_str()));
        let pids: Vec<u32> = ["parent", "descendants"]
            .into_iter()
            .flat_map(|name| {
                fs::read_to_string(fixture.fake_dir().join(name))
                    .unwrap()
                    .split_whitespace()
                    .map(|s| s.parse::<u32>().unwrap())
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(pids.len(), 3);
        time::timeout(Duration::from_secs(3), async {
            while pids.iter().copied().any(running) {
                time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("orphaned mock uv process");
        assert!(!dir.exists());
        assert_eq!(fs::read(&cache).unwrap(), b"reusable");
        fs::write(script, original).unwrap();
        installer.install(id, true, |_| {}).await.unwrap();
        assert_eq!(
            installer
                .resolve_engine_folder(id, EngineFolderKind::Runtime)
                .unwrap()
                .canonicalize()
                .unwrap(),
            dir.canonicalize().unwrap()
        );
        let marker = fs::read(dir.join(MARKER_FILE)).unwrap();
        let token = CancellationToken::new();
        let result = installer
            .install_cancellable(id, true, token.clone(), |_| token.cancel())
            .await;
        assert!(matches!(result, Err(InstallerError::Cancelled)));
        assert_eq!(fs::read(dir.join(MARKER_FILE)).unwrap(), marker);
        assert!(installer.status(id).unwrap().installed);
        assert_eq!(fs::read(cache).unwrap(), b"reusable");
    }
}
