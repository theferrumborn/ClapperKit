//! Author bounded local rig transitions anchored to root audio cues.
use crate::{
    Project, ProjectError,
    rig_cues::{CueBoundary, RigCueAction},
    rig_instance_cues::{ClonedDefinition, InstanceRigCueScript, prepare_instance_rig_cues},
    validate,
};
use rve_scene::{Easing, NamedKeyframe, Scene};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalAnchor {
    Start,
    End,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstanceTransitionAction {
    pub cue_index: usize,
    pub boundary: CueBoundary,
    #[serde(default)]
    pub offset_frames: i32,
    pub duration_local_frames: u64,
    pub anchor: LocalAnchor,
    #[serde(default)]
    pub pose: Option<String>,
    #[serde(default)]
    pub expression: Option<String>,
    #[serde(default)]
    pub easing: Easing,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstanceTransitionScript {
    pub version: u32,
    pub instance_path: Vec<String>,
    pub isolate: bool,
    pub actions: Vec<InstanceTransitionAction>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstanceTransitionPlacement {
    pub cue_index: usize,
    pub boundary: CueBoundary,
    pub sample: u64,
    pub root_frame: u64,
    pub local_anchor: u64,
    pub local_start: u64,
    pub local_end: u64,
}

pub struct PreparedInstanceTransitions {
    pub scene: Scene,
    pub placements: Vec<InstanceTransitionPlacement>,
    pub owner_definition: Option<String>,
    pub target_definition: String,
    pub cloned_definitions: Vec<ClonedDefinition>,
}

fn invalid(message: &str) -> ProjectError {
    ProjectError::Invalid(message.into())
}

/// Resolve the selected instance using the same clock and isolation rules as cue jumps.
pub fn prepare_instance_transitions(
    project: &Project,
    script: &InstanceTransitionScript,
) -> Result<PreparedInstanceTransitions, ProjectError> {
    if script.version != 1 {
        return Err(invalid("instance transition script requires version 1"));
    }
    let jumps = InstanceRigCueScript {
        version: if script.isolate { 2 } else { 1 },
        instance_path: script.instance_path.clone(),
        actions: script
            .actions
            .iter()
            .map(|a| RigCueAction {
                cue_index: a.cue_index,
                boundary: a.boundary,
                offset_frames: a.offset_frames,
                pose: a.pose.clone(),
                expression: a.expression.clone(),
                easing: Easing::Step,
            })
            .collect(),
    };
    let mut prepared = prepare_instance_rig_cues(project, &jumps)?;
    let duration = prepared
        .scene
        .compositions
        .iter()
        .find(|c| c.id == prepared.target_definition)
        .ok_or_else(|| invalid("target composition disappeared"))?
        .duration_frames;
    let mut placements = Vec::with_capacity(script.actions.len());
    for (action, cue) in script.actions.iter().zip(&prepared.placements) {
        if action.duration_local_frames == 0 {
            return Err(invalid("local transition duration must be positive"));
        }
        let (start, end) = match action.anchor {
            LocalAnchor::Start => (
                cue.local_frame,
                cue.local_frame
                    .checked_add(action.duration_local_frames)
                    .ok_or_else(|| invalid("local transition overflows"))?,
            ),
            LocalAnchor::End => (
                cue.local_frame
                    .checked_sub(action.duration_local_frames)
                    .ok_or_else(|| invalid("local transition starts before frame zero"))?,
                cue.local_frame,
            ),
        };
        if end >= duration {
            return Err(invalid("local transition exceeds target duration"));
        }
        placements.push(InstanceTransitionPlacement {
            cue_index: cue.cue_index,
            boundary: cue.boundary,
            sample: cue.sample,
            root_frame: cue.root_frame,
            local_anchor: cue.local_frame,
            local_start: start,
            local_end: end,
        });
    }
    let layers = match &prepared.owner_definition {
        None => &mut prepared.scene.layers,
        Some(owner) => {
            &mut prepared
                .scene
                .compositions
                .iter_mut()
                .find(|c| &c.id == owner)
                .ok_or_else(|| invalid("instance owner disappeared"))?
                .layers
        }
    };
    let playback = layers
        .iter_mut()
        .find(|layer| Some(&layer.id) == script.instance_path.last())
        .and_then(|layer| layer.rig_playback.as_mut())
        .ok_or_else(|| invalid("selected playback disappeared"))?;
    // Remove only the temporary cue keys; collision checks in the jump preparation ensure they were newly inserted.
    for (action, cue) in script.actions.iter().zip(&prepared.placements) {
        if action.pose.is_some() {
            playback.poses.retain(|k| k.frame != cue.local_frame);
        }
        if action.expression.is_some() {
            playback.expressions.retain(|k| k.frame != cue.local_frame);
        }
    }
    let mut ordered: Vec<_> = script.actions.iter().zip(&placements).collect();
    ordered.sort_by_key(|(_, p)| p.local_start);
    for (action, placement) in ordered {
        for (keys, target) in [
            (&mut playback.poses, &action.pose),
            (&mut playback.expressions, &action.expression),
        ] {
            let Some(target) = target else { continue };
            let start = placement.local_start;
            let end = placement.local_end;
            if keys.iter().any(|k| (start..=end).contains(&k.frame)) {
                return Err(invalid(
                    "local transition collides with a key or another transition",
                ));
            }
            // A held source prevents interpolation from beginning before the local transition.
            let source = keys
                .iter()
                .rev()
                .find(|k| k.frame < start)
                .filter(|k| k.easing == Easing::Step)
                .ok_or_else(|| invalid("local transition needs a preceding step key"))?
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
            keys.sort_by_key(|k| k.frame);
        }
    }
    validate(&prepared.scene)?;
    Ok(PreparedInstanceTransitions {
        scene: prepared.scene,
        placements,
        owner_definition: prepared.owner_definition,
        target_definition: prepared.target_definition,
        cloned_definitions: prepared.cloned_definitions,
    })
}
