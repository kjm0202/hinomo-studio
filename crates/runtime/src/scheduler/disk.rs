use super::{SchedulerError, VideoStage};
use hinomo_core::domain::{Job, Stage};
use hinomo_media::MediaTools;
use std::{io, path::Path, process::Stdio, time::Duration};
use tokio_util::sync::CancellationToken;

const MIB: u64 = 1024 * 1024;

// Round up fractional areas so a custom target cannot underestimate disk usage.
fn upscale_area(
    params: &serde_json::Map<String, serde_json::Value>,
    width: u32,
    height: u32,
) -> u64 {
    if let Ok(Some(size)) = crate::pipeline::UpscaleSize::from_params(params) {
        let pixels = u64::from(size.width) * u64::from(size.height);
        return pixels.div_ceil((u64::from(width) * u64::from(height)).max(1));
    }
    let scale = params.get("scale").and_then(|n| n.as_f64()).unwrap_or(2.0);
    (scale * scale).ceil() as u64
}

// Count FFV1 checkpoints in units of the source image area. Upscaling before a
// second stage also increases that stage's checkpoint, even if the upscale
// checkpoint is already on disk.
fn checkpoint_units(
    stages: impl IntoIterator<Item = (Stage, u64)>,
    clipped: bool,
    first_pending: usize,
) -> u64 {
    let mut area = 1u64;
    let mut units = 0u64;
    for (index, (stage, area_factor)) in stages.into_iter().enumerate() {
        if stage == Stage::Upscaling {
            area = area.saturating_mul(area_factor.max(1));
        }
        if index < first_pending {
            continue;
        }
        if index == 0 && clipped && stage == Stage::MosaicRestoration {
            units += 1; // kiyo-v4 prepares a lossless clip first.
        }
        units = units.saturating_add(area);
    }
    units
}

fn estimate_workspace(sample_bytes: u64, frames: u64, units: u64) -> u64 {
    // Leave 25% for the temporary MP4 and changes in scene complexity.
    sample_bytes
        .saturating_mul(frames)
        .div_ceil(12)
        .saturating_mul(units)
        .saturating_mul(5)
        .div_ceil(4)
        .saturating_add(256 * MIB)
}

pub(super) async fn preflight_apple(
    tools: &MediaTools,
    work: &Path,
    job: &Job,
    stages: &[VideoStage],
    first_pending: usize,
    cancel: &CancellationToken,
) -> Result<(), SchedulerError> {
    let Some(available) = fs2::available_space(work).ok() else {
        return Ok(());
    };
    let source = job.source_media.path();
    let probe = tools.probe_command(source);
    let mut query = crate::background_command(probe.program);
    query
        .args(probe.args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let info = tokio::select! {
        _ = cancel.cancelled() => return Err(SchedulerError::Cancelled),
        result = tokio::time::timeout(Duration::from_secs(10), query.output()) => match result {
            Ok(Ok(output)) if output.status.success() => hinomo_media::parse_ffprobe(&output.stdout).ok(),
            _ => None,
        }
    };
    let Some(info) = info else { return Ok(()) };
    let seconds = job
        .clip_range
        .map_or(info.duration_seconds, |r| r.duration_ms() as f64 / 1000.0);
    let units = checkpoint_units(
        stages.iter().map(|stage| {
            (
                stage.stage,
                upscale_area(&stage.params, info.width, info.height),
            )
        }),
        job.clip_range.is_some(),
        first_pending,
    );
    if seconds * (units as f64) < 30.0 {
        return Ok(());
    }
    let frames = (seconds * info.frame_rate.numerator as f64 / info.frame_rate.denominator as f64)
        .ceil() as u64;
    // No pathname or retained media for this sample, even on interruption.
    let sample = tempfile::tempfile_in(work)?;
    let mut command = crate::background_command(tools.ffmpeg_path());
    command.args(["-v", "error", "-nostdin"]);
    if let Some(range) = job.clip_range {
        command.args(["-ss", &format!("{:.3}", range.start_ms() as f64 / 1000.0)]);
    }
    let mut child = command
        .arg("-i")
        .arg(source)
        .args([
            "-map",
            "0:v:0",
            "-an",
            "-frames:v",
            "12",
            "-c:v",
            "ffv1",
            "-level",
            "3",
            "-slicecrc",
            "1",
            "-pix_fmt",
            "bgr0",
            "-f",
            "matroska",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::from(sample.try_clone()?))
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    tokio::select! {
        _ = cancel.cancelled() => {
            child.kill().await?;
            return Err(SchedulerError::Cancelled);
        }
        result = tokio::time::timeout(Duration::from_secs(15), child.wait()) => match result {
            Ok(status) => if !status?.success() { return Ok(()); },
            Err(_) => { child.kill().await?; return Ok(()); }
        }
    }
    let needed = estimate_workspace(sample.metadata()?.len(), frames, units);
    check_apple_space(needed, available)
}

fn check_apple_space(needed: u64, available: u64) -> Result<(), SchedulerError> {
    if needed > available {
        return Err(SchedulerError::InsufficientSpace {
            required_mib: needed.div_ceil(MIB),
            available_mib: available / MIB,
        });
    }
    Ok(())
}

struct Volume {
    id: String,
    available: Option<u64>,
}

impl Volume {
    fn measure(
        id: String,
        known: Option<&Self>,
        available: impl FnOnce() -> io::Result<u64>,
    ) -> io::Result<Self> {
        let available = match known {
            Some(previous) if previous.id == id => previous.available,
            _ => available()
                .inspect_err(|error| {
                    eprintln!("disk space unavailable for volume: {}", error.kind())
                })
                .ok(),
        };
        Ok(Self { id, available })
    }
}

pub(super) fn preflight(work: &Path, output: &Path, video: bool) -> Result<(), SchedulerError> {
    let probe = |role, path: &Path, known: Option<&Volume>| {
        volume(path, known).inspect_err(|error| {
            eprintln!("disk space unavailable for {role}: {}", error.kind());
        })
    };
    let work = probe("workspace", work, None);
    let output = probe("output", output, work.as_ref().ok());
    if let Some((role, available, required)) = shortage(work, output, video) {
        eprintln!(
            "insufficient disk space for {role}: {available} bytes available, {required} required"
        );
        return Err(io::Error::new(io::ErrorKind::StorageFull, "insufficient disk space").into());
    }
    Ok(())
}

fn shortage(
    work: io::Result<Volume>,
    output: io::Result<Volume>,
    video: bool,
) -> Option<(&'static str, u64, u64)> {
    let (work, output) = (work.ok()?, output.ok()?);
    let (work_free, output_free) = (work.available?, output.available?);
    let required = if video { 256 * MIB } else { 16 * MIB };
    if work.id == output.id {
        let available = work_free.min(output_free);
        return (available < required).then_some(("workspace and output", available, required));
    }
    [("workspace", work_free), ("output", output_free)]
        .into_iter()
        .find(|(_, available)| *available < required)
        .map(|(role, available)| (role, available, required))
}

fn volume(path: &Path, known: Option<&Volume>) -> io::Result<Volume> {
    for ancestor in path.ancestors() {
        if ancestor.try_exists()? {
            return probe_volume(ancestor, known);
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

#[cfg(unix)]
fn probe_volume(path: &Path, known: Option<&Volume>) -> io::Result<Volume> {
    use std::os::unix::fs::MetadataExt;
    Volume::measure(path.metadata()?.dev().to_string(), known, || {
        fs2::available_space(path)
    })
}

#[cfg(windows)]
fn probe_volume(path: &Path, known: Option<&Volume>) -> io::Result<Volume> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
    };
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut mount = vec![0u16; path.len() + 2];
    let mut guid = [0u16; 64];
    unsafe {
        if GetVolumePathNameW(path.as_ptr(), mount.as_mut_ptr(), mount.len() as u32) == 0
            || GetVolumeNameForVolumeMountPointW(
                mount.as_ptr(),
                guid.as_mut_ptr(),
                guid.len() as u32,
            ) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Volume::measure(String::from_utf16_lossy(&guid), known, || {
        let mut available = 0;
        if unsafe {
            GetDiskFreeSpaceExW(
                path.as_ptr(),
                &mut available,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(available)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_space_estimate_uses_requested_pixel_area() {
        use serde_json::json;
        let area = |params: serde_json::Value| upscale_area(params.as_object().unwrap(), 640, 360);
        assert_eq!(area(json!({"scale":1.5})), 3);
        assert_eq!(area(json!({"scale":2})), 4);
        assert_eq!(
            area(json!({"scale":2, "output_size":{"width":1920,"height":1080}})),
            9
        );
    }

    #[test]
    fn apple_space_estimate_accounts_for_stage_order_scale_and_trimmed_input() {
        use Stage::{MosaicRestoration as Kiyo, Upscaling as Upscale, WatermarkRemoval as Inpaint};
        assert_eq!(checkpoint_units([(Kiyo, 1)], false, 0), 1);
        assert_eq!(checkpoint_units([(Kiyo, 1)], true, 0), 2);
        assert_eq!(
            checkpoint_units([(Inpaint, 1), (Kiyo, 1), (Upscale, 4)], true, 0),
            6
        );
        assert_eq!(
            checkpoint_units([(Upscale, 16), (Inpaint, 1)], false, 0),
            32
        );
        assert_eq!(checkpoint_units([(Kiyo, 1), (Upscale, 16)], true, 0), 18);
        assert_eq!(estimate_workspace(12 * MIB, 600, 1), (750 + 256) * MIB);
        assert_eq!(estimate_workspace(12 * MIB, 600, 2), (1500 + 256) * MIB);
        assert!(estimate_workspace(u64::MAX, u64::MAX, 2) > 10_000 * MIB);
        assert!(check_apple_space(500 * MIB, 500 * MIB).is_ok());
        assert!(matches!(
            check_apple_space(500 * MIB + 1, 500 * MIB),
            Err(SchedulerError::InsufficientSpace {
                required_mib: 501,
                available_mib: 500
            })
        ));
    }

    #[test]
    fn apple_space_resume_counts_only_the_unverified_suffix_at_its_actual_scale() {
        use Stage::{MosaicRestoration as Kiyo, Upscaling as Upscale, WatermarkRemoval as Inpaint};
        let stages = [(Kiyo, 1), (Upscale, 4), (Inpaint, 1)];
        // Only consecutive, validated stages are reusable. A failed first
        // checkpoint requires the original clip and every downstream file.
        assert_eq!(checkpoint_units(stages, true, 0), 10);
        assert_eq!(checkpoint_units(stages, true, 1), 8);
        assert_eq!(checkpoint_units(stages, true, 2), 4);
        assert_eq!(checkpoint_units(stages, true, 3), 0);

        let available = 2048 * MIB;
        let required = |first_pending| {
            let units = checkpoint_units([(Upscale, 4)], false, first_pending);
            estimate_workspace(12 * MIB, 900, units)
        };
        assert!(check_apple_space(required(0), available).is_err());
        assert!(check_apple_space(required(1), available).is_ok());
    }

    fn space(id: &str, mib: u64) -> io::Result<Volume> {
        Ok(Volume {
            id: id.into(),
            available: Some(mib * MIB),
        })
    }

    #[test]
    fn missing_output_uses_existing_ancestor_without_creating_it() {
        let root = tempfile::tempdir().unwrap();
        let work = root.path().canonicalize().unwrap();
        let output = work.join("new/subdir");
        assert_eq!(
            volume(&work, None).unwrap().id,
            volume(&output, None).unwrap().id
        );
        assert!(!output.exists());
    }

    #[test]
    fn shared_volume_is_measured_once_and_requires_one_full_floor() {
        for (video, floor) in [(false, 16), (true, 256)] {
            for mib in [floor - 1, floor] {
                let work = space("a", mib).unwrap();
                let output = Volume::measure("a".into(), Some(&work), || panic!("duplicate probe"));
                assert_eq!(
                    shortage(Ok(work), output, video),
                    (mib < floor).then_some(("workspace and output", mib * MIB, floor * MIB))
                );
            }
        }
    }

    #[test]
    fn subtitles_for_large_input_need_only_the_fixed_floor() {
        assert!(shortage(space("a", 5120), space("a", 5120), false).is_none());
        assert!(shortage(space("a", 16), space("a", 16), false).is_none());
    }

    #[test]
    fn unknown_volume_space_never_blocks_execution() {
        assert!(shortage(
            Err(io::ErrorKind::PermissionDenied.into()),
            space("b", 0),
            true
        )
        .is_none());
        assert!(shortage(space("a", 0), Err(io::ErrorKind::NotFound.into()), false).is_none());
    }

    #[test]
    fn exhausted_volumes_block_subtitles_and_video() {
        assert!(shortage(space("a", 15), space("a", 15), false).is_some());
        assert!(shortage(space("a", 0), space("b", 512), true).is_some());
    }

    #[test]
    fn separate_volumes_require_full_floor_in_both_directions() {
        for (video, floor) in [(false, 16), (true, 256)] {
            assert!(shortage(space("a", floor), space("b", floor), video).is_none());
            for (work, output, role) in [
                (floor - 1, floor, "workspace"),
                (floor, floor - 1, "output"),
            ] {
                assert_eq!(
                    shortage(space("a", work), space("b", output), video),
                    Some((role, (floor - 1) * MIB, floor * MIB))
                );
            }
        }
    }

    #[test]
    fn failed_space_probe_is_reused_only_on_the_same_volume() {
        let work = Volume::measure("a".into(), None, || {
            Err(io::ErrorKind::PermissionDenied.into())
        })
        .unwrap();
        let same =
            Volume::measure("a".into(), Some(&work), || panic!("failed probe retried")).unwrap();
        let other = Volume::measure("b".into(), Some(&work), || Ok(255 * MIB)).unwrap();
        assert_eq!(same.available, None);
        assert_eq!(other.available, Some(255 * MIB));
        assert!(shortage(Ok(work), Ok(same), true).is_none());
    }
}
