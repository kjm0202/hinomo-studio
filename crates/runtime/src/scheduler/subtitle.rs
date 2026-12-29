use super::SchedulerError;
use crate::translate::OwnedChunk;
use hinomo_core::{domain::SubtitleTrack, translation::ResponseClassification};

pub(super) fn apply_translation(
    track: &mut SubtitleTrack,
    chunk: &OwnedChunk,
    classification: ResponseClassification,
) -> Result<(), SchedulerError> {
    let ResponseClassification::Valid(lines) = classification else {
        return Err(SchedulerError::State);
    };
    if lines.len() != chunk.lines.len() {
        return Err(SchedulerError::State);
    }
    for (cue, text) in track.cues[chunk.start_index..chunk.start_index + lines.len()]
        .iter_mut()
        .zip(lines)
    {
        cue.text = text;
    }
    Ok(())
}
