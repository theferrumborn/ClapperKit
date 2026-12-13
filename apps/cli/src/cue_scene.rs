//! Translate named code-first cues to editable root scene animation tracks.
//!
//! This bridge does not execute Motion Canvas coroutines. It uses the scene's
//! global frame clock and rejects features that could change that clock or
//! transform the authored motion after the generated tracks are evaluated.

use std::collections::BTreeMap;

use rve_compose::{Easing as ComposeEasing, cues::CueSheet};
use rve_project::scene_edit::{
    EDIT_REQUEST_VERSION, EditOperation, EditRequest, apply_edit_operations,
};
use rve_scene::{Easing, Keyframe, Layer, Property, Scene, Track};

/// Resolve a cue sheet and apply its tracks to a private copy of the scene.
pub fn apply(scene: &Scene, sheet: CueSheet) -> Result<(Scene, BTreeMap<String, u32>), String> {
    if scene.authoring.is_some() || !scene.authoring_instances.is_empty() {
        return Err("cue editing does not support managed recipe scenes".into());
    }
    rve_project::validate(scene).map_err(|error| error.to_string())?;
    let resolved = sheet.resolve()?;
    if resolved
        .cue_frames
        .values()
        .any(|frame| u64::from(*frame) > scene.duration_frames)
    {
        return Err("cue lies outside scene duration".into());
    }
    let schedule = resolved.motion.compile()?;
    if u64::from(schedule.duration_frames) > scene.duration_frames {
        return Err("cue motion exceeds scene duration".into());
    }
    let mut operations = Vec::new();
    for (id, animations) in schedule.tracks {
        let mut candidates = scene.layers.iter().filter(|layer| layer.id == id);
        let layer = candidates
            .next()
            .ok_or_else(|| format!("root layer {id:?} not found"))?;
        if candidates.next().is_some() {
            return Err(format!("root layer {id:?} is ambiguous"));
        }
        if layer.timeline.is_some()
            || layer.motion_path.is_some()
            || layer.rig_attachment.is_some()
            || layer.rig_playback.is_some()
            || layer.audio_driver.is_some()
            || layer.text_motion.is_some()
        {
            return Err(format!(
                "layer {id:?} has an unsupported clock or transform driver"
            ));
        }
        let layer_end = layer.end_frame.unwrap_or(scene.duration_frames);
        for animation in animations {
            let property = property(&animation.property)?;
            if layer
                .animations
                .iter()
                .any(|track| track.property == property)
            {
                return Err(format!(
                    "layer {id:?} already has an animation for {}",
                    animation.property
                ));
            }
            let first = animation.keyframes.first().ok_or("empty cue track")?;
            let last = animation.keyframes.last().ok_or("empty cue track")?;
            if u64::from(first.frame) < layer.start_frame || u64::from(last.frame) > layer_end {
                return Err(format!("cue track lies outside layer {id:?} visibility"));
            }
            let mut keys = Vec::with_capacity(animation.keyframes.len().saturating_add(1));
            if u64::from(first.frame) > layer.start_frame {
                // Scene tracks hold their first key backwards, so keep the layer's base until the cue.
                keys.push(Keyframe {
                    frame: layer.start_frame,
                    value: base(layer, property),
                    easing: Easing::Step,
                });
            }
            keys.extend(animation.keyframes.into_iter().map(|key| Keyframe {
                frame: u64::from(key.frame),
                value: key.value,
                easing: easing(key.easing),
            }));
            operations.push(EditOperation::AddTrack {
                id: id.clone(),
                track: Track {
                    property,
                    keyframes: keys,
                },
            });
        }
    }
    if operations.is_empty() {
        return Ok((scene.clone(), resolved.cue_frames));
    }
    let request = EditRequest {
        version: EDIT_REQUEST_VERSION,
        operations,
    };
    let scene = apply_edit_operations(scene, &request).map_err(|error| error.to_string())?;
    Ok((scene, resolved.cue_frames))
}

fn property(value: &str) -> Result<Property, String> {
    match value {
        "x" => Ok(Property::X),
        "y" => Ok(Property::Y),
        "scale_x" => Ok(Property::ScaleX),
        "scale_y" => Ok(Property::ScaleY),
        "rotation_degrees" => Ok(Property::RotationDegrees),
        "opacity" => Ok(Property::Opacity),
        _ => Err(format!("unsupported cue property {value:?}")),
    }
}

fn base(layer: &Layer, property: Property) -> f64 {
    match property {
        Property::X => layer.transform.x,
        Property::Y => layer.transform.y,
        Property::ScaleX => layer.transform.scale_x,
        Property::ScaleY => layer.transform.scale_y,
        Property::RotationDegrees => layer.transform.rotation_degrees,
        Property::Opacity => layer.transform.opacity,
    }
}

fn easing(value: ComposeEasing) -> Easing {
    match value {
        ComposeEasing::Linear => Easing::Linear,
        ComposeEasing::Step => Easing::Step,
        ComposeEasing::EaseInOut => Easing::CubicBezier {
            x1: 0.42,
            y1: 0.0,
            x2: 0.58,
            y2: 1.0,
        },
        // Preserve the SDK's time-reversed ease-out curve instead of substituting linear motion.
        ComposeEasing::EaseIn => Easing::CubicBezier {
            x1: 0.7,
            y1: 0.0,
            x2: 0.84,
            y2: 0.0,
        },
        ComposeEasing::EaseOut => Easing::CubicBezier {
            x1: 0.16,
            y1: 1.0,
            x2: 0.3,
            y2: 1.0,
        },
    }
}
