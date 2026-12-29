use super::SchedulerError;
use crate::supervisor::ValidatedArtifact;
use hinomo_core::{
    domain::{OutputArtifact, OutputArtifactKind, SubtitleOutputOptions, SubtitleTrack},
    translation::{build_dual_subtitle_track, format_srt},
};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use uuid::Uuid;

pub(super) fn publish_outputs(
    directory: &Path,
    subtitle_stem: &str,
    video: Option<&ValidatedArtifact>,
    original_subtitles: Option<&SubtitleTrack>,
    subtitles: Option<&SubtitleTrack>,
    subtitle_options: Option<&SubtitleOutputOptions>,
) -> Result<Vec<OutputArtifact>, SchedulerError> {
    let mut outputs: Vec<OutputArtifact> = Vec::new();
    let result: Result<(), SchedulerError> = (|| {
        if let Some(video) = video {
            let extension = video
                .path()
                .extension()
                .and_then(|extension| extension.to_str())
                .unwrap_or("mkv");
            let destination = directory.join(format!("video-{}.{}", Uuid::new_v4(), extension));
            let mut output = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&destination)?;
            outputs.push(OutputArtifact {
                kind: OutputArtifactKind::Video,
                path: destination,
            });
            io::copy(&mut fs::File::open(video.path())?, &mut output)?;
            output.sync_all()?;
        }
        if let Some(track) = subtitles {
            match subtitle_options {
                Some(opts) => {
                    let mut extra = write_configured_subtitles(
                        directory,
                        subtitle_stem,
                        original_subtitles,
                        track,
                        opts,
                    )?;
                    outputs.append(&mut extra);
                }
                None => {
                    let destination = directory.join(format!("subtitles-{}.srt", Uuid::new_v4()));
                    write_srt_file_new(&destination, track)?;
                    outputs.push(OutputArtifact {
                        kind: OutputArtifactKind::SubtitleTrack,
                        path: destination,
                    });
                }
            }
        }
        Ok(())
    })();
    if let Err(error) = result {
        for output in &outputs {
            let _ = fs::remove_file(&output.path);
        }
        return Err(error);
    }
    Ok(outputs)
}

pub(super) fn write_srt_file_new(path: &Path, track: &SubtitleTrack) -> Result<(), SchedulerError> {
    use std::io::Write;
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)?;
    file.write_all(format_srt(track).as_bytes())?;
    file.sync_all()?;
    Ok(())
}

fn write_srt_unique(
    directory: &Path,
    stem: &str,
    suffix: &str,
    track: &SubtitleTrack,
) -> Result<PathBuf, SchedulerError> {
    let base_path = directory.join(format!("{stem}.{suffix}.srt"));
    match write_srt_file_new(&base_path, track) {
        Ok(()) => return Ok(base_path),
        Err(SchedulerError::Io(ref err)) if err.kind() == io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(err),
    }
    for _ in 0..16 {
        let short_id = &Uuid::new_v4().simple().to_string()[..8];
        let candidate = directory.join(format!("{stem}.{suffix}-{short_id}.srt"));
        match write_srt_file_new(&candidate, track) {
            Ok(()) => return Ok(candidate),
            Err(SchedulerError::Io(ref err)) if err.kind() == io::ErrorKind::AlreadyExists => {
                continue;
            }
            Err(err) => return Err(err),
        }
    }
    Err(SchedulerError::Io(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to allocate unique subtitle filename",
    )))
}

pub(super) fn write_configured_subtitles(
    directory: &Path,
    stem: &str,
    original_subtitles: Option<&SubtitleTrack>,
    translated: &SubtitleTrack,
    opts: &SubtitleOutputOptions,
) -> Result<Vec<OutputArtifact>, SchedulerError> {
    let mut written: Vec<OutputArtifact> = Vec::new();
    let lang = sanitize_lang_tag(&effective_subtitle_lang(translated, opts));
    let result: Result<(), SchedulerError> = (|| {
        if opts.write_srt {
            let srt_path = write_srt_unique(directory, stem, &lang, translated)?;
            written.push(OutputArtifact {
                kind: OutputArtifactKind::SubtitleTrack,
                path: srt_path,
            });
        }
        if opts.dual_subtitles {
            let orig = original_subtitles.unwrap_or(translated);
            let dual_track = build_dual_subtitle_track(orig, translated)
                .map_err(|_| SchedulerError::StageFailed)?;
            let dual_path = write_srt_unique(directory, stem, "dual", &dual_track)?;
            written.push(OutputArtifact {
                kind: OutputArtifactKind::SubtitleTrack,
                path: dual_path,
            });
        }
        Ok(())
    })();
    if let Err(error) = result {
        for artifact in &written {
            let _ = fs::remove_file(&artifact.path);
        }
        return Err(error);
    }
    Ok(written)
}

pub(super) fn effective_subtitle_lang(
    track: &SubtitleTrack,
    opts: &SubtitleOutputOptions,
) -> String {
    let track_lang = track.language.trim();
    if !track_lang.is_empty() {
        track_lang.to_owned()
    } else if !opts.target_language.trim().is_empty() {
        opts.target_language.trim().to_owned()
    } else {
        "sub".into()
    }
}

pub(super) fn subtitle_output_stem(source_media: &Path, private: bool) -> String {
    if private {
        return format!("subtitles-{}", Uuid::new_v4());
    }
    let raw = source_media
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "output".into()
    } else {
        trimmed.to_owned()
    }
}

fn sanitize_lang_tag(lang: &str) -> String {
    let cleaned: String = lang
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "sub".into()
    } else {
        cleaned
    }
}
