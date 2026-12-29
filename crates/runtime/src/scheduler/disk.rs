use super::SchedulerError;
use std::{io, path::Path};

const MIB: u64 = 1024 * 1024;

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
