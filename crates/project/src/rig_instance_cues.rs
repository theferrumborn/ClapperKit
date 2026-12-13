//! Bind root audio cue boundaries to the evaluated clock of a nested rig instance.
use crate::{
    Project, ProjectError,
    rig_cues::{CueBoundary, RigCueAction, cue_frame_ceil},
    validate,
};
use rve_scene::{Content, Easing, NamedKeyframe, RigPlayback, Scene};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstanceRigCueScript {
    pub version: u32,
    /// Layer IDs from the root visual down to the selected composition instance.
    pub instance_path: Vec<String>,
    pub actions: Vec<RigCueAction>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstanceRigCuePlacement {
    pub cue_index: usize,
    pub boundary: CueBoundary,
    pub sample: u64,
    pub root_frame: u64,
    pub local_frame: u64,
}

pub struct PreparedInstanceRigCues {
    pub scene: Scene,
    pub placements: Vec<InstanceRigCuePlacement>,
    pub owner_definition: Option<String>,
    pub target_definition: String,
    pub cloned_definitions: Vec<ClonedDefinition>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClonedDefinition {
    pub source: String,
    pub clone: String,
}

fn invalid(message: impl Into<String>) -> ProjectError {
    ProjectError::Invalid(message.into())
}

/// Add cue-aligned keys to the selected instance's playback override.
/// Version 1 edits a shared definition; version 2 isolates the selected path.
pub fn prepare_instance_rig_cues(
    project: &Project,
    script: &InstanceRigCueScript,
) -> Result<PreparedInstanceRigCues, ProjectError> {
    if !matches!(script.version, 1 | 2)
        || script.instance_path.is_empty()
        || script.instance_path.len() > 16
        || script.actions.is_empty()
        || script.actions.len() > 1024
    {
        return Err(invalid(
            "instance rig cues require version 1 or 2, a path of 1..=16 layers and 1..=1024 actions",
        ));
    }
    if project.scene.authoring.is_some() || !project.scene.authoring_instances.is_empty() {
        return Err(invalid(
            "instance rig cue edit requires a scene without recipe ownership",
        ));
    }
    let audio = project
        .scene
        .audio
        .as_ref()
        .ok_or_else(|| invalid("instance rig cues require root audio"))?;
    // Resolve static ownership once. A nested owner's definition may be reused by other instances.
    let mut layers = &project.scene.layers;
    let mut owner: Option<String> = None;
    let mut selected = None;
    let mut chain = Vec::with_capacity(script.instance_path.len());
    for name in &script.instance_path {
        let index = layers
            .iter()
            .position(|layer| &layer.id == name)
            .ok_or_else(|| invalid(format!("instance path layer not found: {name}")))?;
        let layer = &layers[index];
        let Content::Composition { composition } = &layer.content else {
            return Err(invalid(format!(
                "instance path layer is not a composition: {name}"
            )));
        };
        let definition = project
            .scene
            .compositions
            .iter()
            .find(|item| item.id == *composition)
            .ok_or_else(|| invalid("instance path composition not found"))?;
        selected = Some((
            owner.clone(),
            index,
            composition.clone(),
            layer.rig_playback.clone(),
        ));
        chain.push((index, composition.clone()));
        owner = Some(composition.clone());
        layers = &definition.layers;
    }
    let (mut owner_definition, index, target_definition, existing) =
        selected.expect("nonempty path checked");
    let rig = project
        .scene
        .compositions
        .iter()
        .find(|item| item.id == target_definition)
        .and_then(|item| item.rig.as_ref())
        .ok_or_else(|| invalid("selected composition has no rig"))?;
    let mut playback: RigPlayback = existing.unwrap_or_else(|| rig.playback.clone());
    let mut placements = Vec::with_capacity(script.actions.len());
    let mut pose_frames = BTreeSet::new();
    let mut expression_frames = BTreeSet::new();
    for action in &script.actions {
        if action.pose.is_none() && action.expression.is_none() {
            return Err(invalid("each instance rig cue needs a pose or expression"));
        }
        let cue = audio
            .word_cues
            .get(action.cue_index)
            .ok_or_else(|| invalid("rig cue index out of bounds"))?;
        let sample = match action.boundary {
            CueBoundary::Start => cue.start_sample,
            CueBoundary::End => cue.end_sample,
        };
        let root_frame = cue_frame_ceil(sample, audio.sample_rate, project.scene.fps)?
            .checked_add_signed(i64::from(action.offset_frames))
            .ok_or_else(|| invalid("rig cue offset exceeds frame range"))?;
        if root_frame >= project.scene.duration_frames {
            return Err(invalid("rig cue lies beyond the final video frame"));
        }
        // Reuse the renderer's exact evaluated scene clock, including remapping and clipping.
        let tree = project
            .scene
            .evaluate_tree(root_frame)
            .map_err(|errors| invalid(format!("cannot evaluate instance at cue: {errors:?}")))?;
        let mut visual = &tree;
        for name in &script.instance_path {
            let layer = visual
                .layers
                .iter()
                .find(|item| &item.layer.id == name)
                .ok_or_else(|| {
                    invalid(format!(
                        "instance path is inactive or clipped at cue: {name}"
                    ))
                })?;
            visual = layer.child.as_deref().ok_or_else(|| {
                invalid(format!("instance path has no active child at cue: {name}"))
            })?;
        }
        if visual.scope != Some(target_definition.as_str()) {
            return Err(invalid(
                "instance path resolved to an unexpected composition",
            ));
        }
        let local_frame = visual.frame;
        for (keys, frames, target) in [
            (&mut playback.poses, &mut pose_frames, &action.pose),
            (
                &mut playback.expressions,
                &mut expression_frames,
                &action.expression,
            ),
        ] {
            if let Some(target) = target {
                frames.insert(local_frame);
                keys.push(NamedKeyframe {
                    frame: local_frame,
                    value: target.clone(),
                    easing: action.easing,
                });
            }
        }
        placements.push(InstanceRigCuePlacement {
            cue_index: action.cue_index,
            boundary: action.boundary,
            sample,
            root_frame,
            local_frame,
        });
    }
    for (keys, inserted) in [
        (&mut playback.poses, pose_frames),
        (&mut playback.expressions, expression_frames),
    ] {
        keys.sort_by_key(|key| key.frame);
        if keys.windows(2).any(|pair| pair[0].frame == pair[1].frame) {
            return Err(invalid(
                "instance rig cue collides with another key on the same local track",
            ));
        }
        for (index, key) in keys.iter().enumerate() {
            if inserted.contains(&key.frame)
                && ((index == 0 && key.frame != 0)
                    || (index > 0 && keys[index - 1].easing != Easing::Step))
            {
                return Err(invalid(
                    "instance rig cue needs a preceding local step key or an initial action at zero",
                ));
            }
        }
    }
    let mut scene = project.scene.clone();
    let mut cloned_definitions = Vec::new();
    if script.version == 2 && chain.len() > 1 {
        let mut copies = Vec::with_capacity(chain.len() - 1);
        for (depth, (_, source_id)) in chain.iter().take(chain.len() - 1).enumerate() {
            let mut hash = blake3::Hasher::new();
            hash.update(b"rve-isolated-rig-instance-v1\0");
            hash.update(&(depth as u64).to_le_bytes());
            for part in &script.instance_path {
                hash.update(&(part.len() as u64).to_le_bytes());
                hash.update(part.as_bytes());
            }
            hash.update(&(source_id.len() as u64).to_le_bytes());
            hash.update(source_id.as_bytes());
            let clone_id = format!("rve.rigclone.{}", hash.finalize().to_hex());
            if scene.compositions.iter().any(|item| item.id == clone_id)
                || cloned_definitions
                    .iter()
                    .any(|item: &ClonedDefinition| item.clone == clone_id)
            {
                return Err(invalid("isolated rig composition ID already exists"));
            }
            let mut copy = scene
                .compositions
                .iter()
                .find(|item| &item.id == source_id)
                .ok_or_else(|| invalid("instance owner disappeared"))?
                .clone();
            copy.id = clone_id.clone();
            cloned_definitions.push(ClonedDefinition {
                source: source_id.clone(),
                clone: clone_id,
            });
            copies.push(copy);
        }
        // Only references along the selected path are rewritten; siblings keep original definitions.
        for depth in 0..copies.len().saturating_sub(1) {
            let layer = &mut copies[depth].layers[chain[depth + 1].0];
            let Content::Composition { composition } = &mut layer.content else {
                return Err(invalid("isolated instance path changed"));
            };
            *composition = cloned_definitions[depth + 1].clone.clone();
        }
        copies.last_mut().expect("nonempty clone chain").layers[index].rig_playback =
            Some(playback);
        let Content::Composition { composition } = &mut scene.layers[chain[0].0].content else {
            return Err(invalid("isolated root instance changed"));
        };
        *composition = cloned_definitions[0].clone.clone();
        owner_definition = cloned_definitions.last().map(|record| record.clone.clone());
        scene.compositions.extend(copies);
    } else {
        let selected_layer = match &owner_definition {
            None => &mut scene.layers[index],
            Some(owner) => {
                &mut scene
                    .compositions
                    .iter_mut()
                    .find(|item| &item.id == owner)
                    .ok_or_else(|| invalid("instance owner disappeared"))?
                    .layers[index]
            }
        };
        selected_layer.rig_playback = Some(playback);
    }
    // Validate the entire resulting graph before a caller can publish it.
    validate(&scene)?;
    Ok(PreparedInstanceRigCues {
        scene,
        placements,
        owner_definition,
        target_definition,
        cloned_definitions,
    })
}
