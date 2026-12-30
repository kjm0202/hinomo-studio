use crate::supervisor::is_link;
use hinomo_media::{MediaTools, MediaToolsSource, VideoBackend, VideoCodec};
use serde::Serialize;
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

const FFMPEG_RELEASE_BASE: &str =
    "https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/latest";
const WIN64_ASSET_NAME: &str = "ffmpeg-master-latest-win64-lgpl.zip";
const CHECKSUMS_ASSET_NAME: &str = "checksums.sha256";
const MAX_FFMPEG_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;
const STDERR_TAIL_BYTES: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FfmpegStatus {
    pub available: bool,
    pub source: MediaToolsSource,
    pub ffmpeg_path: Option<PathBuf>,
    pub ffprobe_path: Option<PathBuf>,
    pub version: Option<String>,
    pub auto_install_supported: bool,
    pub video_backend: VideoBackend,
    pub supported_codecs: Vec<VideoCodec>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FfmpegInstallPhase {
    Downloading,
    Verifying,
    Extracting,
    Finalizing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FfmpegInstallProgress {
    pub phase: FfmpegInstallPhase,
    pub message: String,
    pub percent: Option<u8>,
}

pub fn auto_install_supported() -> bool {
    cfg!(all(windows, target_arch = "x86_64"))
}

pub fn detect_ffmpeg_status(
    app_dir: Option<&Path>,
    data_dir: &Path,
    current: Option<&MediaTools>,
) -> FfmpegStatus {
    detect_with_tools(app_dir, data_dir, current).0
}

pub fn detect_with_tools(
    app_dir: Option<&Path>,
    data_dir: &Path,
    current: Option<&MediaTools>,
) -> (FfmpegStatus, Option<MediaTools>) {
    let detected = MediaTools::discover_verified(app_dir, Some(data_dir)).or_else(|| {
        let tools = current?;
        Some((
            tools.clone(),
            MediaToolsSource::SystemPath,
            tools.probe_version()?,
        ))
    });
    let Some((tools, source, version)) = detected else {
        return (
            FfmpegStatus {
                available: false,
                source: MediaToolsSource::Missing,
                ffmpeg_path: None,
                ffprobe_path: None,
                version: None,
                auto_install_supported: auto_install_supported(),
                video_backend: VideoBackend::native(),
                supported_codecs: vec![],
            },
            None,
        );
    };
    let status = FfmpegStatus {
        available: true,
        source,
        ffmpeg_path: Some(tools.ffmpeg_path().to_path_buf()),
        ffprobe_path: Some(tools.ffprobe_path().to_path_buf()),
        version: Some(version),
        auto_install_supported: auto_install_supported(),
        video_backend: tools.video_backend(),
        supported_codecs: tools.supported_codecs().to_vec(),
    };
    (status, Some(tools))
}

pub async fn install_managed_ffmpeg<F>(
    data_dir: &Path,
    on_progress: F,
) -> Result<(MediaTools, FfmpegStatus), String>
where
    F: Fn(FfmpegInstallProgress) + Send + Sync,
{
    if !auto_install_supported() {
        return Err(
            "Automatic FFmpeg installation is supported on Windows x64. Please install ffmpeg and ffprobe via your package manager and add them to PATH."
                .into(),
        );
    }

    let client = reqwest::Client::builder()
        .user_agent("hinomo-studio-ffmpeg-installer")
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|error| format!("FFmpeg HTTP client initialization failed: {error}"))?;

    on_progress(FfmpegInstallProgress {
        phase: FfmpegInstallPhase::Downloading,
        message: "Fetching FFmpeg checksum manifest".into(),
        percent: Some(0),
    });

    let checksums_url = format!("{FFMPEG_RELEASE_BASE}/{CHECKSUMS_ASSET_NAME}");
    let checksums_text = client
        .get(&checksums_url)
        .send()
        .await
        .map_err(|error| format!("Failed to fetch FFmpeg checksums: {error}"))?
        .error_for_status()
        .map_err(|error| format!("Failed to fetch FFmpeg checksums: {error}"))?
        .text()
        .await
        .map_err(|error| format!("Failed to read FFmpeg checksums: {error}"))?;

    let expected_sha256 = parse_checksum_for_asset(&checksums_text, WIN64_ASSET_NAME)
        .ok_or_else(|| format!("SHA-256 checksum for {WIN64_ASSET_NAME} not found in manifest"))?;

    let tools_root = managed_root(data_dir)?;
    let staging = tools_root.join(format!(".staging-{}", Uuid::new_v4()));
    fs::create_dir(&staging).map_err(|error| error.to_string())?;
    check_path(&tools_root, &staging, true).map_err(|error| error.to_string())?;

    let outcome =
        download_verify_and_install(&client, &staging, data_dir, &expected_sha256, &on_progress)
            .await;
    if managed_root(data_dir).is_ok_and(|root| root == tools_root)
        && check_path(&tools_root, &staging, true).is_ok_and(|exists| exists)
    {
        let _ = fs::remove_dir_all(&staging);
    }
    outcome
}

async fn download_verify_and_install<F>(
    client: &reqwest::Client,
    staging: &Path,
    data_dir: &Path,
    expected_sha256: &str,
    on_progress: &F,
) -> Result<(MediaTools, FfmpegStatus), String>
where
    F: Fn(FfmpegInstallProgress) + Send + Sync,
{
    let archive_url = format!("{FFMPEG_RELEASE_BASE}/{WIN64_ASSET_NAME}");
    let mut response = client
        .get(&archive_url)
        .send()
        .await
        .map_err(|error| format!("Failed to download FFmpeg archive: {error}"))?
        .error_for_status()
        .map_err(|error| format!("Failed to download FFmpeg archive: {error}"))?;

    let content_length = response.content_length();
    if content_length.is_some_and(|len| len > MAX_FFMPEG_ARCHIVE_BYTES) {
        return Err("FFmpeg archive exceeds maximum allowed size".into());
    }

    validate_staging(data_dir, staging)?;
    let archive_path = staging.join(WIN64_ASSET_NAME);
    let mut file = tokio::fs::File::create_new(&archive_path)
        .await
        .map_err(|error| error.to_string())?;
    let mut hasher = ring::digest::Context::new(&ring::digest::SHA256);
    let mut downloaded: u64 = 0;
    let mut last_percent: Option<u8> = None;

    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("FFmpeg download interrupted: {error}"))?
    {
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        if downloaded > MAX_FFMPEG_ARCHIVE_BYTES {
            return Err("FFmpeg archive exceeds maximum allowed size".into());
        }
        hasher.update(&chunk);
        file.write_all(&chunk)
            .await
            .map_err(|error| error.to_string())?;
        if let Some(total) = content_length.filter(|&total| total > 0) {
            let pct = ((downloaded.saturating_mul(100)) / total).min(100) as u8;
            if last_percent != Some(pct) && (pct == 100 || pct.is_multiple_of(5)) {
                last_percent = Some(pct);
                on_progress(FfmpegInstallProgress {
                    phase: FfmpegInstallPhase::Downloading,
                    message: format!(
                        "Downloading FFmpeg ({:.1} / {:.1} MB)",
                        downloaded as f64 / (1024.0 * 1024.0),
                        total as f64 / (1024.0 * 1024.0)
                    ),
                    percent: Some(pct),
                });
            }
        }
    }
    file.flush().await.map_err(|error| error.to_string())?;
    drop(file);

    on_progress(FfmpegInstallProgress {
        phase: FfmpegInstallPhase::Verifying,
        message: "Verifying SHA-256 checksum".into(),
        percent: None,
    });
    let actual_sha256 = hex_digest(hasher.finish().as_ref());
    if actual_sha256 != expected_sha256 {
        return Err("FFmpeg archive SHA-256 checksum mismatch".into());
    }

    on_progress(FfmpegInstallProgress {
        phase: FfmpegInstallPhase::Extracting,
        message: "Extracting ffmpeg.exe and ffprobe.exe".into(),
        percent: None,
    });
    validate_staging(data_dir, staging)?;
    let extract_dir = staging.join("extracted");
    fs::create_dir(&extract_dir).map_err(|error| error.to_string())?;
    check_path(staging, &extract_dir, true).map_err(|error| error.to_string())?;
    extract_zip(&archive_path, &extract_dir).await?;

    let extracted_ffmpeg = find_file(&extract_dir, "ffmpeg.exe")
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "ffmpeg.exe missing from downloaded archive".to_string())?;
    let extracted_ffprobe = find_file(&extract_dir, "ffprobe.exe")
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "ffprobe.exe missing from downloaded archive".to_string())?;

    on_progress(FfmpegInstallProgress {
        phase: FfmpegInstallPhase::Finalizing,
        message: "Finalizing FFmpeg installation".into(),
        percent: None,
    });
    let staged = MediaTools::new(extracted_ffmpeg, extracted_ffprobe);
    let data_dir = data_dir.to_path_buf();
    let staging = staging.to_path_buf();
    let (tools, version) =
        tokio::task::spawn_blocking(move || publish_pair(&data_dir, &staging, &staged))
            .await
            .map_err(|error| error.to_string())??;
    let dest_ffmpeg = tools.ffmpeg_path().to_path_buf();
    let dest_ffprobe = tools.ffprobe_path().to_path_buf();

    let status = FfmpegStatus {
        available: true,
        source: MediaToolsSource::Managed,
        video_backend: tools.video_backend(),
        supported_codecs: tools.supported_codecs().to_vec(),
        ffmpeg_path: Some(dest_ffmpeg),
        ffprobe_path: Some(dest_ffprobe),
        version: Some(version),
        auto_install_supported: auto_install_supported(),
    };
    Ok((tools, status))
}

fn check_path(parent: &Path, path: &Path, directory: bool) -> io::Result<bool> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if is_link(&metadata)
        || (directory && !metadata.is_dir())
        || (!directory && !metadata.is_file())
        || path.canonicalize()?.parent() != Some(parent.canonicalize()?.as_path())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unsafe FFmpeg installation path",
        ));
    }
    Ok(true)
}

fn ensure_directory(parent: &Path, name: &str) -> io::Result<PathBuf> {
    let path = parent.join(name);
    if !check_path(parent, &path, true)? {
        fs::create_dir(&path)?;
        check_path(parent, &path, true)?;
    }
    Ok(path)
}

fn managed_root(data_dir: &Path) -> Result<PathBuf, String> {
    let result = (|| {
        let metadata = fs::symlink_metadata(data_dir)?;
        if is_link(&metadata) || !metadata.is_dir() {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        let tools = ensure_directory(data_dir, "tools")?;
        ensure_directory(&tools, "ffmpeg")
    })();
    result.map_err(|error| error.to_string())
}

fn validate_staging(data_dir: &Path, staging: &Path) -> Result<PathBuf, String> {
    let root = managed_root(data_dir)?;
    if !check_path(&root, staging, true).map_err(|error| error.to_string())? {
        return Err("Missing FFmpeg staging directory".into());
    }
    Ok(root)
}

fn publish_pair(
    data_dir: &Path,
    staging: &Path,
    staged: &MediaTools,
) -> Result<(MediaTools, String), String> {
    let validate_files = || -> io::Result<()> {
        for path in [staged.ffmpeg_path(), staged.ffprobe_path()] {
            let mut parent = staging.to_path_buf();
            let relative = path
                .strip_prefix(staging)
                .map_err(|_| io::ErrorKind::InvalidData)?;
            for component in relative.components() {
                let child = parent.join(component);
                if !check_path(&parent, &child, child != path)? {
                    return Err(io::ErrorKind::NotFound.into());
                }
                parent = child;
            }
        }
        Ok(())
    };
    validate_staging(data_dir, staging)?;
    validate_files().map_err(|error| error.to_string())?;
    let version = staged
        .probe_version()
        .ok_or("Staged FFmpeg failed verification")?;
    let root = validate_staging(data_dir, staging)?;
    validate_files().map_err(|error| error.to_string())?;
    let bin = ensure_directory(&root, "bin").map_err(|error| error.to_string())?;
    let tools = MediaTools::new(bin.join("ffmpeg.exe"), bin.join("ffprobe.exe"));
    replace_pair(&root, &bin, staged, &tools)?;
    let extracted = staging.join("extracted");
    let license = check_path(staging, &extracted, true)
        .ok()
        .filter(|exists| *exists)
        .and_then(|_| find_file(&extracted, "LICENSE.txt").ok().flatten());
    if let Some(license) = license {
        let destination = root.join("LICENSE.txt");
        if check_path(&root, &destination, false).is_ok() {
            let _ = fs::rename(license, destination);
        }
    }
    Ok((tools, version))
}

fn replace_pair(
    root: &Path,
    bin: &Path,
    staged: &MediaTools,
    tools: &MediaTools,
) -> Result<(), String> {
    let files = [
        (staged.ffmpeg_path(), tools.ffmpeg_path()),
        (staged.ffprobe_path(), tools.ffprobe_path()),
    ];
    let mut backups = Vec::new();
    let mut installed = Vec::new();
    let result = (|| -> io::Result<()> {
        let existing = [
            check_path(bin, tools.ffmpeg_path(), false)?,
            check_path(bin, tools.ffprobe_path(), false)?,
        ];
        for ((_, dest), exists) in files.into_iter().zip(existing) {
            if exists {
                let backup = root.join(format!(".backup-{}", Uuid::new_v4()));
                fs::rename(dest, &backup)?;
                backups.push((dest, backup));
            }
        }
        for (source, dest) in files {
            fs::rename(source, dest)?;
            installed.push(dest);
        }
        Ok(())
    })();
    if let Err(error) = result {
        let mut rollback_errors = Vec::new();
        for dest in installed {
            if let Err(remove) = fs::remove_file(dest) {
                rollback_errors.push(remove.to_string());
            }
        }
        for (dest, backup) in backups {
            if let Err(restore) = fs::rename(&backup, dest) {
                rollback_errors.push(format!("{restore}: {}", backup.display()));
            }
        }
        if !rollback_errors.is_empty() {
            return Err(format!(
                "{error}; rollback failed: {}",
                rollback_errors.join(", ")
            ));
        }
        return Err(error.to_string());
    }
    for (_, backup) in backups {
        let _ = fs::remove_file(backup);
    }
    Ok(())
}

async fn extract_zip(archive_path: &Path, output_dir: &Path) -> Result<(), String> {
    let tar = if cfg!(windows) {
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
            .join("System32")
            .join("tar.exe")
    } else {
        PathBuf::from("tar")
    };
    let output = crate::background_command(tar)
        .arg("-xf")
        .arg(archive_path)
        .arg("-C")
        .arg(output_dir)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|error| format!("Failed to launch archive extractor: {error}"))?;
    if !output.status.success() {
        let tail_start = output.stderr.len().saturating_sub(STDERR_TAIL_BYTES);
        let tail = String::from_utf8_lossy(&output.stderr[tail_start..])
            .trim()
            .to_owned();
        return Err(format!("FFmpeg archive extraction failed: {tail}"));
    }
    Ok(())
}

fn find_file(root: &Path, name: &str) -> io::Result<Option<PathBuf>> {
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let meta = fs::symlink_metadata(entry.path())?;
            if is_link(&meta) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if meta.is_dir() {
                pending.push(entry.path());
            } else if entry.file_name().eq_ignore_ascii_case(name) {
                return Ok(Some(entry.path()));
            }
        }
    }
    Ok(None)
}

pub(crate) fn parse_checksum_for_asset(manifest: &str, asset_name: &str) -> Option<String> {
    for line in manifest.lines() {
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(file) = parts.next() else {
            continue;
        };
        let normalized_file = file.trim_start_matches('*');
        let matches = normalized_file == asset_name
            || normalized_file
                .rsplit(['/', '\\'])
                .next()
                .is_some_and(|base| base == asset_name);
        if matches && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn hex_digest(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_btbn_checksums_manifest() {
        let manifest = "\
0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  ffmpeg-master-latest-win64-gpl.zip
ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef0123456789  *ffmpeg-master-latest-win64-lgpl.zip
";
        assert_eq!(
            parse_checksum_for_asset(manifest, WIN64_ASSET_NAME).as_deref(),
            Some("abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789")
        );
        assert_eq!(parse_checksum_for_asset(manifest, "missing.zip"), None);
    }

    #[test]
    fn invalid_staged_pair_preserves_existing_files() {
        let data = tempfile::tempdir().unwrap();
        let root = managed_root(data.path()).unwrap();
        let staging = ensure_directory(&root, "staging").unwrap();
        let bin = ensure_directory(&root, "bin").unwrap();
        let staged = MediaTools::new(staging.join("ffmpeg.exe"), staging.join("ffprobe.exe"));
        for name in ["ffmpeg.exe", "ffprobe.exe"] {
            fs::write(bin.join(name), b"old").unwrap();
            fs::write(staging.join(name), b"broken").unwrap();
        }
        assert!(publish_pair(data.path(), &staging, &staged).is_err());
        for name in ["ffmpeg.exe", "ffprobe.exe"] {
            assert_eq!(fs::read(bin.join(name)).unwrap(), b"old");
        }
    }

    #[test]
    fn failed_second_move_restores_both_files() {
        let data = tempfile::tempdir().unwrap();
        let root = managed_root(data.path()).unwrap();
        let bin = ensure_directory(&root, "bin").unwrap();
        let staged = MediaTools::new(root.join("new-ffmpeg"), root.join("missing-ffprobe"));
        let tools = MediaTools::new(bin.join("ffmpeg.exe"), bin.join("ffprobe.exe"));
        fs::write(staged.ffmpeg_path(), b"new").unwrap();
        fs::write(tools.ffmpeg_path(), b"old-ffmpeg").unwrap();
        fs::write(tools.ffprobe_path(), b"old-ffprobe").unwrap();
        assert!(replace_pair(&root, &bin, &staged, &tools).is_err());
        assert_eq!(fs::read(tools.ffmpeg_path()).unwrap(), b"old-ffmpeg");
        assert_eq!(fs::read(tools.ffprobe_path()).unwrap(), b"old-ffprobe");
    }

    #[test]
    fn rejects_linked_install_directory() {
        let data = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let link = data.path().join("tools");
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path(), &link).unwrap();
        #[cfg(windows)]
        {
            let result = std::process::Command::new("cmd.exe")
                .args(["/C", "mklink", "/J"])
                .arg(&link)
                .arg(outside.path())
                .output()
                .unwrap();
            assert!(result.status.success());
        }
        assert!(managed_root(data.path()).is_err());
        assert!(!outside.path().join("ffmpeg").exists());
    }

    #[test]
    fn detect_status_handles_missing_custom_tools() {
        let temp = tempfile::tempdir().unwrap();
        let bad = MediaTools::new(
            temp.path().join("no-ffmpeg"),
            temp.path().join("no-ffprobe"),
        );
        let status = detect_ffmpeg_status(None, temp.path(), Some(&bad));
        assert_eq!(status.auto_install_supported, auto_install_supported());
        if !status.available {
            assert_eq!(status.source, MediaToolsSource::Missing);
            assert!(status.ffmpeg_path.is_none());
        }
    }
}
