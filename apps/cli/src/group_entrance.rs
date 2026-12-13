//! Author coordinated fade and translation entrances on native scene layers.
use clap::{Args, ValueEnum};
use rve_project::Project;
use rve_project::scene_edit::{
    EditOperation, EditRequest, MAX_EDIT_OPERATIONS, apply_edit_operations,
};
use rve_scene::{Easing, Keyframe, Property, Scene, Track};
use serde_json::{Value, json};
use std::{collections::BTreeSet, error::Error, fs, path::PathBuf};

#[derive(Clone, Copy, ValueEnum)]
pub enum EntranceEase {
    Linear,
    EaseInOut,
    EaseOut,
}

impl EntranceEase {
    fn easing(self) -> Easing {
        match self {
            Self::Linear => Easing::Linear,
            Self::EaseInOut => Easing::CubicBezier {
                x1: 0.42,
                y1: 0.0,
                x2: 0.58,
                y2: 1.0,
            },
            Self::EaseOut => Easing::CubicBezier {
                x1: 0.16,
                y1: 1.0,
                x2: 0.3,
                y2: 1.0,
            },
        }
    }
}

#[derive(Args)]
pub struct GroupEntrance {
    /// Editable source scene.
    scene: PathBuf,
    /// Select layers in entrance order; repeat once for each layer.
    #[arg(long, required = true)]
    layer: Vec<String>,
    /// Optional composition whose local clock owns the selected layers.
    #[arg(long)]
    composition: Option<String>,
    /// New output scene path.
    #[arg(long)]
    output: PathBuf,
    /// Start on the owning scene or composition frame clock.
    #[arg(long, default_value_t = 0)]
    start: u64,
    /// Duration of each individual entrance in frames.
    #[arg(long)]
    duration: u64,
    /// Difference in start frames between adjacent layers.
    #[arg(long, default_value_t = 0)]
    stagger: u64,
    /// Initial X displacement relative to the existing layer position.
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    from_x: f64,
    /// Initial Y displacement relative to the existing layer position.
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    from_y: f64,
    /// Animate opacity from zero to its existing layer value.
    #[arg(long)]
    fade: bool,
    /// Easing function.
    #[arg(long, value_enum, default_value_t = EntranceEase::EaseOut)]
    ease: EntranceEase,
}

fn prepare(scene: &Scene, args: &GroupEntrance) -> Result<(Scene, Vec<Value>), Box<dyn Error>> {
    if args.layer.len() > 128 || args.layer.is_empty() || args.duration == 0 {
        return Err("entrance requires 1..=128 layers and a positive duration".into());
    }
    if !args.from_x.is_finite() || !args.from_y.is_finite() {
        return Err("entrance offsets must be finite".into());
    }
    if args.from_x == 0.0 && args.from_y == 0.0 && !args.fade {
        return Err("choose --fade, --from-x or --from-y".into());
    }
    let owner = match args.composition.as_deref() {
        Some(id) => scene.composition(id).ok_or("composition not found")?,
        None => scene.visual(),
    };
    let mut unique = BTreeSet::new();
    let mut ops = Vec::new();
    let mut placements = Vec::new();
    for (i, id) in args.layer.iter().enumerate() {
        if !unique.insert(id) {
            return Err("layer IDs must be unique".into());
        }
        let layer = owner
            .layers
            .iter()
            .find(|layer| &layer.id == id)
            .ok_or_else(|| format!("layer {id:?} not found in selected owner"))?;
        if layer.timeline.is_some()
            || layer.motion_path.is_some()
            || layer.rig_attachment.is_some()
            || layer.rig_playback.is_some()
            || layer.audio_driver.is_some()
            || layer.text_motion.is_some()
        {
            return Err(format!("layer {id:?} has a time or transform driver").into());
        }
        let start = args
            .start
            .checked_add(
                args.stagger
                    .checked_mul(i as u64)
                    .ok_or("stagger overflow")?,
            )
            .ok_or("start frame overflow")?;
        let end = start
            .checked_add(args.duration)
            .ok_or("end frame overflow")?;
        if start < layer.start_frame
            || end >= layer.end_frame.unwrap_or(owner.duration_frames)
            || end >= owner.duration_frames
        {
            return Err(format!(
                "entrance for {id:?} must reach its final state while the layer is visible"
            )
            .into());
        }
        let tracks = [
            (
                Property::X,
                layer.transform.x + args.from_x,
                layer.transform.x,
                args.from_x != 0.0,
            ),
            (
                Property::Y,
                layer.transform.y + args.from_y,
                layer.transform.y,
                args.from_y != 0.0,
            ),
            (Property::Opacity, 0.0, layer.transform.opacity, args.fade),
        ];
        for (property, from, to, enabled) in tracks {
            if !enabled {
                continue;
            }
            if !from.is_finite()
                || layer
                    .animations
                    .iter()
                    .any(|track| track.property == property)
            {
                return Err(format!(
                    "layer {id:?} already animates {property:?} or has an invalid offset"
                )
                .into());
            }
            // Before the first key the renderer holds its value, keeping entrances stable.
            let track = Track {
                property,
                keyframes: vec![
                    Keyframe {
                        frame: start,
                        value: from,
                        easing: args.ease.easing(),
                    },
                    Keyframe {
                        frame: end,
                        value: to,
                        easing: Easing::Linear,
                    },
                ],
            };
            ops.push(EditOperation::AddScopedTrack {
                id: id.clone(),
                composition: args.composition.clone(),
                track,
            });
        }
        placements.push(json!({"layer":id,"start_frame":start,"end_frame":end}));
    }
    let mut candidate = scene.clone();
    for batch in ops.chunks(MAX_EDIT_OPERATIONS) {
        candidate = apply_edit_operations(
            &candidate,
            &EditRequest {
                version: 1,
                operations: batch.to_vec(),
            },
        )?;
    }
    Ok((candidate, placements))
}

pub fn run(args: GroupEntrance) -> Result<Value, Box<dyn Error>> {
    let project = Project::open(&args.scene)?;
    project.check_output(&args.output)?;
    let parent = args
        .output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    if fs::canonicalize(parent)? != project.root {
        return Err("entrance output must remain beside source assets".into());
    }
    let (scene, placements) = prepare(&project.scene, &args)?;
    rve_project::validate_inputs(&scene, &project.root)?;
    let bytes = serde_json::to_vec_pretty(&scene)?;
    if rve_scene::parse_scene_bytes(&bytes)? != scene {
        return Err("entrance scene changes during JSON readback".into());
    }
    rve_project::atomic_write_new(&args.output, &bytes)?;
    Ok(json!({"output":fs::canonicalize(args.output)?, "placements":placements}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Scene {
        rve_scene::parse_scene_bytes(
            br#"{"schema_version":35,"name":"entrance","width":100,"height":100,
            "fps":{"numerator":25,"denominator":1},"duration_frames":40,
            "background":[0,0,0,1],"fonts":[],"layers":[
              {"id":"one","content":{"type":"rect","width":10,"height":10},
               "color":[1,1,1,1],"transform":{"x":10,"y":20,"opacity":0.8}},
              {"id":"two","content":{"type":"rect","width":10,"height":10},
               "color":[1,1,1,1],"transform":{"x":30,"y":40,"opacity":0.5}}
            ]}"#,
        )
        .unwrap()
    }

    fn args() -> GroupEntrance {
        GroupEntrance {
            scene: PathBuf::new(),
            output: PathBuf::new(),
            composition: None,
            layer: vec!["one".into(), "two".into()],
            start: 4,
            duration: 10,
            stagger: 5,
            from_x: -8.0,
            from_y: 0.0,
            fade: true,
            ease: EntranceEase::Linear,
        }
    }

    #[test]
    fn stagger_keeps_original_positions_and_alpha_as_targets() {
        let scene = fixture();
        let (result, placements) = prepare(&scene, &args()).unwrap();
        assert_eq!(placements[0]["start_frame"], 4);
        assert_eq!(placements[1]["start_frame"], 9);
        let a = &result.layers[0];
        let b = &result.layers[1];
        let value = |layer: &rve_scene::Layer, property, frame| {
            layer
                .animations
                .iter()
                .find(|track| track.property == property)
                .unwrap()
                .evaluate(frame)
        };
        assert_eq!(value(a, Property::X, 0), 2.0);
        assert_eq!(value(a, Property::X, 9), 6.0);
        assert_eq!(value(a, Property::X, 14), 10.0);
        assert_eq!(value(b, Property::Opacity, 9), 0.0);
        assert_eq!(value(b, Property::Opacity, 19), 0.5);
        // Reject replacing pre-existing tracks and invalid late placements atomically.
        assert!(prepare(&result, &args()).is_err());
        let mut late = args();
        late.start = 30;
        assert!(prepare(&scene, &late).is_err());
    }
}
