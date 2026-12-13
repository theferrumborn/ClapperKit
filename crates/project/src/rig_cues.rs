//! Bind explicitly authored audio word-cue boundaries to a root rig's acting keys.
use crate::{Project, ProjectError, validate};
use rve_scene::{Easing, NamedKeyframe, Scene};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const MAX_ACTIONS: usize = 1024;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CueBoundary {
    Start,
    End,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RigCueAction {
    pub cue_index: usize,
    pub boundary: CueBoundary,
    #[serde(default)]
    pub offset_frames: i32,
    #[serde(default)]
    pub pose: Option<String>,
    #[serde(default)]
    pub expression: Option<String>,
    #[serde(default = "step_easing")]
    pub easing: Easing,
}

fn step_easing() -> Easing {
    Easing::Step
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RigCueScript {
    pub version: u32,
    pub actions: Vec<RigCueAction>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RigCuePlacement {
    pub cue_index: usize,
    pub boundary: CueBoundary,
    pub sample: u64,
    pub frame: u64,
}

pub struct PreparedRigCues {
    pub scene: Scene,
    pub placements: Vec<RigCuePlacement>,
}

pub(crate) fn cue_frame_ceil(
    sample: u64,
    sample_rate: u32,
    fps: rve_scene::FrameRate,
) -> Result<u64, ProjectError> {
    // Rig and caption authoring share the public non-anticipating sample clock.
    rve_audio::SampleClock::new(sample_rate)
        .and_then(|clock| clock.sample_to_frame_ceil(fps, sample))
        .map_err(|error| ProjectError::Invalid(error.to_string()))
}

/// Append explicit cue actions to the root rig without replacing existing keys.
pub fn prepare_rig_cues(
    project: &Project,
    script: &RigCueScript,
) -> Result<PreparedRigCues, ProjectError> {
    if script.version != 1 || script.actions.is_empty() || script.actions.len() > MAX_ACTIONS {
        return Err(ProjectError::Invalid(
            "rig cue script needs version 1 and 1..=1024 actions".into(),
        ));
    }
    // Managed authoring receipts attest the owned graph; do not silently invalidate them.
    if project.scene.authoring.is_some() || !project.scene.authoring_instances.is_empty() {
        return Err(ProjectError::Invalid(
            "rig cue edit requires a scene without recipe ownership".into(),
        ));
    }
    let audio = project.scene.audio.as_ref().ok_or_else(|| {
        ProjectError::Invalid("rig cue edit requires a root audio timeline".into())
    })?;
    if audio.sample_rate == 0 {
        return Err(ProjectError::Invalid(
            "rig cue sample rate must be positive".into(),
        ));
    }
    let fps = project.scene.fps;
    let mut next = project.scene.clone();
    let rig = next
        .rig
        .as_mut()
        .ok_or_else(|| ProjectError::Invalid("root rig not found".into()))?;
    let mut placements = Vec::with_capacity(script.actions.len());
    let mut inserted_poses = BTreeSet::new();
    let mut inserted_expressions = BTreeSet::new();
    for action in &script.actions {
        if action.pose.is_none() && action.expression.is_none() {
            return Err(ProjectError::Invalid(
                "each rig cue action needs a pose or expression".into(),
            ));
        }
        let cue = audio
            .word_cues
            .get(action.cue_index)
            .ok_or_else(|| ProjectError::Invalid("rig cue index out of bounds".into()))?;
        let sample = match action.boundary {
            CueBoundary::Start => cue.start_sample,
            CueBoundary::End => cue.end_sample,
        };
        // ceil(sample * fps_num / (sample_rate * fps_den)) selects the first non-anticipating frame.
        let frame = cue_frame_ceil(sample, audio.sample_rate, fps)?;
        let frame = frame
            .checked_add_signed(i64::from(action.offset_frames))
            .ok_or_else(|| ProjectError::Invalid("rig cue offset exceeds frame range".into()))?;
        if frame >= next.duration_frames {
            return Err(ProjectError::Invalid(
                "rig cue action lies beyond the final video frame".into(),
            ));
        }
        if let Some(name) = &action.pose {
            inserted_poses.insert(frame);
            rig.playback.poses.push(NamedKeyframe {
                frame,
                value: name.clone(),
                easing: action.easing,
            });
        }
        if let Some(name) = &action.expression {
            inserted_expressions.insert(frame);
            rig.playback.expressions.push(NamedKeyframe {
                frame,
                value: name.clone(),
                easing: action.easing,
            });
        }
        placements.push(RigCuePlacement {
            cue_index: action.cue_index,
            boundary: action.boundary,
            sample,
            frame,
        });
    }
    // Same-frame pose and expression keys may coexist; two keys in one track cannot.
    for (keys, inserted) in [
        (&mut rig.playback.poses, inserted_poses),
        (&mut rig.playback.expressions, inserted_expressions),
    ] {
        keys.sort_by_key(|key| key.frame);
        if keys.windows(2).any(|pair| pair[0].frame == pair[1].frame) {
            return Err(ProjectError::Invalid(
                "rig cue action collides with another key on the same track".into(),
            ));
        }
        for (index, key) in keys.iter().enumerate() {
            if inserted.contains(&key.frame)
                && ((index == 0 && key.frame != 0)
                    || (index > 0 && keys[index - 1].easing != Easing::Step))
            {
                // A first key is otherwise held from frame zero; a linear predecessor
                // otherwise starts moving toward this cue before its mapped frame.
                return Err(ProjectError::Invalid(
                    "rig cue needs a preceding step key or an initial action at frame zero".into(),
                ));
            }
        }
    }
    validate(&next)?;
    Ok(PreparedRigCues {
        scene: next,
        placements,
    })
}

// Version two authors a bounded transition rather than a jump at the cue.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RigCueTransitionAction {
    pub cue_index: usize,
    pub boundary: CueBoundary,
    #[serde(default)]
    pub offset_frames: i32,
    pub duration_frames: u64,
    #[serde(default)]
    pub pose: Option<String>,
    #[serde(default)]
    pub expression: Option<String>,
    #[serde(default)]
    pub easing: Easing,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RigCueTransitionScript {
    pub version: u32,
    pub actions: Vec<RigCueTransitionAction>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RigCueTransitionPlacement {
    pub cue_index: usize,
    pub boundary: CueBoundary,
    pub sample: u64,
    pub start_frame: u64,
    pub end_frame: u64,
}

pub struct PreparedRigCueTransitions {
    pub scene: Scene,
    pub placements: Vec<RigCueTransitionPlacement>,
}

pub fn prepare_rig_cue_transitions(
    project: &Project,
    script: &RigCueTransitionScript,
) -> Result<PreparedRigCueTransitions, ProjectError> {
    if !matches!(script.version, 2 | 3)
        || script.actions.is_empty()
        || script.actions.len() > MAX_ACTIONS
    {
        return Err(ProjectError::Invalid(
            "rig transition script needs version 2 or 3 and 1..=1024 actions".into(),
        ));
    }
    if project.scene.authoring.is_some() || !project.scene.authoring_instances.is_empty() {
        return Err(ProjectError::Invalid(
            "rig transition requires a scene without recipe ownership".into(),
        ));
    }
    let audio = project.scene.audio.as_ref().ok_or_else(|| {
        ProjectError::Invalid("rig transition requires a root audio timeline".into())
    })?;
    let mut next = project.scene.clone();
    let rig = next
        .rig
        .as_mut()
        .ok_or_else(|| ProjectError::Invalid("root rig not found".into()))?;
    let mut placements = Vec::with_capacity(script.actions.len());
    for action in &script.actions {
        if action.duration_frames == 0 || (action.pose.is_none() && action.expression.is_none()) {
            return Err(ProjectError::Invalid(
                "rig transition needs a positive duration and a pose or expression".into(),
            ));
        }
        let cue = audio
            .word_cues
            .get(action.cue_index)
            .ok_or_else(|| ProjectError::Invalid("rig cue index out of bounds".into()))?;
        let sample = match action.boundary {
            CueBoundary::Start => cue.start_sample,
            CueBoundary::End => cue.end_sample,
        };
        let anchor_frame = cue_frame_ceil(sample, audio.sample_rate, next.fps)?
            .checked_add_signed(i64::from(action.offset_frames))
            .ok_or_else(|| ProjectError::Invalid("rig cue offset exceeds frame range".into()))?;
        // V2 starts at the cue; V3 anticipates it and reaches the target there.
        let (start_frame, end_frame) = if script.version == 3 {
            (
                anchor_frame
                    .checked_sub(action.duration_frames)
                    .ok_or_else(|| {
                        ProjectError::Invalid("rig transition starts before frame zero".into())
                    })?,
                anchor_frame,
            )
        } else {
            (
                anchor_frame,
                anchor_frame
                    .checked_add(action.duration_frames)
                    .ok_or_else(|| {
                        ProjectError::Invalid("rig transition end exceeds frame range".into())
                    })?,
            )
        };
        if end_frame >= next.duration_frames {
            return Err(ProjectError::Invalid(
                "rig transition end exceeds the final video frame".into(),
            ));
        }
        placements.push(RigCueTransitionPlacement {
            cue_index: action.cue_index,
            boundary: action.boundary,
            sample,
            start_frame,
            end_frame,
        });
    }
    // Resolve in timeline order, so script ordering never changes the sampled source state.
    let mut ordered: Vec<_> = script.actions.iter().zip(&placements).collect();
    ordered.sort_by_key(|(_, placement)| placement.start_frame);
    for (action, placement) in ordered {
        for (keys, target) in [
            (&mut rig.playback.poses, &action.pose),
            (&mut rig.playback.expressions, &action.expression),
        ] {
            let Some(target) = target else { continue };
            let start = placement.start_frame;
            let end = placement.end_frame;
            // Never replace authored keys or cut through an existing/in-flight transition.
            if keys.iter().any(|key| (start..=end).contains(&key.frame)) {
                return Err(ProjectError::Invalid(
                    "rig transition collides with a key or another transition".into(),
                ));
            }
            let source = keys
                .iter()
                .rev()
                .find(|key| key.frame < start)
                .filter(|key| key.easing == Easing::Step)
                .ok_or_else(|| {
                    ProjectError::Invalid(
                        "rig transition needs a preceding step key before its start".into(),
                    )
                })?
                .value
                .clone();
            keys.push(NamedKeyframe {
                frame: start,
                value: source,
                easing: action.easing,
            });
            keys.push(NamedKeyframe {
                frame: end,
                value: target.clone(),
                easing: Easing::Step,
            });
            keys.sort_by_key(|key| key.frame);
        }
    }
    validate(&next)?;
    Ok(PreparedRigCueTransitions {
        scene: next,
        placements,
    })
}
