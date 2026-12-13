//! Apply manually supplied Rhubarb-format cues to editable root mouth layers.
use clap::{Args, ValueEnum};
use rve_project::{Project, scene_edit::EditOperation};
use rve_scene::{Easing, Keyframe, Property, Track};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    path::PathBuf,
};

#[derive(Args)]
pub struct MouthCues {
    /// A direct RVE scene whose root layers contain mouth artwork.
    scene: PathBuf,
    /// Ordered mouth intervals in seconds.
    cues: PathBuf,
    /// Input format for timed mouth poses.
    #[arg(long, value_enum, default_value_t = CueFormat::Rhubarb)]
    format: CueFormat,
    /// Shape-to-layer mapping, for example --map X=mouth-rest --map D=mouth-open.
    #[arg(long, required = true, num_args = 1..)]
    map: Vec<String>,
    /// Apply to a named composition on its local clock.
    #[arg(long)]
    composition: Option<String>,
    /// First frame of the recorded take on the selected owner clock.
    #[arg(long, default_value_t = 0)]
    offset_frames: u64,
    /// Shape shown before, between and after cues.
    #[arg(long, default_value = "X")]
    rest: String,
    /// New scene in the source scene's directory.
    #[arg(long)]
    output: PathBuf,
}

#[derive(Clone, Copy, ValueEnum)]
enum CueFormat {
    Rhubarb,
    Audacity,
}

#[derive(Deserialize)]
struct Input {
    #[serde(rename = "mouthCues")]
    mouth_cues: Vec<Cue>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cue {
    #[serde(deserialize_with = "number_text")]
    start: String,
    #[serde(deserialize_with = "number_text")]
    end: String,
    value: String,
}

fn number_text<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let number = Box::<serde_json::value::RawValue>::deserialize(d)?;
    Ok(number.get().to_owned())
}

fn read_labels(bytes: &[u8]) -> Result<Input, Box<dyn Error>> {
    let text = std::str::from_utf8(bytes)?.trim_start_matches('\u{feff}');
    let mut mouth_cues = Vec::new();
    for (index, line) in text.lines().enumerate() {
        // Audacity's standard label track has one region per tab-separated row.
        let mut fields = line.split('\t');
        let row = (fields.next(), fields.next(), fields.next(), fields.next());
        let (Some(start), Some(end), Some(value), None) = row else {
            return Err(format!("expected start, end and shape on label row {}", index + 1).into());
        };
        if mouth_cues.len() == 4096 {
            return Err("too many mouth regions".into());
        }
        mouth_cues.push(Cue {
            start: start.into(),
            end: end.into(),
            value: value.into(),
        });
    }
    Ok(Input { mouth_cues })
}

// Preserve decimal cue boundaries as integer ratios before converting to scene frames.
fn decimal(raw: &str) -> Result<(u128, u128), Box<dyn Error>> {
    // JSON cue times use decimal seconds; reject exponent or rational syntax.
    if raw.contains(['e', 'E', '/']) {
        return Err("cue time must be a nonnegative decimal without exponent".into());
    }
    let time: crate::preview_time::PreviewTime = raw.parse()?;
    Ok((u128::from(time.numerator), u128::from(time.denominator)))
}

fn cmp(a: (u128, u128), b: (u128, u128)) -> Result<std::cmp::Ordering, Box<dyn Error>> {
    Ok(a.0
        .checked_mul(b.1)
        .ok_or("cue comparison overflow")?
        .cmp(&b.0.checked_mul(a.1).ok_or("cue comparison overflow")?))
}

fn frame(time: (u128, u128), fps: rve_scene::FrameRate) -> Result<u64, Box<dyn Error>> {
    let n = time
        .0
        .checked_mul(u128::from(fps.numerator))
        .ok_or("cue frame overflow")?;
    let d = time
        .1
        .checked_mul(u128::from(fps.denominator))
        .ok_or("cue frame overflow")?;
    Ok(u64::try_from(
        n.checked_add(d - 1).ok_or("cue frame overflow")? / d,
    )?)
}

pub fn run(args: MouthCues) -> Result<Value, Box<dyn Error>> {
    let project = Project::open(&args.scene)?;
    let output = crate::caption_common::output_path(&project, &args.output)?;
    let (owner_layers, owner_rig, duration) = match args.composition.as_deref() {
        Some(name) => {
            let owner = project
                .scene
                .compositions
                .iter()
                .find(|item| item.id == name)
                .ok_or("composition not found")?;
            (&owner.layers, &owner.rig, owner.duration_frames)
        }
        None => (
            &project.scene.layers,
            &project.scene.rig,
            project.scene.duration_frames,
        ),
    };

    let bytes = crate::read_bounded_file(&args.cues, 1024 * 1024)?;
    let input: Input = match args.format {
        CueFormat::Rhubarb => serde_json::from_slice(&bytes)?,
        CueFormat::Audacity => read_labels(&bytes)?,
    };
    if input.mouth_cues.is_empty() || input.mouth_cues.len() > 4096 {
        return Err("mouthCues needs 1 to 4096 entries".into());
    }
    let mut mapping = BTreeMap::<String, String>::new();
    let mut layers = BTreeSet::new();
    for pair in args.map {
        let (shape, layer) = pair
            .split_once('=')
            .ok_or("each --map must be SHAPE=LAYER")?;
        if !matches!(shape, "A" | "B" | "C" | "D" | "E" | "F" | "G" | "H" | "X")
            || layer.is_empty()
            || mapping.insert(shape.to_owned(), layer.to_owned()).is_some()
            || !layers.insert(layer.to_owned())
        {
            return Err("each Rhubarb shape and each target layer must be unique".into());
        }
    }
    if !mapping.contains_key(&args.rest) {
        return Err("rest shape must have a mapping".into());
    }
    if args.offset_frames >= duration {
        return Err("take offset is outside scene".into());
    }
    // A rig expression can multiply a mouth's opacity and conflict with a cue track.
    if owner_rig.as_ref().is_some_and(|rig| {
        rig.expressions
            .iter()
            .flat_map(|expr| &expr.parts)
            .any(|part| layers.contains(&part.layer) && part.delta.opacity != 1.0)
    }) {
        return Err("an existing rig expression controls a mapped mouth layer's opacity".into());
    }
    for name in &layers {
        let layer = owner_layers
            .iter()
            .find(|layer| &layer.id == name)
            .ok_or("mapped mouth layer missing")?;
        if layer.start_frame != 0
            || layer.end_frame.is_some_and(|end| end != duration)
            || layer.timeline.is_some()
            || layer.audio_driver.is_some()
            || layer
                .animations
                .iter()
                .any(|track| track.property == Property::Opacity)
        {
            return Err(format!("mouth layer {name} must span the scene without retiming, audio driver or opacity track").into());
        }
    }
    // Map half-open boundaries to the first scene frame at or after each timestamp.
    let mut events = BTreeMap::from([(0_u64, args.rest.clone())]);
    let mut previous = (0_u128, 1_u128);
    let mut collapsed = 0_usize;
    for cue in input.mouth_cues {
        let start = decimal(&cue.start)?;
        let end = decimal(&cue.end)?;
        if cmp(start, end)? != std::cmp::Ordering::Less
            || cmp(start, previous)? == std::cmp::Ordering::Less
        {
            return Err("mouth cues must have positive duration and cannot overlap".into());
        }
        if !mapping.contains_key(&cue.value) {
            return Err(format!("unmapped mouth shape {}", cue.value).into());
        }
        let begin = args
            .offset_frames
            .checked_add(frame(start, project.scene.fps)?)
            .ok_or("frame overflow")?;
        let finish = args
            .offset_frames
            .checked_add(frame(end, project.scene.fps)?)
            .ok_or("frame overflow")?;
        if finish > duration {
            return Err("mouth cue extends beyond scene".into());
        }
        if begin == finish {
            collapsed += 1;
        } else {
            events.insert(begin, cue.value);
            if finish < duration {
                events.insert(finish, args.rest.clone());
            }
        }
        previous = end;
    }
    if events.len().saturating_mul(layers.len()) > 65536 {
        return Err("mouth animation exceeds 65536 generated keys".into());
    }
    let operations: Vec<_> = mapping
        .iter()
        .map(|(shape, layer)| {
            let keyframes = events
                .iter()
                .map(|(&frame, current)| Keyframe {
                    frame,
                    value: if shape == current { 1.0 } else { 0.0 },
                    easing: Easing::Step,
                })
                .collect();
            EditOperation::AddScopedTrack {
                id: layer.clone(),
                composition: args.composition.clone(),
                track: Track {
                    property: Property::Opacity,
                    keyframes,
                },
            }
        })
        .collect();
    let hash = crate::caption_common::publish(&project, &output, &operations)?;
    Ok(
        json!({"output":output, "content_hash":hash, "clock":"first frame at or after each cue boundary",
        "events":events, "cues_shorter_than_frame":collapsed, "composition":args.composition, "scope":"maps supplied shapes on the selected owner clock; no speech recognition"}),
    )
}
