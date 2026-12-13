//! Build root karaoke text and exact UTF-8 spans from explicitly authored word cues.
use crate::{Project, ProjectError, validate};
use rve_render::{Backend, Renderer};
use rve_scene::{Content, Karaoke, KaraokeClock, KaraokeMode, Scene, WordBinding};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KaraokeCueScript {
    pub version: u32,
    pub layer_id: String,
    pub first_cue: usize,
    pub last_cue: usize,
    pub separator: String,
    pub mode: KaraokeMode,
    pub before_color: [f32; 4],
    pub active_color: [f32; 4],
    pub after_color: [f32; 4],
}

/// Version 2 adds explicitly chosen line breaks after absolute cue indices.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KaraokeCueLayoutScript {
    pub version: u32,
    pub layer_id: String,
    pub first_cue: usize,
    pub last_cue: usize,
    pub separator: String,
    pub line_break_after: Vec<usize>,
    pub mode: KaraokeMode,
    pub before_color: [f32; 4],
    pub active_color: [f32; 4],
    pub after_color: [f32; 4],
}

pub struct PreparedKaraokeCues {
    pub scene: Scene,
    pub bindings: Vec<WordBinding>,
}

/// Replace one unowned root text layer's text and karaoke using root sample-clock cues.
pub fn prepare_karaoke_cues(
    project: &Project,
    script: &KaraokeCueScript,
) -> Result<PreparedKaraokeCues, ProjectError> {
    prepare_with_breaks(project, script, &[])
}

/// Preserve v1 cue semantics while allowing selected gaps to become line breaks.
pub fn prepare_karaoke_cue_layout(
    project: &Project,
    script: &KaraokeCueLayoutScript,
) -> Result<PreparedKaraokeCues, ProjectError> {
    if script.version != 2 {
        return Err(ProjectError::Invalid(
            "karaoke layout requires version 2".into(),
        ));
    }
    let common = KaraokeCueScript {
        version: 1,
        layer_id: script.layer_id.clone(),
        first_cue: script.first_cue,
        last_cue: script.last_cue,
        separator: script.separator.clone(),
        mode: script.mode,
        before_color: script.before_color,
        active_color: script.active_color,
        after_color: script.after_color,
    };
    prepare_with_breaks(project, &common, &script.line_break_after)
}

fn prepare_with_breaks(
    project: &Project,
    script: &KaraokeCueScript,
    breaks: &[usize],
) -> Result<PreparedKaraokeCues, ProjectError> {
    let invalid = |message: &str| ProjectError::Invalid(message.into());
    if script.version != 1 || script.separator.len() > 16 {
        return Err(invalid(
            "karaoke cue script needs version 1 and at most 16 separator bytes",
        ));
    }
    if project.scene.authoring.is_some() || !project.scene.authoring_instances.is_empty() {
        return Err(invalid(
            "karaoke cue edits require detached recipe ownership",
        ));
    }
    let audio = project
        .scene
        .audio
        .as_ref()
        .ok_or_else(|| invalid("karaoke cues require root audio"))?;
    if script.first_cue > script.last_cue || script.last_cue >= audio.word_cues.len() {
        return Err(invalid("karaoke cue range is empty or out of bounds"));
    }
    let cues = &audio.word_cues[script.first_cue..=script.last_cue];
    let count = cues.len();
    if count > 100_000 {
        return Err(invalid("karaoke cue binding budget exceeded"));
    }
    // Indices are absolute and strictly ordered; a break after the final cue
    // has no following text and is rejected instead of silently ignored.
    if breaks.len() >= count
        || breaks
            .iter()
            .any(|index| *index < script.first_cue || *index >= script.last_cue)
        || breaks.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err(invalid(
            "line breaks must be unique ordered cue indices before the last cue",
        ));
    }
    let bytes = cues
        .iter()
        .try_fold(0usize, |bytes, cue| bytes.checked_add(cue.text.len()))
        .and_then(|bytes| {
            script
                .separator
                .len()
                .checked_mul(count - 1 - breaks.len())
                .and_then(|gaps| gaps.checked_add(breaks.len()))
                .and_then(|gaps| bytes.checked_add(gaps))
        })
        .filter(|bytes| *bytes <= 1_048_576)
        .ok_or_else(|| invalid("karaoke cue text byte budget exceeded"))?;
    let mut text = String::with_capacity(bytes);
    let mut bindings = Vec::with_capacity(count);
    let mut next_break = breaks.iter().copied().peekable();
    for (offset, cue) in cues.iter().enumerate() {
        if offset != 0 {
            if next_break.peek() == Some(&(script.first_cue + offset - 1)) {
                text.push('\n');
                next_break.next();
            } else {
                text.push_str(&script.separator);
            }
        }
        let start = text.len();
        text.push_str(&cue.text);
        // Byte offsets follow the exact original cue bytes, not character counts
        // or inferred words. Separators are deliberately outside every binding.
        bindings.push(WordBinding {
            cue_index: u32::try_from(script.first_cue + offset)
                .map_err(|_| invalid("karaoke cue index overflow"))?,
            byte_start: u32::try_from(start).map_err(|_| invalid("karaoke cue span overflow"))?,
            byte_end: u32::try_from(text.len())
                .map_err(|_| invalid("karaoke cue span overflow"))?,
        });
    }
    let mut scene = project.scene.clone();
    let layer = scene
        .layers
        .iter_mut()
        .find(|layer| layer.id == script.layer_id)
        .ok_or_else(|| invalid("karaoke cue target must be a root text layer"))?;
    let Content::Text { text: target, .. } = &mut layer.content else {
        return Err(invalid("karaoke cue target must be a root text layer"));
    };
    *target = text;
    layer.karaoke = Some(Karaoke {
        clock: KaraokeClock::RootAudioWordCues {},
        bindings: bindings.clone(),
        mode: script.mode,
        before_color: script.before_color,
        active_color: script.active_color,
        after_color: script.after_color,
    });
    validate(&scene)?;
    // Immutable font admission checks all bindings against real shaping clusters,
    // even when the target is currently hidden or outside its active window.
    Renderer::new_with_inputs(&scene, project.render_inputs.clone(), Backend::Cpu)
        .map_err(|error| invalid(&error.to_string()))?;
    Ok(PreparedKaraokeCues { scene, bindings })
}
