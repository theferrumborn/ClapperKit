//! Project explicit source-domain word cues onto an admitted audio track.
use crate::{Project, ProjectError, validate};
use rve_audio::WordCue;
use rve_scene::{AudioWordCue, Scene};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrackCueScript {
    pub version: u32,
    pub track: String,
    pub cues: Vec<WordCue>,
}

pub fn prepare_track_cues(
    project: &Project,
    script: &TrackCueScript,
) -> Result<Scene, ProjectError> {
    if script.version != 1 || script.cues.is_empty() {
        return Err(ProjectError::Invalid(
            "track cue script needs version 1 and source cues".into(),
        ));
    }
    let source = project.audio_inputs.timeline_source(&project.scene)?;
    let mapped = source
        .map_word_cues(&script.track, &script.cues)
        .map_err(|error| ProjectError::Invalid(error.to_string()))?;
    if mapped.is_empty() {
        return Err(ProjectError::Invalid(
            "track cue script produced no output intervals".into(),
        ));
    }
    let mut scene = project.scene.clone();
    let audio = scene
        .audio
        .as_mut()
        .ok_or_else(|| ProjectError::Invalid("scene has no audio timeline".into()))?;
    // Append only after existing cues: indices already referenced by text or rig must remain stable.
    if audio
        .word_cues
        .last()
        .is_some_and(|last| last.end_sample > mapped[0].start_sample)
    {
        return Err(ProjectError::Invalid(
            "projected cues must follow existing word cues without overlap".into(),
        ));
    }
    audio
        .word_cues
        .extend(mapped.into_iter().map(|cue| AudioWordCue {
            text: cue.text,
            start_sample: cue.start_sample,
            end_sample: cue.end_sample,
        }));
    validate(&scene)?;
    Ok(scene)
}
