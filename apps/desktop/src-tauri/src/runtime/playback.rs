//! Short, bounded WebM buffers for the checkpoint viewer. No temporary media,
//! HTTP server or model execution is needed to play lossless FFV1 in WebView2.
use super::AppRuntime;
use hinomo_runtime::persistence::CheckpointFile;
use std::{io, path::Path, process::Stdio, sync::Arc, time::Duration};
use tokio::{
    io::AsyncReadExt,
    process::{ChildStdout, Command},
    sync::{mpsc, Mutex},
    task::JoinHandle,
    time::timeout,
};
use uuid::Uuid;

type Chunk = Result<Vec<u8>, String>;
const IDLE: Duration = Duration::from_secs(30);
const MAX_CHUNK: usize = 192 * 1024;
const VIEW_FILTER: &str = concat!(
    "setpts=PTS-STARTPTS,scale=w='min(iw,1024)':h='min(ih,1024)':",
    "force_original_aspect_ratio=decrease:force_divisible_by=2,format=yuv420p"
);

pub(super) struct Session {
    id: String,
    reader: Arc<Mutex<mpsc::Receiver<Chunk>>>,
    worker: JoinHandle<()>,
}

impl Drop for Session {
    fn drop(&mut self) {
        // Also drops the kill-on-drop FFmpeg child if a seek replaces a blocked read.
        self.worker.abort();
    }
}

impl AppRuntime {
    pub fn start_checkpoint_playback(
        self: &Arc<Self>,
        file: CheckpointFile,
        start_ms: u64,
    ) -> Result<String, String> {
        let work = self.begin_protected_work()?;
        let tools = self.current_media_tools();
        let runtime = self.clone();
        let mut current = self.playback.lock().map_err(|_| "Player unavailable")?;
        let (tx, rx) = mpsc::channel(2);
        let id = Uuid::new_v4().to_string();
        let worker = tokio::spawn(async move {
            let _work = work;
            // Command arguments come from a fresh, validated database entry.
            let verified =
                tokio::task::spawn_blocking(move || runtime.resolve_checkpoint(&file)).await;
            let result = match verified {
                Ok(Ok(file)) => stream(tools.ffmpeg_path(), &file.path, start_ms, &tx).await,
                Ok(Err(error)) => Err(error),
                Err(_) => Err("Could not verify checkpoint".into()),
            };
            // Empty bytes mark a clean end. A closed channel is an interruption.
            let _ = timeout(IDLE, tx.send(result.map(|()| Vec::new()))).await;
        });
        *current = Some(Session {
            id: id.clone(),
            reader: Arc::new(Mutex::new(rx)),
            worker,
        });
        Ok(id)
    }

    pub async fn read_checkpoint_playback(&self, id: &str) -> Chunk {
        let reader = self
            .playback
            .lock()
            .map_err(|_| "Player unavailable")?
            .as_ref()
            .filter(|session| session.id == id)
            .map(|session| session.reader.clone())
            .ok_or("Playback stopped")?;
        let mut guard = reader.lock().await;
        guard.recv().await.ok_or("Playback interrupted")?
    }

    pub fn stop_checkpoint_playback(&self, id: &str) -> Result<(), String> {
        let mut current = self.playback.lock().map_err(|_| "Player unavailable")?;
        if current.as_ref().is_some_and(|session| session.id == id) {
            *current = None;
        }
        Ok(())
    }
}

// Windows pipe reads can return just a few KiB. Coalesce them without waiting
// for a full chunk when the video is static or decoding is slow.
async fn read_chunk(stdout: &mut ChildStdout) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; MAX_CHUNK];
    let mut used = stdout.read(&mut bytes).await?;
    if used > 0 {
        let fill = async {
            while used < MAX_CHUNK {
                let count = stdout.read(&mut bytes[used..]).await?;
                if count == 0 {
                    break;
                }
                used += count;
            }
            Ok::<_, io::Error>(())
        };
        if let Ok(result) = timeout(Duration::from_millis(45), fill).await {
            result?;
        }
    }
    bytes.truncate(used);
    Ok(bytes)
}

async fn stream(
    ffmpeg: &Path,
    path: &Path,
    start_ms: u64,
    tx: &mpsc::Sender<Chunk>,
) -> Result<(), String> {
    let seek = format!("{}.{:03}", start_ms / 1000, start_ms % 1000);
    let mut child = Command::from(hinomo_core::background_command(ffmpeg))
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-ss",
            &seek,
        ])
        .args(["-threads", "3", "-filter_threads", "2", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-an", "-sn", "-dn", "-map_metadata", "-1"])
        .args([
            "-vf",
            VIEW_FILTER,
            "-c:v",
            "libvpx",
            "-deadline",
            "realtime",
        ])
        .args(["-cpu-used", "6", "-threads", "3", "-lag-in-frames", "0"])
        .args(["-auto-alt-ref", "0", "-b:v", "4M", "-crf", "12", "-g", "30"])
        .args(["-f", "webm", "-live", "1", "-cluster_time_limit", "250"])
        .args(["-flush_packets", "1", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut stdout = child.stdout.take().ok_or("Missing video stream")?;
    loop {
        // Keep both ends bounded. A lost WebView cannot leave a worker running.
        let permit = timeout(IDLE, tx.reserve())
            .await
            .map_err(|_| "Player idle")?
            .map_err(|_| "Playback stopped")?;
        let bytes = timeout(IDLE, read_chunk(&mut stdout))
            .await
            .map_err(|_| "Decoder timed out")?
            .map_err(|e| e.to_string())?;
        if bytes.is_empty() {
            break;
        }
        permit.send(Ok(bytes));
    }
    let status = timeout(Duration::from_secs(5), child.wait())
        .await
        .map_err(|_| "Decoder timed out")?
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("FFmpeg could not stream WebM (libvpx)".into());
    }
    Ok(())
}
