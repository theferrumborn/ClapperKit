//! Compact, agent-authored motion-graphics compositions.
//!
//! This is the authoring layer above the renderer: a small JSON document with
//! design tokens, scenes, elements, entrances/exits, simple property tracks
//! and crossfades. CLI authoring targets the current scene schema; the frozen
//! agent compiler retains its Scene18 contract.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

mod analysis_budget;
mod audio_links;
mod authoring_blocks;
mod clip_clock;

/// Maximum admitted byte size for a single `motion.json` composition document (8 MiB).
pub const MAX_MOTION_INPUT_BYTES: usize = 8 * 1_048_576;
mod code_node;
mod component_files;
mod component_params;
mod component_reactive;
mod csg3d;
mod data_blocks;
mod fit;
mod flow;
mod latex_node;
mod layout;
mod layout_blocks;
mod mermaid;
mod model3d_blocks;
mod notation_nodes;
mod overrides;
mod pivot;
mod playback;
mod procedural3d_blocks;
mod reactive_timeline;
pub mod registry;
pub mod signals;
mod sketch;
mod stack_measure;
mod tech_blocks;
mod variables;
mod visual_blocks;
pub use audio_links::LinkedAudioTrack;
pub use fit::ImageFit;
pub use flow::Flow;
pub use layout::{Padding, PaddingSides, Place, Stack, StackItem};
use pivot::PivotCompiler;

/// Current compact-authoring format version.
pub const FORMAT_VERSION: u32 = 1;
/// Scene version emitted by current CLI and native-editor authoring.
pub const SCENE_VERSION: u32 = rve_scene::SCHEMA_VERSION;
/// Historical scene contract retained by the frozen agent compiler.
pub const FROZEN_AGENT_SCENE_VERSION: u32 = 18;

#[derive(Debug, Clone, Deserialize)]
pub struct Composition {
    pub format_version: u32,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub fps: Fps,
    pub background: ColorSpec,
    pub theme: Theme,
    pub font: Font,
    /// CLI-only extra named fonts (for example `bold`, `mono`), referenced by `text` elements via `font`.
    #[serde(default)]
    pub fonts: BTreeMap<String, Font>,
    /// Existing scene-relative visual assets; no images are generated here.
    #[serde(default)]
    pub assets: Vec<VisualAsset>,
    #[serde(default)]
    pub audio: Option<AudioSpec>,
    /// CLI-only output audio; asset paths are relative to the compiled scene.
    #[serde(default)]
    pub audio_timeline: Option<rve_scene::AudioTimeline>,
    /// CLI-only tracks whose window and speed are derived from a root video clip.
    pub linked_audio_tracks: Option<Vec<LinkedAudioTrack>>,
    /// CLI-only reusable visual definitions with isolated local clocks.
    #[serde(default)]
    pub components: Vec<MotionComponent>,
    /// CLI-only project-relative external component files, resolved before compilation.
    pub component_files: Option<Vec<String>>,
    /// CLI-only root camera on the output clock; pans, zooms and rolls every scene layer.
    pub camera: Option<MotionCamera>,
    /// CLI-only native 2D rig owned by the root scene; playback frames count from the start of the video.
    pub rig: Option<rve_scene::Rig>,
    pub scenes: Vec<Scene>,
}

/// Pan/zoom form of the native scene camera. Identity when every field is omitted.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MotionCamera {
    /// Canvas point shown at the canvas centre; defaults to the centre itself.
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub zoom: Option<f64>,
    #[serde(default)]
    pub roll_degrees: f64,
    /// Tracks for `x`, `y`, `zoom` or `roll_degrees`; frames count from the start of the video.
    #[serde(default)]
    pub keyframes: Vec<MotionTrack>,
}

/// Count a text element's content from `from` to `to` over scene-local frames.
#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Count {
    pub from: f64,
    pub to: f64,
    pub start_frame: u32,
    pub end_frame: u32,
    #[serde(default)]
    pub decimals: u8,
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub suffix: String,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct MotionComponent {
    pub id: String,
    pub width: u32,
    pub height: u32,
    pub duration_frames: u32,
    pub elements: Vec<Element>,
    /// Optional measured stacks inside this reusable component.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stacks: Vec<Stack>,
    /// Native 2D rig owned by this component; playback frames are component-local.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rig: Option<rve_scene::Rig>,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct VisualAsset {
    pub id: String,
    pub path: String,
    pub kind: VisualAssetKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VisualAssetKind {
    Png,
    Svg,
    Clip,
    Hdr,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AudioSpec {
    /// WAV path relative to the composition file's directory.
    pub path: String,
}

#[derive(Debug, Clone, Copy, Deserialize, serde::Serialize)]
pub struct Fps {
    pub numerator: u32,
    pub denominator: u32,
}

/// CLI-only bounded native clip timing, expressed in source frames.
#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct MotionClip {
    pub source_fps: Fps,
    pub source_start_frame: u64,
    pub source_frames: u64,
    /// Exact positive source-time multiplier; absent means normal speed.
    pub playback_rate: Option<Fps>,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(untagged)]
pub enum ColorSpec {
    Token(String),
    Rgba([f32; 4]),
}

/// CLI-authored gradient with theme-aware stop colors.
#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum MotionGradient {
    Linear {
        start: [f64; 2],
        end: [f64; 2],
        stops: Vec<MotionGradientStop>,
    },
    Radial {
        center: [f64; 2],
        radius: f64,
        stops: Vec<MotionGradientStop>,
    },
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct MotionGradientStop {
    pub offset: f64,
    pub color: ColorSpec,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Theme {
    pub text: ColorSpec,
    pub accent: ColorSpec,
    pub muted: ColorSpec,
    /// CLI-only extra named colours (for example `surface`, `positive`), usable as tokens.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub colors: BTreeMap<String, ColorSpec>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Font {
    /// Path relative to the compiled scene file, exactly as the engine expects.
    pub path: String,
    pub family: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Scene {
    pub id: String,
    pub duration_frames: u32,
    /// Crossfade overlap with the previous scene. The outgoing scene fades over
    /// this overlap; the incoming scene's entrance begins at its start.
    #[serde(default)]
    pub transition_frames: u32,
    /// Optional transition kind for this scene's incoming overlap. Frames may be
    /// supplied here; otherwise transition_frames is used.
    pub transition: Option<TransitionSpec>,
    pub elements: Vec<Element>,
    #[serde(default)]
    pub captions: Vec<Caption>,
    /// CLI-only: delay each successive element entrance by this many more frames.
    #[serde(default)]
    pub stagger_frames: u32,
    /// CLI-only: in each list, an element's entrance begins when the previous one ends.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chains: Vec<Vec<String>>,
    /// CLI-only row/column placement of listed elements, resolved before compilation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stacks: Vec<Stack>,
    /// CLI-only bounded scheduling tree, expanded after layout.
    #[serde(default)]
    pub flow: Option<Flow>,
    /// Resolved root bounds retained for the layout overflow diagnostic.
    #[doc(hidden)]
    #[serde(skip)]
    pub layout_bounds: Vec<[f64; 4]>,
    /// CLI-only: each successive element with an `exit` leaves this many frames after the previous.
    #[serde(default)]
    pub exit_stagger_frames: u32,
    /// CLI-only: in each list, an element's exit begins when the previous one ends.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exit_chains: Vec<Vec<String>>,
}

/// Run the listed entrances back to back; each keeps its own delay as a pause before it.
fn apply_chains(composition: &mut Composition) -> Result<(), String> {
    for scene in &mut composition.scenes {
        for chain in std::mem::take(&mut scene.chains) {
            let mut cursor = 0_u32;
            for id in &chain {
                let enter = scene
                    .elements
                    .iter_mut()
                    .find(|element| &element.id == id)
                    .ok_or_else(|| {
                        format!("scene `{}` chain names unknown element `{id}`", scene.id)
                    })?
                    .enter
                    .as_mut()
                    .ok_or_else(|| format!("chained element `{id}` needs an `enter`"))?;
                enter.delay_frames = enter
                    .delay_frames
                    .checked_add(cursor)
                    .ok_or_else(|| format!("scene `{}` chain delay overflow", scene.id))?;
                cursor = enter
                    .delay_frames
                    .checked_add(enter.duration_frames)
                    .ok_or_else(|| format!("scene `{}` chain delay overflow", scene.id))?;
            }
        }
    }
    Ok(())
}

// Resolve stacks before counter/repeat expansion so timed copies share one layout.
fn apply_stacks(composition: &mut Composition, root: &Path) -> Result<(), String> {
    stack_measure::apply(composition, root)
}

/// Fold each scene's `stagger_frames` into its elements' entrance delays, in document order.
fn apply_stagger(composition: &mut Composition) -> Result<(), String> {
    for scene in &mut composition.scenes {
        let step = std::mem::take(&mut scene.stagger_frames);
        let entrances = scene
            .elements
            .iter_mut()
            .filter_map(|element| element.enter.as_mut());
        for (index, enter) in entrances.enumerate() {
            let offset = u32::try_from(index)
                .ok()
                .and_then(|index| index.checked_mul(step));
            enter.delay_frames = offset
                .and_then(|offset| enter.delay_frames.checked_add(offset))
                .ok_or_else(|| format!("scene `{}` stagger delay overflow", scene.id))?;
        }
    }
    Ok(())
}

/// Exit counterpart of `apply_stagger`/`apply_chains`. An exit always ends with its element's
/// window, so leaving earlier means ending that window earlier; the last element keeps its end.
fn apply_exit_order(composition: &mut Composition) -> Result<(), String> {
    for scene in &mut composition.scenes {
        let duration = scene.duration_frames;
        let leave_early = |element: &mut Element, frames: u32| -> Result<(), String> {
            if frames > 0 {
                element.end_frame = Some(
                    element
                        .end_frame
                        .unwrap_or(duration)
                        .checked_sub(frames)
                        .ok_or_else(|| {
                            format!(
                                "exit order moves element `{}` before its scene start",
                                element.id
                            )
                        })?,
                );
            }
            Ok(())
        };
        let step = std::mem::take(&mut scene.exit_stagger_frames);
        let count = scene
            .elements
            .iter()
            .filter(|element| element.exit.is_some())
            .count();
        for (index, element) in scene
            .elements
            .iter_mut()
            .filter(|element| element.exit.is_some())
            .enumerate()
        {
            let lead = u32::try_from(count - 1 - index)
                .ok()
                .and_then(|rank| rank.checked_mul(step))
                .ok_or_else(|| format!("scene `{}` exit stagger overflow", scene.id))?;
            leave_early(element, lead)?;
        }
        for chain in std::mem::take(&mut scene.exit_chains) {
            let mut lead = 0_u32;
            for id in chain.iter().rev() {
                let element = scene
                    .elements
                    .iter_mut()
                    .find(|element| &element.id == id)
                    .ok_or_else(|| {
                        format!(
                            "scene `{}` exit chain names unknown element `{id}`",
                            scene.id
                        )
                    })?;
                let frames = element
                    .exit
                    .as_ref()
                    .ok_or_else(|| format!("exit-chained element `{id}` needs an `exit`"))?
                    .duration_frames;
                leave_early(element, lead)?;
                lead = lead
                    .checked_add(frames)
                    .ok_or_else(|| format!("scene `{}` exit chain overflow", scene.id))?;
            }
        }
    }
    Ok(())
}

/// Replay an element's window back to back (Remotion `Loop`) by emitting shifted copies.
fn apply_repeats(composition: &mut Composition) -> Result<(), String> {
    for scene in &mut composition.scenes {
        let mut elements = Vec::with_capacity(scene.elements.len());
        for mut element in std::mem::take(&mut scene.elements) {
            let repeat = std::mem::take(&mut element.repeat);
            elements.push(element);
            if repeat == 0 {
                continue;
            }
            let element = &elements[elements.len() - 1];
            let start = element.start_frame.unwrap_or(0);
            let length = element
                .end_frame
                .and_then(|end| end.checked_sub(start))
                .filter(|length| *length > 0)
                .ok_or_else(|| {
                    format!(
                        "repeated element `{}` needs an `end_frame` after its start",
                        element.id
                    )
                })?;
            // ponytail: one layer per play with a fixed cap; the native layer `timeline` loop would lift it.
            if repeat > 255 {
                return Err(format!(
                    "element `{}` repeat must be at most 255",
                    element.id
                ));
            }
            let mut copies = Vec::with_capacity(repeat as usize);
            for play in 1..=repeat {
                let shift = length.checked_mul(play);
                let moved = |frame: u32| {
                    shift
                        .and_then(|shift| frame.checked_add(shift))
                        .ok_or_else(|| format!("element `{}` repeat time overflow", element.id))
                };
                let mut copy = element.clone();
                copy.id = format!("{}-loop-{play}", element.id);
                copy.start_frame = Some(moved(start)?);
                copy.end_frame = Some(moved(start + length)?);
                for animate in &mut copy.animate {
                    animate.start_frame = moved(animate.start_frame)?;
                    animate.end_frame = moved(animate.end_frame)?;
                }
                for point in copy
                    .keyframes
                    .iter_mut()
                    .flat_map(|track| &mut track.points)
                {
                    point.frame = moved(point.frame)?;
                }
                copies.push(copy);
            }
            elements.extend(copies);
        }
        scene.elements = elements;
    }
    Ok(())
}

// Generate the same bounded counter labels for compilation and layout measurement.
fn counter_steps(
    element: &Element,
    count: &Count,
    duration: u32,
) -> Result<Vec<(u32, String)>, String> {
    let id = element.id.clone();
    let window_start = element.start_frame.unwrap_or(0);
    let window_end = element.end_frame.unwrap_or(duration);
    if element.kind != "text" || element.repeat != 0 {
        return Err(format!(
            "element `{id}`: count applies to text elements without `repeat`"
        ));
    }
    if !(count.from.is_finite() && count.to.is_finite())
        || count.decimals > 6
        || count.start_frame >= count.end_frame
        || count.start_frame < window_start
        || count.end_frame >= window_end
    {
        return Err(format!(
            "element `{id}` count needs finite values, at most 6 decimals and start_frame < end_frame inside the element window"
        ));
    }
    let span = count.end_frame - count.start_frame;
    let text_limit = rve_scene::ResourceLimits::default().max_text_bytes;
    let affix_bytes = count
        .prefix
        .len()
        .checked_add(count.suffix.len())
        .ok_or("counter text byte overflow")?;
    if affix_bytes > text_limit {
        return Err(format!(
            "element `{id}` count text exceeds scene byte budget"
        ));
    }
    let power = 10_f64.powi(i32::from(count.decimals));
    // Rounded linear interpolation is monotone, so equal formatted values occupy one interval.
    // Binary-search the next change instead of iterating every frame of a long held value.
    let numeric = |offset: u32| {
        let value = count.from + (count.to - count.from) * f64::from(offset) / f64::from(span);
        let shown = (value * power).round() / power + 0.0;
        format!("{:.*}", usize::from(count.decimals), shown)
    };
    let mut text_bytes = 0_usize;
    let mut steps: Vec<(u32, String)> = Vec::new();
    let mut offset = 0_u32;
    loop {
        let number = numeric(offset);
        if steps.len() == 600 {
            return Err(format!(
                "element `{id}` count shows more than 600 values; shorten it or use fewer decimals"
            ));
        }
        let length = affix_bytes
            .checked_add(number.len())
            .ok_or("counter text byte overflow")?;
        text_bytes = text_bytes
            .checked_add(length)
            .ok_or("counter text byte overflow")?;
        if text_bytes > text_limit {
            return Err(format!(
                "element `{id}` count text exceeds scene byte budget"
            ));
        }
        let mut text = String::with_capacity(length);
        text.push_str(&count.prefix);
        text.push_str(&number);
        text.push_str(&count.suffix);
        steps.push((count.start_frame + offset, text));
        if offset == span || numeric(span) == number {
            break;
        }
        let mut low = offset + 1;
        let mut high = span;
        while low < high {
            let mid = low + (high - low) / 2;
            if numeric(mid) == number {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        offset = low;
    }
    Ok(steps)
}

/// Text content cannot animate natively, so a counter becomes one windowed text layer per shown
/// value: the element keeps its ID for the first value, later ones are `<id>-count-<k>`.
fn apply_counters(composition: &mut Composition) -> Result<(), String> {
    // Bound temporary expansion before cloning keyframes and other per-layer data.
    struct ByteCount(usize);
    impl std::io::Write for ByteCount {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_add(bytes.len())
                .ok_or_else(|| std::io::Error::other("counter size overflow"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut expansion_bytes = 0_usize;
    let expansion_limit = usize::try_from(rve_scene::ResourceLimits::default().max_scene_bytes)
        .unwrap_or(usize::MAX)
        .saturating_mul(4);
    for scene in &mut composition.scenes {
        let mut elements = Vec::with_capacity(scene.elements.len());
        for mut element in std::mem::take(&mut scene.elements) {
            let Some(count) = element.count.take() else {
                elements.push(element);
                continue;
            };
            let id = element.id.clone();
            let steps = counter_steps(&element, &count, scene.duration_frames)?;
            // Count one representative element without copying its potentially large tracks.
            let previous_text = element.text.take();
            let mut base_size = ByteCount(0);
            let measured = serde_json::to_writer(&mut base_size, &element);
            element.text = previous_text;
            measured.map_err(|error| format!("counter expansion size: {error}"))?;
            let base_size = base_size.0.saturating_sub(4); // `null` is replaced by each JSON string.
            for (_, text) in &steps {
                let mut encoded = ByteCount(0);
                serde_json::to_writer(&mut encoded, text)
                    .map_err(|error| format!("counter text size: {error}"))?;
                expansion_bytes = expansion_bytes
                    .checked_add(base_size)
                    .and_then(|size| size.checked_add(encoded.0))
                    .ok_or("counter expansion byte overflow")?;
                if expansion_bytes > expansion_limit {
                    return Err("counter expansion exceeds temporary byte budget".into());
                }
            }
            let last = steps.len() - 1;
            for (index, (frame, text)) in steps.iter().enumerate() {
                let mut step = element.clone();
                step.text = Some(text.clone());
                if index > 0 {
                    step.id = format!("{id}-count-{index}");
                    step.start_frame = Some(*frame);
                    step.enter = None;
                }
                if index < last {
                    step.end_frame = Some(steps[index + 1].0);
                    step.exit = None;
                }
                elements.push(step);
            }
        }
        scene.elements = elements;
    }
    Ok(())
}

/// Replace `theme.durations` / `theme.easings` token names on `enter` and `exit` before typing.
fn resolve_motion_tokens(document: &mut Value) -> Result<(), String> {
    let durations = document["theme"]["durations"].clone();
    let easings = document["theme"]["easings"].clone();
    if let Some((name, _)) = easings
        .as_object()
        .into_iter()
        .flatten()
        .find(|(_, value)| !value.is_string())
    {
        return Err(format!("theme easing `{name}` must be an easing name"));
    }
    for key in ["scenes", "components"] {
        let groups = document
            .get_mut(key)
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten();
        for element in groups
            .filter_map(|group| group.get_mut("elements").and_then(Value::as_array_mut))
            .flatten()
        {
            for key in ["enter", "exit"] {
                let Some(motion) = element.get_mut(key).and_then(Value::as_object_mut) else {
                    continue;
                };
                if let Some(name) = motion.get("duration_frames").and_then(Value::as_str) {
                    let frames = durations
                        .get(name)
                        .filter(|frames| frames.is_u64())
                        .ok_or_else(|| {
                            format!("`{name}` is not a whole-frame entry of theme.durations")
                        })?
                        .clone();
                    motion.insert("duration_frames".into(), frames);
                }
                if let Some(easing) = motion
                    .get("easing")
                    .and_then(Value::as_str)
                    .and_then(|name| easings.get(name))
                {
                    motion.insert("easing".into(), easing.clone());
                }
            }
        }
    }
    Ok(())
}

/// Root camera in the native form: identity at depth 0 with the default centre and zoom.
fn camera_json(
    camera: &MotionCamera,
    canvas: (u32, u32),
    duration_frames: u32,
) -> Result<Value, String> {
    let mut animations = Vec::new();
    let mut seen = BTreeSet::new();
    for track in &camera.keyframes {
        if !matches!(track.property.as_str(), "x" | "y" | "zoom" | "roll_degrees")
            || !seen.insert(&track.property)
        {
            return Err(format!(
                "camera track `{}` must be one of x, y, zoom, roll_degrees, once each",
                track.property
            ));
        }
        if track.points.is_empty() {
            return Err(format!(
                "camera track `{}` must not be empty",
                track.property
            ));
        }
        let points = repeated_points(track).map_err(|error| format!("camera: {error}"))?;
        if points.windows(2).any(|pair| pair[0].frame >= pair[1].frame)
            || points[points.len() - 1].frame > duration_frames
        {
            return Err(format!(
                "camera track `{}` frames must strictly increase inside the video",
                track.property
            ));
        }
        let keyframes = points
            .iter()
            .map(|point| {
                Ok(json!({"frame": point.frame, "value": point.value,
            "easing": easing_json(point.easing.as_deref().unwrap_or("linear"))?}))
            })
            .collect::<Result<Vec<_>, String>>()?;
        animations.push(json!({"property": track.property, "keyframes": keyframes}));
    }
    Ok(json!({
        "position": [camera.x.unwrap_or(f64::from(canvas.0) / 2.0), camera.y.unwrap_or(f64::from(canvas.1) / 2.0), -1000.0],
        "projection": {"type": "perspective", "focal_length_px": 1000.0},
        "near": 1.0, "far": 1_000_000.0,
        "zoom": camera.zoom.unwrap_or(1.0), "roll_degrees": camera.roll_degrees,
        "animations": animations
    }))
}

/// Transitions that reveal a scene through a per-layer mask instead of an automatic fade.
fn mask_transition(kind: &str) -> bool {
    kind == "iris" || kind.starts_with("wipe_")
}

/// Mask axis and start offset of a wipe; the mask ends at the origin.
fn wipe_offset(kind: &str, canvas: (u32, u32)) -> Option<(&'static str, f64)> {
    match kind {
        "wipe_left" => Some(("x", -f64::from(canvas.0))),
        "wipe_right" => Some(("x", f64::from(canvas.0))),
        "wipe_up" => Some(("y", -f64::from(canvas.1))),
        "wipe_down" => Some(("y", f64::from(canvas.1))),
        _ => None,
    }
}

/// One canvas-sized rect mask for every layer of a scene. Masks live in output pixels, so the
/// incoming scene slides its mask on while the outgoing one slides the complementary mask off.
/// `incoming` is (kind, scene start, frames); `outgoing` is (next kind, scene end, frames).
fn wipe_mask(
    canvas: (u32, u32),
    incoming: (&str, u32, u32),
    outgoing: (&str, u32, u32),
) -> Result<Option<Value>, String> {
    let masked = |side: (&str, u32, u32)| side.2 > 0 && mask_transition(side.0);
    if (masked(incoming) && incoming.0 == "iris") || (masked(outgoing) && outgoing.0 == "iris") {
        // ponytail: a layer has one mask, so a scene cannot be irised on one side and masked on
        // the other; rendering each scene into its own nested composition would lift this.
        if masked(incoming) && masked(outgoing) {
            return Err("an iris transition cannot share a scene with another iris or wipe on its other boundary".into());
        }
        // The incoming scene grows a circle from the centre; the outgoing one gets its inverse.
        let (start, end, invert) = if masked(incoming) {
            (
                incoming.1,
                incoming
                    .1
                    .checked_add(incoming.2)
                    .ok_or("iris time overflow")?,
                false,
            )
        } else {
            (
                outgoing
                    .1
                    .checked_sub(outgoing.2)
                    .ok_or("iris time underflow")?,
                outgoing.1,
                true,
            )
        };
        let (width, height) = (f64::from(canvas.0), f64::from(canvas.1));
        let animations: Vec<Value> = ["scale_x", "scale_y"]
            .into_iter()
            .map(|property| {
                json!({"property": property, "keyframes": [
                    {"frame": start, "value": 0.0, "easing": {"type": "linear"}},
                    {"frame": end, "value": 1.0, "easing": {"type": "linear"}}
                ]})
            })
            .collect();
        return Ok(Some(json!({
            // Half the diagonal reaches every corner at scale 1.
            "content": {"type": "circle", "radius": width.hypot(height) / 2.0},
            "transform": {"x": width / 2.0, "y": height / 2.0, "scale_x": 1.0, "scale_y": 1.0, "rotation_degrees": 0.0, "opacity": 1.0},
            "animations": animations,
            "invert": invert
        })));
    }
    let mut tracks: BTreeMap<&str, Vec<(u32, f64)>> = BTreeMap::new();
    if let Some((axis, origin)) = wipe_offset(incoming.0, canvas).filter(|_| incoming.2 > 0) {
        let end = incoming
            .1
            .checked_add(incoming.2)
            .ok_or("wipe time overflow")?;
        tracks
            .entry(axis)
            .or_default()
            .extend([(incoming.1, origin), (end, 0.0)]);
    }
    if let Some((axis, origin)) = wipe_offset(outgoing.0, canvas).filter(|_| outgoing.2 > 0) {
        let start = outgoing
            .1
            .checked_sub(outgoing.2)
            .ok_or("wipe time underflow")?;
        tracks
            .entry(axis)
            .or_default()
            .extend([(start, 0.0), (outgoing.1, -origin)]);
    }
    if tracks.is_empty() {
        return Ok(None);
    }
    let mut animations = Vec::new();
    for (axis, mut keys) in tracks {
        // Back-to-back wipes share the resting key.
        keys.dedup();
        if keys.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
            return Err("incoming and outgoing wipe transitions overlap".into());
        }
        let keyframes: Vec<Value> = keys.into_iter()
            .map(|(frame, value)| json!({"frame": frame, "value": value, "easing": {"type": "linear"}})).collect();
        animations.push(json!({"property": axis, "keyframes": keyframes}));
    }
    Ok(Some(json!({
        "content": {"type": "rect", "width": canvas.0, "height": canvas.1, "radius": 0.0},
        "animations": animations
    })))
}

#[derive(Debug, Clone)]
pub struct TransitionSpec {
    pub kind: String,
    pub frames: Option<u32>,
    /// Shader transition ease is consumed by the timeline compiler only.
    pub ease: Option<String>,
    /// Optional shader accent; the shader timeline derives its bright/dark shades.
    pub accent: Option<String>,
}

impl<'de> Deserialize<'de> for TransitionSpec {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            // Missing is allowed; an explicit null still fails String deserialization.
            #[serde(default, deserialize_with = "present_transition_kind")]
            kind: Option<String>,
            frames: Option<u32>,
            ease: Option<String>,
            accent: Option<String>,
            #[serde(flatten)]
            extra: std::collections::BTreeMap<String, serde::de::IgnoredAny>,
        }
        let raw = Raw::deserialize(deserializer)?;
        // Previously a missing kind always failed: do not silently accept typos
        // while keeping old explicit-kind recipes with extra fields compatible.
        if raw.kind.is_none() && !raw.extra.is_empty() {
            return Err(serde::de::Error::custom(
                "unknown field in transition without kind",
            ));
        }
        Ok(Self {
            kind: raw.kind.unwrap_or_else(|| "crossfade".into()),
            frames: raw.frames,
            ease: raw.ease,
            accent: raw.accent,
        })
    }
}

fn present_transition_kind<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Deserialize)]
pub struct Caption {
    pub text: String,
    pub start_frame: u32,
    pub end_frame: u32,
    pub color: Option<ColorSpec>,
    /// Optional word-level windows. When nonempty, each word is emitted as its
    /// own timed caption layer; no inferred timing or forced alignment is done.
    #[serde(default)]
    pub words: Vec<WordCue>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WordCue {
    pub text: String,
    pub start_frame: u32,
    pub end_frame: u32,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct Element {
    pub id: String,
    pub kind: String,
    pub x: f32,
    pub y: f32,
    /// Precise computed layout coordinate; skipped in the authored wire format.
    #[doc(hidden)]
    #[serde(skip)]
    pub layout_position: Option<[f64; 2]>,
    /// CLI-only half-open visibility window, measured in scene-local frames.
    pub start_frame: Option<u32>,
    pub end_frame: Option<u32>,
    #[serde(default = "one")]
    pub opacity: f32,
    pub color: Option<ColorSpec>,
    /// CLI-only layer-local paint multiplied with the layer tint.
    pub gradient: Option<MotionGradient>,
    /// CLI-only native vector geometry using the existing scene contract.
    pub shape: Option<rve_scene::VectorShape>,
    /// CLI-only native procedural brush stroke using the existing scene contract.
    pub brush: Option<rve_scene::BrushStroke>,
    /// CLI-only held line-boil modifier for vector and brush elements.
    pub line_boil: Option<rve_scene::LineBoil>,
    pub text: Option<String>,
    pub size: Option<f32>,
    pub max_width: Option<f32>,
    /// CLI-only named font key from `fonts` (for example `bold`, `mono`) for text elements.
    pub font: Option<String>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub radius: Option<f32>,
    /// Declared asset ID for image and SVG elements.
    pub asset: Option<String>,
    /// Clip trim and timebase; only applicable to video_clip elements.
    pub clip: Option<MotionClip>,
    /// Name of a reusable visual composition for component elements.
    pub component: Option<String>,
    /// Start this component instance at a child-local frame.
    pub playback_start_frame: Option<u64>,
    /// Resolved by the CLI before typed compilation; never accepted by the agent API.
    pub params: Option<Value>,
    /// Optional CLI-only image placement behavior inside the authored box.
    pub fit: Option<ImageFit>,
    pub enter: Option<Enter>,
    pub exit: Option<Exit>,
    #[serde(default)]
    pub animate: Vec<Animate>,
    /// CLI-only scene-local tracks with any number of ordered keyframes.
    #[serde(default)]
    pub keyframes: Vec<MotionTrack>,
    /// CLI-only: `center` pivots scale and rotation around the local content center.
    pub pivot: Option<String>,
    /// CLI-only per-cluster text reveal shorthand; compiles to native `text_motion`.
    pub reveal: Option<TextReveal>,
    /// CLI-only native shaped-cluster text motion, passed to the layer unchanged.
    pub text_motion: Option<rve_scene::TextMotion>,
    /// CLI-only ordered native effect chain (blur, glow, drop shadow, ...), passed to the layer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<rve_scene::Effect>,
    /// CLI-only: attach this element to a bone of its owner's rig, passed to the layer.
    pub rig_attachment: Option<rve_scene::RigAttachment>,
    /// CLI-only: replace the rig playback of this component instance, passed to the layer.
    pub rig_playback: Option<rve_scene::RigPlayback>,
    /// Drive a transform from the WAV RMS envelope. Only scale tracks are
    /// supported so captions/opacity fades never conflict with audio motion.
    pub reactive: Option<Reactive>,
    /// CLI-only: extra back-to-back plays of this element's `start_frame..end_frame` window.
    #[serde(default)]
    pub repeat: u32,
    /// CLI-only camera depth (+z is away); needs the composition `camera`.
    pub depth: Option<f64>,
    /// CLI-only: pin this root element to viewport space so `camera` / `camera_drift` does not move or scale it.
    #[serde(default)]
    pub screen_space: bool,
    /// CLI-only number counter for text elements, compiled to one windowed layer per shown value.
    pub count: Option<Count>,
    /// CLI-only native Scene35 `scene3d` / `scene3d_textured` content (or lowered from `model_3d`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene3d: Option<Value>,
}

impl Element {
    // Authored f32 coordinates keep their historical behavior until layout resolves them.
    fn position(&self) -> [f64; 2] {
        self.layout_position
            .unwrap_or([f64::from(self.x), f64::from(self.y)])
    }
}

/// Reveal a text element one shaped cluster at a time.
#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct TextReveal {
    /// `typewriter` switches each cluster on; `fade` fades it in over `duration_frames`.
    pub kind: String,
    /// Layer-local frame at which the first cluster starts.
    #[serde(default)]
    pub start_frame: u64,
    #[serde(default = "one_frame")]
    pub stagger_frames: u64,
    #[serde(default = "default_reveal_frames")]
    pub duration_frames: u64,
}

fn one_frame() -> u64 {
    1
}

fn default_reveal_frames() -> u64 {
    6
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct Reactive {
    pub property: String,
    #[serde(default = "default_reactive_amount")]
    pub amount: f64,
}

fn default_reactive_amount() -> f64 {
    0.2
}

fn one() -> f32 {
    1.0
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct Enter {
    pub kind: String,
    #[serde(default)]
    pub delay_frames: u32,
    #[serde(default = "default_motion_frames")]
    pub duration_frames: u32,
    pub distance: Option<f32>,
    pub easing: Option<String>,
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct Exit {
    pub kind: String,
    #[serde(default = "default_motion_frames")]
    pub duration_frames: u32,
    pub distance: Option<f32>,
    pub easing: Option<String>,
}

fn default_motion_frames() -> u32 {
    12
}

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct Animate {
    pub property: String,
    pub from: f64,
    pub to: f64,
    #[serde(default)]
    pub start_frame: u32,
    pub end_frame: u32,
    pub easing: Option<String>,
}

/// One explicitly authored scalar animation track.
#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct MotionTrack {
    pub property: String,
    pub points: Vec<MotionPoint>,
    /// Extra plays of the authored points after the first one.
    #[serde(default)]
    pub repeat: u32,
    /// Alternate direction on each repeat instead of restarting.
    #[serde(default)]
    pub yoyo: bool,
}

const MAX_REPEATED_KEYS: usize = 4096;

/// Unroll `repeat`/`yoyo` into plain keyframes; the scene format has no loop primitive.
fn repeated_points(track: &MotionTrack) -> Result<Vec<MotionPoint>, String> {
    let points = &track.points;
    if track.repeat == 0 {
        return Ok(points.clone());
    }
    let (first, last) = (points[0].frame, points[points.len() - 1].frame);
    if last <= first {
        return Err("a repeated keyframe track needs at least two increasing points".into());
    }
    // ponytail: unrolled keys with a fixed cap; a scene-level loop primitive would lift it.
    if (track.repeat as usize + 1).saturating_mul(points.len()) > MAX_REPEATED_KEYS {
        return Err(format!(
            "a repeated keyframe track expands to more than {MAX_REPEATED_KEYS} keyframes"
        ));
    }
    let period = last - first;
    let mut out = points.clone();
    let mut origin = last;
    for cycle in 1..=track.repeat {
        if track.yoyo && cycle % 2 == 1 {
            // Walk back through the points; each segment keeps the easing it had going forward.
            for index in (0..points.len() - 1).rev() {
                out.push(MotionPoint {
                    frame: origin
                        .checked_add(last - points[index].frame)
                        .ok_or("repeat time overflow")?,
                    value: points[index].value,
                    easing: index.checked_sub(1).and_then(|i| points[i].easing.clone()),
                });
            }
            // The first reversed segment starts at the previous end key.
            let turn = out.len() - points.len();
            out[turn].easing = points[points.len() - 2].easing.clone();
            origin = origin.checked_add(period).ok_or("repeat time overflow")?;
        } else if track.yoyo {
            for point in &points[1..] {
                out.push(MotionPoint {
                    frame: origin
                        .checked_add(point.frame - first)
                        .ok_or("repeat time overflow")?,
                    ..point.clone()
                });
            }
            let turn = out.len() - points.len();
            out[turn].easing = points[0].easing.clone();
            origin = origin.checked_add(period).ok_or("repeat time overflow")?;
        } else {
            // A restart holds the end value for one frame, then snaps back to the first point.
            let end = out.len() - 1;
            out[end].easing = Some("step".into());
            origin = origin.checked_add(1).ok_or("repeat time overflow")?;
            for point in points {
                out.push(MotionPoint {
                    frame: origin
                        .checked_add(point.frame - first)
                        .ok_or("repeat time overflow")?,
                    ..point.clone()
                });
            }
            origin = origin.checked_add(period).ok_or("repeat time overflow")?;
        }
    }
    Ok(out)
}

/// The easing applies from this point to the next point.
#[derive(Debug, Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct MotionPoint {
    pub frame: u32,
    pub value: f64,
    pub easing: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Summary {
    pub format_version: u32,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub duration_frames: u32,
    pub scene_count: usize,
    pub layer_count: usize,
    pub keyframe_count: usize,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Diagnostic {
    pub severity: String,
    pub code: String,
    pub message: String,
}

/// Compile a compact composition using the current directory as the asset base.
pub fn compile(composition: &Composition) -> Result<(Value, Summary), String> {
    compile_with_base(composition, Path::new("."))
}

/// Compile a compact composition using the current scene contract.
pub fn compile_with_base(
    composition: &Composition,
    base_dir: &Path,
) -> Result<(Value, Summary), String> {
    // Typed authoring retains its existing admitted feature set.
    let (mut document, summary) = compile_frozen_agent_with_base(composition, base_dir)?;
    document["schema_version"] = json!(SCENE_VERSION);
    // Validate the actual current-version document returned to native callers.
    validate_cli_scene(&document)?;
    Ok((document, summary))
}

/// Compile the frozen agent feature subset using its historical scene contract.
pub fn compile_frozen_agent_with_base(
    composition: &Composition,
    base_dir: &Path,
) -> Result<(Value, Summary), String> {
    // Keep newly supported HSL tokens out of the frozen agent authoring contract.
    let hsl_token = |color: &ColorSpec| matches!(color, ColorSpec::Token(value) if value.starts_with("hsl(") || value.starts_with("hsla("));
    if hsl_token(&composition.background)
        || hsl_token(&composition.theme.text)
        || hsl_token(&composition.theme.accent)
        || hsl_token(&composition.theme.muted)
        || composition
            .scenes
            .iter()
            .flat_map(|scene| &scene.elements)
            .any(|element| element.color.as_ref().is_some_and(hsl_token))
    {
        return Err("HSL colors are supported only by the motion CLI".into());
    }
    // CSS easing aliases are CLI-only while the agent authoring contract is frozen.
    let css_easing = |value: Option<&str>| {
        matches!(
            value,
            Some(
                "ease"
                    | "ease-in"
                    | "ease-out"
                    | "ease-in-out"
                    | "bounce_out"
                    | "easy_ease"
                    | "easy_ease_in"
                    | "easy_ease_out"
            )
        ) || value.is_some_and(|value| value.starts_with("temporal-bezier("))
    };
    if composition
        .scenes
        .iter()
        .flat_map(|scene| &scene.elements)
        .any(|element| {
            css_easing(
                element
                    .enter
                    .as_ref()
                    .and_then(|motion| motion.easing.as_deref()),
            ) || css_easing(
                element
                    .exit
                    .as_ref()
                    .and_then(|motion| motion.easing.as_deref()),
            ) || element
                .animate
                .iter()
                .any(|motion| css_easing(motion.easing.as_deref()))
                || element
                    .keyframes
                    .iter()
                    .flat_map(|track| &track.points)
                    .any(|point| css_easing(point.easing.as_deref()))
        })
    {
        return Err("additional easing names are supported only by the motion CLI".into());
    }
    // The existing agent interface remains frozen; these additions are CLI-only.
    if composition.audio_timeline.is_some()
        || composition.linked_audio_tracks.is_some()
        || !composition.fonts.is_empty()
        || !composition.assets.is_empty()
        || !composition.components.is_empty()
        || composition.component_files.is_some()
        || composition.camera.is_some()
        || composition.rig.is_some()
        || composition.scenes.iter().any(|scene| {
            scene.stagger_frames != 0
                || !scene.stacks.is_empty()
                || scene.flow.is_some()
                || !scene.chains.is_empty()
                || scene.exit_stagger_frames != 0
                || !scene.exit_chains.is_empty()
                || mask_transition(transition_kind(scene))
        })
        || composition
            .scenes
            .iter()
            .flat_map(|scene| &scene.elements)
            .any(|element| {
                element.asset.is_some()
                    || element.enter.as_ref().is_some_and(|motion| {
                        matches!(motion.kind.as_str(), "rotate_in" | "rotate_out")
                    })
                    || element.exit.as_ref().is_some_and(|motion| {
                        matches!(motion.kind.as_str(), "rotate_in" | "rotate_out")
                    })
                    || element.fit.is_some()
                    || !element.keyframes.is_empty()
                    || element.start_frame.is_some()
                    || element.end_frame.is_some()
                    || element.gradient.is_some()
                    || !element.effects.is_empty()
                    || element.reveal.is_some()
                    || element.pivot.is_some()
                    || element.repeat != 0
                    || element.depth.is_some()
                    || element.screen_space
                    || element.count.is_some()
                    || element.text_motion.is_some()
                    || element.rig_attachment.is_some()
                    || element.rig_playback.is_some()
                    || element.shape.is_some()
                    || element.brush.is_some()
                    || element.line_boil.is_some()
                    || element.font.is_some()
                    || element.clip.is_some()
                    || element.component.is_some()
                    || element.playback_start_frame.is_some()
                    || element.params.is_some()
                    || matches!(
                        element.kind.as_str(),
                        "image" | "svg" | "vector" | "brush" | "video_clip" | "component"
                    )
            })
    {
        return Err("visual assets, components, vectors, gradients, audio timelines, timing windows and multi-keyframe tracks are supported only by the motion CLI".into());
    }
    // Keep the frozen agent compiler on the Scene18 contract.
    let (mut document, summary) = compile_cli_with_base(composition, base_dir)?;
    document["schema_version"] = json!(FROZEN_AGENT_SCENE_VERSION);
    Ok((document, summary))
}

fn compile_cli_with_base(
    composition: &Composition,
    base_dir: &Path,
) -> Result<(Value, Summary), String> {
    compile_cli_with_roots(composition, base_dir, base_dir)
}

fn compile_cli_with_roots(
    composition: &Composition,
    base_dir: &Path,
    asset_root: &Path,
) -> Result<(Value, Summary), String> {
    compile_cli_with_roots_and_rms(composition, base_dir, asset_root, None, None)
}

/// Compile captured Motion JSON with CLI authoring features and no output file.
///
/// `base` resolves project-relative component and media inputs. Variable
/// defaults are used; the frozen agent/MCP compiler is unchanged. Callers
/// remain responsible for capturing inputs before publishing a project.
pub fn compile_cli_document(bytes: &[u8], base: &Path) -> Result<(Value, Summary), String> {
    compile_cli_document_with_variables(bytes, base, &serde_json::Map::new())
}

/// Validate Motion variable declarations and overrides without compiling the scene.
pub fn validate_variable_values(
    document: &Value,
    overrides: &serde_json::Map<String, Value>,
) -> Result<(), String> {
    // Resolve on an isolated copy so compiler binding rules, including image fit, stay authoritative.
    variables::resolve_with_values(document.clone(), overrides).map(|_| ())
}

/// Compile captured Motion JSON using the same variable types and defaults as the CLI.
pub fn compile_cli_document_with_variables(
    bytes: &[u8],
    base: &Path,
    overrides: &serde_json::Map<String, Value>,
) -> Result<(Value, Summary), String> {
    // The editor supplies captured source bytes, so the compiler never reopens the document.
    if bytes.len() > MAX_MOTION_INPUT_BYTES {
        return Err("motion composition exceeds the 8 MiB input limit".into());
    }
    let document = serde_json::from_slice(bytes)
        .map_err(|error| format!("invalid motion composition: {error}"))?;
    compile_cli_value_with_variables(document, base, base, overrides)
}

// Registry, file CLI and native Studio share the complete authoring path without changing MCP.
fn compile_cli_value_with_variables(
    document: Value,
    base: &Path,
    asset_root: &Path,
    overrides: &serde_json::Map<String, Value>,
) -> Result<(Value, Summary), String> {
    let mut analysis = default_analysis_budget();
    compile_cli_value_with_analysis(document, base, asset_root, overrides, &mut analysis)
}

fn default_analysis_budget() -> analysis_budget::AnalysisBudget {
    let limits = rve_scene::ResourceLimits::default();
    analysis_budget::AnalysisBudget::new(
        analysis_budget::DEFAULT_ANALYSIS_BYTES.min(limits.max_audio_asset_bytes),
        limits.max_keyframes as u64,
    )
}

fn compile_cli_value_with_analysis(
    document: Value,
    base: &Path,
    asset_root: &Path,
    overrides: &serde_json::Map<String, Value>,
    analysis: &mut analysis_budget::AnalysisBudget,
) -> Result<(Value, Summary), String> {
    let input = preprocess_cli_document(document, base, asset_root, overrides, None)?;
    compile_prepared_cli_with_analysis(&input, base, asset_root, analysis)
}

struct CliInput {
    composition: Composition,
    signals: Option<signals::SignalGraph>,
    variables: serde_json::Map<String, Value>,
    component_contexts: signals::ComponentContexts,
    pre_diagnostics: Vec<Diagnostic>,
}

// Refuse serialized expansion before allocating past the admitted document budget.
pub(crate) fn bounded_json_bytes(
    value: &Value,
    pretty: bool,
    limit: usize,
) -> Result<Vec<u8>, String> {
    struct Output {
        bytes: Vec<u8>,
        limit: usize,
    }
    impl std::io::Write for Output {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "JSON document byte limit exceeded",
                ));
            }
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut output = Output {
        bytes: Vec::new(),
        limit,
    };
    if pretty {
        serde_json::to_writer_pretty(&mut output, value)
    } else {
        serde_json::to_writer(&mut output, value)
    }
    .map_err(|error| format!("JSON serialization: {error}"))?;
    Ok(output.bytes)
}

fn validate_cli_scene(document: &Value) -> Result<rve_scene::Scene, String> {
    let bytes = bounded_json_bytes(document, false, 16 * 1024 * 1024)?;
    let scene =
        rve_scene::parse_scene_bytes(&bytes).map_err(|error| format!("compiled scene: {error}"))?;
    scene
        .validate()
        .map_err(|errors| format!("compiled scene validation: {errors:?}"))?;
    Ok(scene)
}

fn apply_cli_signals(
    document: &mut Value,
    summary: &mut Summary,
    input: &CliInput,
) -> Result<(), String> {
    let Some(graph) = &input.signals else {
        return Ok(());
    };
    let report =
        signals::apply_with_contexts(document, graph, &input.variables, &input.component_contexts)?;
    let scene = validate_cli_scene(document)?;
    // Count the resulting tracks instead of reporting the pre-signal compiler's stale total.
    summary.keyframe_count = scene
        .layers
        .iter()
        .chain(
            scene
                .compositions
                .iter()
                .flat_map(|comp| comp.layers.iter()),
        )
        .flat_map(|layer| &layer.animations)
        .map(|track| track.keyframes.len())
        .sum();
    summary.diagnostics.push(Diagnostic { severity: "info".into(), code: "signals_compiled".into(),
        message: format!("{} reactive bindings emitted {} keys; sampled nonlinear motion retains frame-start values, not exact subframe curves", report.bindings, report.emitted_keyframes) });
    Ok(())
}

fn compile_prepared_cli(
    input: &CliInput,
    base: &Path,
    asset_root: &Path,
) -> Result<(Value, Summary), String> {
    compile_prepared_cli_with_analysis(input, base, asset_root, &mut default_analysis_budget())
}

fn compile_prepared_cli_with_analysis(
    input: &CliInput,
    base: &Path,
    asset_root: &Path,
    analysis: &mut analysis_budget::AnalysisBudget,
) -> Result<(Value, Summary), String> {
    validate_header(&input.composition)?;
    let starts = scene_starts(&input.composition)?;
    let duration = starts.last().ok_or("no scenes")?.1;
    check_reactive_work(&input.composition, duration)?;
    let rms = if input
        .composition
        .scenes
        .iter()
        .flat_map(|scene| &scene.elements)
        .any(|element| element.reactive.is_some())
    {
        let audio = input
            .composition
            .audio
            .as_ref()
            .ok_or("audio-reactive elements require `audio.path`")?;
        Some(analysis.window(base, &audio.path, input.composition.fps, 0, duration)?)
    } else {
        None
    };
    let (mut document, mut summary) = compile_cli_with_roots_and_rms(
        &input.composition,
        base,
        asset_root,
        rms.as_ref().map(|values| values.as_slice()),
        None,
    )?;
    summary
        .diagnostics
        .extend(input.pre_diagnostics.iter().cloned());
    apply_cli_signals(&mut document, &mut summary, input)?;
    // All CLI outputs are admitted, including simple scenes that need no special compiler branch.
    validate_cli_scene(&document)?;
    Ok((document, summary))
}

fn check_reactive_work(composition: &Composition, duration: u32) -> Result<(), String> {
    let limit = rve_scene::ResourceLimits::default().max_keyframes;
    let mut keys = 0_usize;
    let mut reactive = false;
    for scene in &composition.scenes {
        for element in &scene.elements {
            if element.reactive.is_some() {
                reactive = true;
                keys = keys
                    .checked_add(scene.duration_frames as usize)
                    .ok_or("reactive keyframe count overflow")?;
            }
            for track in &element.keyframes {
                keys = keys
                    .checked_add(track.points.len())
                    .ok_or("reactive keyframe count overflow")?;
            }
        }
    }
    // Bound the envelope and generated tracks before opening or scanning analysis input.
    if reactive && ((duration as usize) > limit || keys > limit) {
        return Err("reactive analysis or generated keyframes exceed scene resource limit".into());
    }
    Ok(())
}

fn compile_cli_with_roots_and_rms(
    composition: &Composition,
    base_dir: &Path,
    asset_root: &Path,
    supplied_rms: Option<&[f64]>,
    component_rms: Option<&BTreeMap<String, Vec<f64>>>,
) -> Result<(Value, Summary), String> {
    if composition.component_files.is_some() {
        return Err("component files must be resolved by the motion CLI".into());
    }
    if composition.scenes.iter().any(|scene| scene.flow.is_some()) {
        return Err("flow must be resolved by the motion CLI document compiler".into());
    }
    validate_header(composition)?;
    let mut authored_points = 0_usize;
    for element in composition
        .scenes
        .iter()
        .flat_map(|scene| &scene.elements)
        .chain(
            composition
                .components
                .iter()
                .flat_map(|component| &component.elements),
        )
    {
        for track in &element.keyframes {
            // Count all new points before constructing any scene output.
            authored_points = authored_points
                .checked_add(track.points.len())
                .ok_or("keyframe count overflow")?;
            if authored_points > rve_scene::ResourceLimits::default().max_keyframes {
                return Err("authored keyframes exceed scene resource limit".into());
            }
        }
    }
    let starts = scene_starts(composition)?;
    let duration_frames = starts.last().map(|(_, end)| *end).ok_or("no scenes")?;
    check_reactive_work(composition, duration_frames)?;
    let audio_reactive = composition
        .scenes
        .iter()
        .flat_map(|scene| &scene.elements)
        .any(|element| element.reactive.is_some());
    let loaded_rms = if audio_reactive && supplied_rms.is_none() {
        let audio = composition
            .audio
            .as_ref()
            .ok_or("audio-reactive elements require `audio.path`")?;
        Some(load_wav_rms(
            base_dir,
            &audio.path,
            composition.fps,
            duration_frames,
        )?)
    } else {
        None
    };
    let rms = supplied_rms.or(loaded_rms.as_deref());
    let mut used_ids = BTreeSet::new();
    let mut layers = Vec::new();
    let mut screen_space_flags = Vec::new();
    let mut fit_compiler = fit::FitCompiler::new(asset_root);
    let mut pivot_compiler = PivotCompiler::new(composition, asset_root);
    let mut playback_compiler = playback::PlaybackCompiler::new();
    let mut clip_clock_compiler = clip_clock::ClipClockCompiler::new();
    let mut fitted_compositions = Vec::new();
    let mut keyframe_count = 0_usize;

    for component in &composition.components {
        let mut component_ids = BTreeSet::new();
        let mut component_layers = Vec::new();
        for element in &component.elements {
            if !component_ids.insert(&element.id) {
                return Err(format!(
                    "duplicate element id `{}` in component `{}`",
                    element.id, component.id
                ));
            }
            if element.reactive.is_some() && component_rms.is_none() {
                return Err(format!(
                    "component `{}` does not support reactive tracks",
                    component.id
                ));
            }
            if element.screen_space {
                return Err(format!(
                    "element `{}` in component `{}`: `screen_space` is only valid on root scene elements",
                    element.id, component.id
                ));
            }
            let (mut layer, count) = compile_element(
                composition,
                element,
                &mut pivot_compiler,
                0,
                component.duration_frames,
                0,
                0,
                "fade",
                "fade",
                component_rms
                    .and_then(|map| map.get(&component.id))
                    .map(Vec::as_slice),
            )?;
            if let Some(child) =
                playback_compiler.apply(element, &composition.components, &mut layer)?
            {
                fitted_compositions.push(child);
            }
            clip_clock_compiler.apply(element, &mut layer)?;
            if let Some(child) = fit_compiler.apply(
                element,
                &composition.assets,
                &mut layer,
                component.duration_frames,
            )? {
                fitted_compositions.push(child);
            }
            keyframe_count = keyframe_count
                .checked_add(count)
                .ok_or("keyframe count overflow")?;
            component_layers.push(layer);
        }
        // Definitions are scoped; each instance receives its own local playback clock.
        let mut definition = json!({"id":format!("motion-component-{}",component.id),
            "width":component.width,"height":component.height,"duration_frames":component.duration_frames,
            "background":[0,0,0,0],"layers":component_layers});
        if let Some(rig) = &component.rig {
            definition["rig"] = json!(rig);
        }
        fitted_compositions.push(definition);
    }

    for (index, scene) in composition.scenes.iter().enumerate() {
        let (start, end) = starts[index];
        let outgoing_frames = composition
            .scenes
            .get(index + 1)
            .map(transition_frames)
            .unwrap_or(0);
        let incoming_delay = incoming_transition_delay(transition_frames(scene));
        let outgoing_kind = composition
            .scenes
            .get(index + 1)
            .map(transition_kind)
            .unwrap_or("fade");
        let mask = wipe_mask(
            (composition.width, composition.height),
            (transition_kind(scene), start, transition_frames(scene)),
            (outgoing_kind, end, outgoing_frames),
        )
        .map_err(|error| format!("scene `{}`: {error}", scene.id))?;
        let first_layer = layers.len();
        for element in &scene.elements {
            if !used_ids.insert(element.id.clone()) {
                return Err(format!("duplicate element id `{}`", element.id));
            }
            let (mut layer, frames) = compile_element(
                composition,
                element,
                &mut pivot_compiler,
                start,
                end,
                incoming_delay,
                outgoing_frames,
                transition_kind(scene),
                outgoing_kind,
                rms,
            )?;
            if let Some(child) =
                playback_compiler.apply(element, &composition.components, &mut layer)?
            {
                fitted_compositions.push(child);
            }
            clip_clock_compiler.apply(element, &mut layer)?;
            if let Some(child) =
                fit_compiler.apply(element, &composition.assets, &mut layer, end - start)?
            {
                fitted_compositions.push(child);
            }
            if element.screen_space && element.depth.is_some() {
                return Err(format!(
                    "element `{}` cannot combine `screen_space` with camera `depth`",
                    element.id
                ));
            }
            keyframe_count += frames;
            layers.push(layer);
            screen_space_flags.push(element.screen_space);
        }
        for (caption_index, caption) in scene.captions.iter().enumerate() {
            let id = format!("{}-caption-{caption_index}", scene.id);
            if !used_ids.insert(id.clone()) {
                return Err(format!("duplicate element id `{id}`"));
            }
            let caption_layers =
                compile_caption_layers(composition, scene, caption, &id, start, end)?;
            screen_space_flags.resize(screen_space_flags.len() + caption_layers.len(), false);
            layers.extend(caption_layers);
        }
        if let Some(mask) = mask {
            for layer in &mut layers[first_layer..] {
                keyframe_count += mask["animations"].as_array().map_or(0, |tracks| {
                    tracks
                        .iter()
                        .filter_map(|track| track["keyframes"].as_array())
                        .map(Vec::len)
                        .sum()
                });
                layer["mask"] = mask.clone();
            }
        }
    }
    if layers.is_empty() {
        return Err("composition has no elements or captions".into());
    }
    let linked_audio = audio_links::resolve(composition, &layers, duration_frames, &starts)?;
    let output_audio = linked_audio
        .as_ref()
        .or(composition.audio_timeline.as_ref());
    let background = resolve_color(&composition.background, &composition.theme, "background")?;
    let diagnostics = lint(composition, &starts, &background);
    let has_clips = composition
        .assets
        .iter()
        .any(|asset| asset.kind == VisualAssetKind::Clip)
        || composition
            .scenes
            .iter()
            .flat_map(|scene| &scene.elements)
            .chain(
                composition
                    .components
                    .iter()
                    .flat_map(|component| &component.elements),
            )
            .any(|element| element.kind == "video_clip" || element.clip.is_some());
    let mut root_camera_value: Option<Value> = None;
    let mut root_rig_value: Option<Value> = composition.rig.as_ref().map(|rig| json!(rig));
    if let Some(camera) = &composition.camera {
        let cam_val = camera_json(
            camera,
            (composition.width, composition.height),
            duration_frames,
        )?;
        if screen_space_flags.iter().any(|&is_ss| is_ss) {
            let mut world_layers = Vec::with_capacity(layers.len());
            let mut hud_layers = Vec::new();
            for (layer, is_ss) in layers.into_iter().zip(screen_space_flags) {
                if is_ss {
                    if root_rig_value.is_some() && layer.get("rig_attachment").is_some() {
                        return Err(
                            "screen_space element cannot attach to the root rig while a root camera is active"
                                .into(),
                        );
                    }
                    hud_layers.push(layer);
                } else {
                    world_layers.push(layer);
                }
            }
            if !world_layers.is_empty() {
                let mut world_comp = json!({
                    "id": "motion-camera-world",
                    "width": composition.width,
                    "height": composition.height,
                    "duration_frames": duration_frames,
                    "background": [0.0, 0.0, 0.0, 0.0],
                    "camera": cam_val,
                    "layers": world_layers
                });
                if let Some(rig_val) = root_rig_value.take() {
                    world_comp["rig"] = rig_val;
                }
                fitted_compositions.push(world_comp);
                let world_instance = json!({
                    "id": "motion-camera-world-instance",
                    "content": {
                        "type": "composition",
                        "composition": "motion-camera-world"
                    },
                    "color": [1.0, 1.0, 1.0, 1.0],
                    "transform": {
                        "x": 0.0,
                        "y": 0.0,
                        "scale_x": 1.0,
                        "scale_y": 1.0,
                        "rotation_degrees": 0.0,
                        "opacity": 1.0
                    },
                    "animations": [],
                    "start_frame": 0,
                    "end_frame": duration_frames
                });
                let mut root_layers = Vec::with_capacity(1 + hud_layers.len());
                root_layers.push(world_instance);
                root_layers.extend(hud_layers);
                layers = root_layers;
            } else {
                layers = hud_layers;
            }
        } else {
            root_camera_value = Some(cam_val);
        }
    }
    let mut document = json!({
        // CLI-authored scenes always use the current engine contract.
        "schema_version": SCENE_VERSION,
        "name": composition.name,
        "width": composition.width,
        "height": composition.height,
        "fps": {
            "numerator": composition.fps.numerator,
            "denominator": composition.fps.denominator
        },
        "duration_frames": duration_frames,
        "background": background,
        "fonts": scene_fonts_json(composition),
        "layers": layers
    });
    if let Some(cam_val) = root_camera_value {
        document["camera"] = cam_val;
    }
    if let Some(rig_val) = root_rig_value {
        // Scene validation owns bone, pose and playback rules.
        document["rig"] = rig_val;
    }
    if !composition.assets.is_empty() {
        // Keep legacy outputs unchanged when no visual assets are declared.
        document["assets"] = json!(composition.assets);
    }
    if let Some(audio) = output_audio {
        // Reuse the native timeline contract; project opening captures source WAV bytes.
        document["audio"] = json!(audio);
    }
    if !fitted_compositions.is_empty() {
        document["compositions"] = json!(fitted_compositions);
    }
    let has_windows = composition
        .scenes
        .iter()
        .flat_map(|scene| &scene.elements)
        .any(|element| element.start_frame.is_some() || element.end_frame.is_some());
    let has_gradients = composition
        .scenes
        .iter()
        .flat_map(|scene| &scene.elements)
        .any(|element| element.gradient.is_some());
    let has_vectors = composition
        .scenes
        .iter()
        .flat_map(|scene| &scene.elements)
        .any(|element| {
            element.kind == "vector"
                || element.kind == "brush"
                || element.kind == "scene3d"
                || element.shape.is_some()
                || element.brush.is_some()
                || element.line_boil.is_some()
                || element.scene3d.is_some()
        });
    if authored_points > 0
        || document.get("rig").is_some()
        || layers
            .iter()
            .any(|layer| layer.get("rig_attachment").is_some())
        || document.get("compositions").is_some()
        || composition.audio_timeline.is_some()
        || has_windows
        || has_gradients
        || has_vectors
        || has_clips
    {
        // Validate generated tracks, nested trees and aggregate limits before writing.
        let bytes = serde_json::to_vec(&document).map_err(|e| e.to_string())?;
        let scene = rve_scene::parse_scene_bytes(&bytes)
            .map_err(|e| format!("invalid compiled scene: {e}"))?;
        scene
            .validate()
            .map_err(|e| format!("invalid compiled scene: {e:?}"))?;
    }
    let summary = Summary {
        format_version: FORMAT_VERSION,
        name: composition.name.clone(),
        width: composition.width,
        height: composition.height,
        duration_frames,
        scene_count: composition.scenes.len(),
        layer_count: layers.len(),
        keyframe_count,
        diagnostics,
    };
    Ok((document, summary))
}

fn compile_caption_layers(
    composition: &Composition,
    scene: &Scene,
    caption: &Caption,
    id: &str,
    scene_start: u32,
    scene_end: u32,
) -> Result<Vec<Value>, String> {
    if caption.start_frame >= caption.end_frame || caption.end_frame > scene.duration_frames {
        return Err(format!("caption `{id}` has an invalid scene window"));
    }
    if !caption.words.is_empty() {
        let mut layers = Vec::with_capacity(caption.words.len());
        for (index, word) in caption.words.iter().enumerate() {
            if word.text.is_empty() || word.start_frame >= word.end_frame {
                return Err(format!("caption `{id}` word {index} has an invalid window"));
            }
            if word.start_frame < caption.start_frame || word.end_frame > caption.end_frame {
                return Err(format!(
                    "caption `{id}` word {index} is outside its caption window"
                ));
            }
            layers.push(compile_caption_layer(
                composition,
                caption,
                &format!("{id}-w{index}"),
                &word.text,
                scene_start,
                scene_end,
                word.start_frame,
                word.end_frame,
            )?);
        }
        return Ok(layers);
    }
    if caption.text.is_empty() {
        return Err(format!("caption `{id}` text is empty"));
    }
    Ok(vec![compile_caption_layer(
        composition,
        caption,
        id,
        &caption.text,
        scene_start,
        scene_end,
        caption.start_frame,
        caption.end_frame,
    )?])
}

#[allow(clippy::too_many_arguments)]
fn compile_caption_layer(
    composition: &Composition,
    caption: &Caption,
    id: &str,
    text: &str,
    scene_start: u32,
    scene_end: u32,
    start_frame: u32,
    end_frame: u32,
) -> Result<Value, String> {
    let color = match &caption.color {
        Some(color) => resolve_color(color, &composition.theme, id)?,
        None => resolve_color(&composition.theme.text, &composition.theme, id)?,
    };
    let start = scene_start
        .checked_add(start_frame)
        .ok_or("caption start overflow")?;
    let end = scene_start
        .checked_add(end_frame)
        .ok_or("caption end overflow")?;
    if end > scene_end {
        return Err(format!("caption `{id}` ends outside its scene"));
    }
    Ok(json!({
        "id": id,
        "content": {
            "type": "text",
            "text": text,
            "font": "motion-font",
            "size": f64::from(composition.height) * 0.055,
            "max_width": f64::from(composition.width) * 0.84
        },
        "color": color,
        "transform": {
            "x": f64::from(composition.width) * 0.08,
            "y": f64::from(composition.height) * 0.82,
            "scale_x": 1.0,
            "scale_y": 1.0,
            "rotation_degrees": 0.0,
            "opacity": 1.0
        },
        "animations": [],
        "start_frame": start,
        "end_frame": end
    }))
}

fn load_wav_rms(
    root: &Path,
    relative: &str,
    fps: Fps,
    duration_frames: u32,
) -> Result<Vec<f64>, String> {
    // The frozen agent path keeps its original PCM16 parser and floating-point
    // frame boundaries; the CLI's wider audio support uses the separate budget.
    let path = root.join(relative);
    let bytes = rve_graphics::read_project_asset(
        root,
        Path::new(relative),
        analysis_budget::DEFAULT_ANALYSIS_BYTES,
    )
    .map_err(|error| format!("cannot read audio {}: {error}", path.display()))?;
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(format!("{} must be a RIFF/WAVE PCM16 file", path.display()));
    }
    let mut offset = 12_usize;
    let (mut channels, mut sample_rate, mut bits) = (0_u16, 0_u32, 0_u16);
    let mut data: Option<&[u8]> = None;
    while offset.checked_add(8).is_some_and(|end| end <= bytes.len()) {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let body_start = offset + 8;
        let body_end = body_start
            .checked_add(size)
            .filter(|end| *end <= bytes.len())
            .ok_or("truncated WAV chunk")?;
        match id {
            b"fmt " if size >= 16 => {
                let format =
                    u16::from_le_bytes(bytes[body_start..body_start + 2].try_into().unwrap());
                channels =
                    u16::from_le_bytes(bytes[body_start + 2..body_start + 4].try_into().unwrap());
                sample_rate =
                    u32::from_le_bytes(bytes[body_start + 4..body_start + 8].try_into().unwrap());
                bits =
                    u16::from_le_bytes(bytes[body_start + 14..body_start + 16].try_into().unwrap());
                if format != 1 {
                    return Err(format!("{} must use PCM format 1", path.display()));
                }
            }
            b"data" => data = Some(&bytes[body_start..body_end]),
            _ => {}
        }
        offset = body_end + (size & 1);
    }
    let data = data.ok_or("WAV has no data chunk")?;
    if channels == 0 || channels > 2 || sample_rate == 0 || bits != 16 {
        return Err("only mono/stereo 16-bit PCM WAV audio is supported".into());
    }
    let bytes_per_sample = usize::from(channels) * 2;
    if data.len() % bytes_per_sample != 0 {
        return Err("WAV data is not frame-aligned".into());
    }
    let sample_frames = data.len() / bytes_per_sample;
    let frames_per_second = f64::from(fps.numerator) / f64::from(fps.denominator);
    let mut rms = Vec::new();
    rms.try_reserve_exact(duration_frames as usize)
        .map_err(|error| error.to_string())?;
    for frame in 0..duration_frames {
        let start = ((f64::from(frame) / frames_per_second) * f64::from(sample_rate)) as usize;
        let end = (((f64::from(frame + 1)) / frames_per_second) * f64::from(sample_rate)) as usize;
        let start = start.min(sample_frames);
        let end = end.min(sample_frames).max(start);
        let mut sum = 0.0_f64;
        let mut count = 0_u64;
        for index in start..end {
            let base = index * bytes_per_sample;
            for channel in 0..usize::from(channels) {
                let offset = base + channel * 2;
                let sample = i16::from_le_bytes([data[offset], data[offset + 1]]);
                let value = f64::from(sample) / 32768.0;
                sum += value * value;
                count += 1;
            }
        }
        rms.push(if count == 0 {
            0.0
        } else {
            (sum / count as f64).sqrt().clamp(0.0, 1.0)
        });
    }
    Ok(rms)
}

fn validate_header(composition: &Composition) -> Result<(), String> {
    if composition.format_version != FORMAT_VERSION {
        return Err(format!(
            "format_version must be {FORMAT_VERSION}, got {}",
            composition.format_version
        ));
    }
    if composition.width == 0 || composition.height == 0 {
        return Err("canvas dimensions must be positive".into());
    }
    if composition.fps.numerator == 0 || composition.fps.denominator == 0 {
        return Err("fps numerator and denominator must be positive".into());
    }
    if composition.scenes.is_empty() {
        return Err("composition needs at least one scene".into());
    }
    if composition.font.path.is_empty() || composition.font.family.is_empty() {
        return Err("font path and family must be nonempty".into());
    }
    for (key, font) in &composition.fonts {
        if key.is_empty()
            || key.len() > 64
            || !key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err(format!("invalid font key `{key}` in `fonts`"));
        }
        if font.path.is_empty() || font.family.is_empty() {
            return Err(format!(
                "font `{key}` in `fonts` must have nonempty path and family"
            ));
        }
    }
    for element in composition
        .scenes
        .iter()
        .flat_map(|scene| &scene.elements)
        .chain(
            composition
                .components
                .iter()
                .flat_map(|component| &component.elements),
        )
    {
        if let Some(font_key) = &element.font {
            if element.kind != "text" {
                return Err(format!(
                    "element `{}` uses `font` with non-text kind `{}`",
                    element.id, element.kind
                ));
            }
            if !composition.fonts.contains_key(font_key) {
                return Err(format!(
                    "text element `{}` references undeclared font `{font_key}`",
                    element.id
                ));
            }
        }
    }
    let mut component_ids = BTreeSet::new();
    if composition.components.len() > rve_scene::ResourceLimits::default().max_compositions {
        return Err("component count exceeds scene resource limit".into());
    }
    for component in &composition.components {
        if component.id.is_empty()
            || component.id.len() > 100
            || !component
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            || !component_ids.insert(&component.id)
        {
            return Err(format!(
                "invalid or duplicate component id `{}`",
                component.id
            ));
        }
        if component.width == 0
            || component.height == 0
            || component.duration_frames == 0
            || component.elements.is_empty()
        {
            return Err(format!(
                "component `{}` needs positive dimensions, duration and at least one element",
                component.id
            ));
        }
    }
    let mut asset_ids = BTreeSet::new();
    for asset in &composition.assets {
        let valid_id = !asset.id.is_empty()
            && asset.id.len() <= 128
            && asset
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        if !valid_id || !asset_ids.insert(&asset.id) {
            return Err(format!("invalid or duplicate asset id `{}`", asset.id));
        }
        if !rve_scene::safe_relative_path(&asset.path) {
            return Err(format!(
                "asset `{}` path must be safe and scene-relative",
                asset.id
            ));
        }
    }
    for scene in &composition.scenes {
        if scene.id.is_empty() {
            return Err("scene id must be nonempty".into());
        }
        if scene.duration_frames == 0 {
            return Err(format!("scene `{}` duration is zero", scene.id));
        }
        let frames = transition_frames(scene);
        if scene
            .transition
            .as_ref()
            .is_some_and(|transition| transition.ease.is_some() || transition.accent.is_some())
        {
            return Err("transition ease and accent are supported by motion compile-timeline, not flattened motion compile".into());
        }
        if frames >= scene.duration_frames {
            return Err(format!(
                "scene `{}` transition frames must be smaller than its duration",
                scene.id
            ));
        }
        if !matches!(
            transition_kind(scene),
            "fade"
                | "slide_left"
                | "slide_right"
                | "slide_up"
                | "slide_down"
                | "zoom"
                | "zoom_out"
                | "wipe_left"
                | "wipe_right"
                | "wipe_up"
                | "wipe_down"
                | "iris"
        ) {
            return Err(format!(
                "scene `{}` has unsupported transition `{}` (fade/slide_left/slide_right/slide_up/slide_down/zoom/zoom_out/wipe_left/wipe_right/wipe_up/wipe_down/iris)",
                scene.id,
                transition_kind(scene)
            ));
        }
    }
    Ok(())
}

fn transition_frames(scene: &Scene) -> u32 {
    scene
        .transition
        .as_ref()
        .and_then(|transition| transition.frames)
        .unwrap_or(scene.transition_frames)
}

fn transition_kind(scene: &Scene) -> &str {
    scene
        .transition
        .as_ref()
        .map(|transition| transition.kind.as_str())
        .unwrap_or("fade")
}

fn scene_starts(composition: &Composition) -> Result<Vec<(u32, u32)>, String> {
    let mut starts = Vec::with_capacity(composition.scenes.len());
    let mut cursor = 0_u32;
    for (index, scene) in composition.scenes.iter().enumerate() {
        let transition = transition_frames(scene);
        if index > 0 {
            let previous = composition.scenes[index - 1].duration_frames;
            if transition > previous {
                return Err(format!(
                    "scene `{}` transition_frames exceeds the previous scene duration",
                    scene.id
                ));
            }
            cursor = cursor
                .checked_sub(transition)
                .ok_or("scene transition underflow")?;
        }
        let start = cursor;
        let end = start
            .checked_add(scene.duration_frames)
            .ok_or("scene duration overflow")?;
        starts.push((start, end));
        cursor = end;
    }
    Ok(starts)
}

type Tracks = BTreeMap<String, Vec<(u32, f64, Value)>>;

fn incoming_transition_delay(transition_frames: u32) -> u32 {
    transition_frames.div_ceil(2)
}

fn outgoing_transition_frames(transition_frames: u32) -> u32 {
    transition_frames.div_ceil(2).max(1).min(transition_frames)
}

#[allow(clippy::too_many_arguments)]
fn compile_element(
    composition: &Composition,
    element: &Element,
    pivot_compiler: &mut PivotCompiler<'_>,
    scene_start: u32,
    scene_end: u32,
    incoming_delay: u32,
    outgoing_frames: u32,
    incoming_kind: &str,
    outgoing_kind: &str,
    rms: Option<&[f64]>,
) -> Result<(Value, usize), String> {
    if element.params.is_some() {
        return Err(format!(
            "element `{}` has unresolved component params",
            element.id
        ));
    }
    if element.repeat != 0 {
        return Err(format!(
            "element `{}` repeat is resolved by the motion CLI for scene elements only",
            element.id
        ));
    }
    // A wipe reveals and hides layers through the scene mask, so no automatic fade is added.
    let auto_incoming = if mask_transition(incoming_kind) {
        0
    } else {
        incoming_delay
    };
    let outgoing_frames = if mask_transition(outgoing_kind) {
        0
    } else {
        outgoing_frames
    };
    if element.count.is_some() {
        return Err(format!(
            "element `{}` count is resolved by the motion CLI for scene elements only",
            element.id
        ));
    }
    let scene_length = scene_end
        .checked_sub(scene_start)
        .ok_or("invalid scene window")?;
    let local_start = element.start_frame.unwrap_or(0);
    let local_end = element.end_frame.unwrap_or(scene_length);
    if local_start >= local_end || local_end > scene_length {
        return Err(format!(
            "element `{}` visibility window must be nonempty and inside its scene",
            element.id
        ));
    }
    // Visibility uses a half-open scene-local window; authored tracks retain the scene clock.
    let visible_start = scene_start
        .checked_add(local_start)
        .ok_or("element start overflow")?;
    let visible_end = scene_start
        .checked_add(local_end)
        .ok_or("element end overflow")?;
    let content = element_content(element, &composition.assets, &composition.components)?;
    let color = resolve_element_color(element, &composition.theme)?;
    if !(0.0..=1.0).contains(&element.opacity) {
        return Err(format!("element `{}` opacity must be in 0..=1", element.id));
    }
    let mut tracks: Tracks = BTreeMap::new();
    let mut user_properties = BTreeSet::new();
    for animate in &element.animate {
        validate_property(&animate.property, &element.id)?;
        if !user_properties.insert(animate.property.clone()) {
            return Err(format!(
                "element `{}` has duplicate property track `{}`",
                element.id, animate.property
            ));
        }
        let end = scene_start
            .checked_add(animate.end_frame)
            .ok_or("animation end overflow")?;
        if end > scene_end {
            return Err(format!(
                "element `{}` animation ends outside its scene",
                element.id
            ));
        }
        let start = scene_start
            .checked_add(animate.start_frame)
            .ok_or("animation start overflow")?;
        if start >= end {
            return Err(format!(
                "element `{}` animation end must be after start",
                element.id
            ));
        }
        let value = animate_value(&animate.property, element, animate.from)?;
        let end_value = animate_value(&animate.property, element, animate.to)?;
        let easing = easing_json(animate.easing.as_deref().unwrap_or("ease_in_out"))?;
        tracks
            .entry(animate.property.clone())
            .or_default()
            .extend([(start, value, easing.clone()), (end, end_value, easing)]);
    }
    for track in &element.keyframes {
        validate_property(&track.property, &element.id)?;
        if !user_properties.insert(track.property.clone()) {
            return Err(format!(
                "element `{}` has duplicate property track `{}`",
                element.id, track.property
            ));
        }
        if track.points.is_empty() {
            return Err(format!(
                "element `{}` keyframe track must not be empty",
                element.id
            ));
        }
        let mut previous = None;
        let points =
            repeated_points(track).map_err(|error| format!("element `{}`: {error}", element.id))?;
        let mut entries = Vec::with_capacity(points.len());
        for point in &points {
            if previous.is_some_and(|frame| point.frame <= frame) {
                return Err(format!(
                    "element `{}` keyframe frames must strictly increase",
                    element.id
                ));
            }
            let frame = scene_start
                .checked_add(point.frame)
                .ok_or("keyframe time overflow")?;
            if frame > scene_end {
                return Err(format!(
                    "element `{}` keyframe is outside its scene",
                    element.id
                ));
            }
            let value = animate_value(&track.property, element, point.value)?;
            let easing = easing_json(point.easing.as_deref().unwrap_or("linear"))?;
            entries.push((frame, value, easing));
            previous = Some(point.frame);
        }
        tracks.insert(track.property.clone(), entries);
    }
    if element.enter.is_none() && auto_incoming > 0 {
        let start = scene_start
            .checked_add(auto_incoming)
            .ok_or("incoming delay overflow")?;
        let end = start
            .checked_add(default_motion_frames())
            .ok_or("incoming fade overflow")?;
        if visible_start < end {
            if end > scene_end {
                return Err(format!(
                    "element `{}` automatic incoming fade ends outside its scene",
                    element.id
                ));
            }
            // Sample the same scene transition when visibility begins mid-fade.
            apply_auto_enter(
                &mut tracks,
                &mut user_properties,
                element,
                incoming_kind,
                start,
                end,
                (composition.width, composition.height),
            )?;
        }
    }
    if let Some(enter) = &element.enter {
        if enter.duration_frames == 0 {
            return Err(format!("element `{}` enter duration is zero", element.id));
        }
        let start = visible_start
            .checked_add(if visible_start == scene_start {
                incoming_delay
            } else {
                0
            })
            .and_then(|start| start.checked_add(enter.delay_frames))
            .ok_or("enter delay overflow")?;
        let end = start
            .checked_add(enter.duration_frames)
            .ok_or("enter duration overflow")?;
        if end > visible_end {
            return Err(format!(
                "element `{}` entrance ends outside its visibility window",
                element.id
            ));
        }
        apply_motion(
            &mut tracks,
            &mut user_properties,
            &element.id,
            &enter.kind,
            start,
            end,
            element,
            enter.distance,
            enter.easing.as_deref(),
            true,
        )?;
    }
    if let Some(exit) = &element.exit {
        if exit.duration_frames == 0 {
            return Err(format!("element `{}` exit duration is zero", element.id));
        }
        let end = visible_end;
        let start = end
            .checked_sub(exit.duration_frames)
            .ok_or("exit duration exceeds the scene")?;
        if start < visible_start {
            return Err(format!(
                "element `{}` exit starts before its visibility window",
                element.id
            ));
        }
        if (element.start_frame.is_some() || element.end_frame.is_some())
            && exit.kind != "none"
            && element.enter.is_none()
            && auto_incoming > 0
        {
            let auto_end = scene_start
                .checked_add(auto_incoming)
                .and_then(|frame| frame.checked_add(default_motion_frames()))
                .ok_or("automatic entrance overflow")?;
            if visible_start < auto_end && start < auto_end {
                return Err(format!(
                    "element `{}` automatic entrance and exit overlap",
                    element.id
                ));
            }
        }
        if (element.start_frame.is_some() || element.end_frame.is_some())
            && exit.kind != "none"
            && let Some(enter) = element.enter.as_ref().filter(|enter| enter.kind != "none")
        {
            let boundary_delay = if visible_start == scene_start {
                incoming_delay
            } else {
                0
            };
            let entrance_end = visible_start
                .checked_add(boundary_delay)
                .and_then(|frame| frame.checked_add(enter.delay_frames))
                .and_then(|frame| frame.checked_add(enter.duration_frames))
                .ok_or("entrance end overflow")?;
            // Entrance and exit presets both affect opacity, so overlapping
            // segments cannot be merged into one unambiguous property track.
            if entrance_end > start {
                return Err(format!(
                    "element `{}` entrance and exit overlap",
                    element.id
                ));
            }
        }
        apply_motion(
            &mut tracks,
            &mut user_properties,
            &element.id,
            &exit.kind,
            start,
            end,
            element,
            exit.distance,
            exit.easing.as_deref(),
            false,
        )?;
    } else if outgoing_frames > 0 {
        let fade = outgoing_transition_frames(outgoing_frames);
        let start = scene_end
            .checked_sub(outgoing_frames)
            .ok_or("outgoing transition underflow")?;
        let end = start.checked_add(fade).ok_or("outgoing fade overflow")?;
        if visible_end > start {
            if (element.start_frame.is_some() || element.end_frame.is_some())
                && let Some(enter) = element.enter.as_ref().filter(|enter| enter.kind != "none")
            {
                let boundary_delay = if visible_start == scene_start {
                    incoming_delay
                } else {
                    0
                };
                let entrance_end = visible_start
                    .checked_add(boundary_delay)
                    .and_then(|frame| frame.checked_add(enter.delay_frames))
                    .and_then(|frame| frame.checked_add(enter.duration_frames))
                    .ok_or("entrance end overflow")?;
                if entrance_end > start {
                    return Err(format!(
                        "element `{}` entrance and automatic exit overlap",
                        element.id
                    ));
                }
            }
            // A clipped window can end midway through the scene exit.
            apply_auto_exit(
                &mut tracks,
                &mut user_properties,
                element,
                outgoing_kind,
                start,
                end,
                (composition.width, composition.height),
            )?;
        }
    }

    if let Some(reactive) = &element.reactive {
        if !matches!(reactive.property.as_str(), "scale_x" | "scale_y") {
            return Err(format!(
                "element `{}` reactive property must be scale_x or scale_y",
                element.id
            ));
        }
        if !(0.0..=1.0).contains(&reactive.amount) {
            return Err(format!(
                "element `{}` reactive amount must be in 0..=1",
                element.id
            ));
        }
        if user_properties.contains(&reactive.property) || tracks.contains_key(&reactive.property) {
            return Err(format!(
                "element `{}` reactive property `{}` collides with another track",
                element.id, reactive.property
            ));
        }
        let envelope = rms.ok_or_else(|| {
            format!(
                "element `{}` is audio-reactive but no composition audio was loaded",
                element.id
            )
        })?;
        if envelope.len() < scene_end as usize {
            return Err("audio envelope is shorter than the scene".into());
        }
        let track = tracks.entry(reactive.property.clone()).or_default();
        for frame in scene_start..scene_end {
            let value = 1.0 + reactive.amount * envelope[frame as usize];
            track.push((frame, value, json!({"type": "linear"})));
        }
    }

    let anchor = pivot_compiler.anchor(element, &content)?;

    let mut animations = Vec::new();
    let mut keyframe_count = 0_usize;
    for (property, mut entries) in tracks {
        entries.sort_by_key(|entry| entry.0);
        for pair in entries.windows(2) {
            if pair[0].0 >= pair[1].0 {
                return Err(format!(
                    "element `{}` property `{property}` has duplicate/descending keyframe frames",
                    element.id
                ));
            }
        }
        keyframe_count += entries.len();
        let keyframes: Vec<Value> = entries
            .into_iter()
            .map(|(frame, value, easing)| json!({"frame": frame, "value": value, "easing": easing}))
            .collect();
        animations.push(json!({"property": property, "keyframes": keyframes}));
    }

    let mut layer = json!({
        "id": element.id,
        "content": content,
        "color": color,
        "transform": {
            "x": element.x,
            "y": element.y,
            "scale_x": 1.0,
            "scale_y": 1.0,
            "rotation_degrees": 0.0,
            "opacity": element.opacity
        },
        "animations": animations,
        "start_frame": visible_start,
        "end_frame": visible_end
    });
    if let Some(position) = element.layout_position {
        // Measured positions may not be representable as f32; retain them in the scene.
        layer["transform"]["x"] = json!(position[0]);
        layer["transform"]["y"] = json!(position[1]);
    }
    if let Some(anchor) = anchor {
        layer["transform"]["anchor"] = json!(anchor);
    }
    if let Some(z) = element.depth {
        if composition.camera.is_none() {
            return Err(format!(
                "element `{}` depth needs the composition `camera`",
                element.id
            ));
        }
        layer["depth"] = json!({"z": z});
    }
    if let Some(gradient) = &element.gradient {
        // The native scene gradient modulates content in layer-local coordinates.
        layer["gradient"] =
            serde_json::to_value(resolve_gradient(gradient, &composition.theme, &element.id)?)
                .map_err(|error| format!("cannot serialize gradient: {error}"))?;
    }
    if element.reveal.is_some() || element.text_motion.is_some() {
        if element.kind != "text" {
            return Err(format!(
                "element `{}`: reveal and text_motion apply to text only",
                element.id
            ));
        }
        let motion = match (&element.reveal, &element.text_motion) {
            (Some(_), Some(_)) => {
                return Err(format!(
                    "element `{}` sets both reveal and text_motion",
                    element.id
                ));
            }
            (None, Some(motion)) => serde_json::to_value(motion)
                .map_err(|error| format!("cannot serialize text_motion: {error}"))?,
            (Some(reveal), None) => {
                // Each cluster runs this opacity track on its own staggered clock.
                let (end, easing) = match reveal.kind.as_str() {
                    "typewriter" => (1, json!({"type": "step"})),
                    "fade" if reveal.duration_frames > 0 => {
                        (reveal.duration_frames, json!({"type": "linear"}))
                    }
                    other => {
                        return Err(format!(
                            "element `{}` has unsupported reveal `{other}` (typewriter/fade with positive duration)",
                            element.id
                        ));
                    }
                };
                // Offset layer-local reveal start by the layer's root visibility start so later shots reveal on entry.
                let start_frame = u64::from(visible_start)
                    .checked_add(reveal.start_frame)
                    .ok_or("reveal start overflow")?;
                json!({
                    "unit": "shaped_cluster",
                    "start_frame": start_frame,
                    "stagger_frames": reveal.stagger_frames,
                    "tracks": [{"property": "opacity", "keyframes": [
                        {"frame": 0, "value": 0.0, "easing": easing},
                        {"frame": end, "value": 1.0, "easing": {"type": "linear"}}
                    ]}]
                })
            }
            (None, None) => Value::Null,
        };
        layer["text_motion"] = motion;
    }
    if let Some(attachment) = &element.rig_attachment {
        layer["rig_attachment"] = json!(attachment);
    }
    if let Some(playback) = &element.rig_playback {
        layer["rig_playback"] = json!(playback);
    }
    if !element.effects.is_empty() {
        // Scene validation owns parameter ranges and limits for each effect.
        layer["effects"] = serde_json::to_value(&element.effects)
            .map_err(|error| format!("cannot serialize effects: {error}"))?;
    }
    if let Some(boil) = &element.line_boil {
        if !matches!(element.kind.as_str(), "vector" | "brush") {
            return Err(format!(
                "element `{}` uses line_boil with unsupported kind `{}` (use vector or brush)",
                element.id, element.kind
            ));
        }
        layer["geometry"] = json!({"source_boil": boil});
    }
    Ok((layer, keyframe_count))
}

fn resolve_gradient(
    gradient: &MotionGradient,
    theme: &Theme,
    owner: &str,
) -> Result<rve_scene::Gradient, String> {
    let stops = match gradient {
        MotionGradient::Linear { stops, .. } | MotionGradient::Radial { stops, .. } => stops,
    };
    if !(2..=16).contains(&stops.len()) {
        return Err(format!("element `{owner}` gradient needs 2–16 stops"));
    }
    let resolved = stops
        .iter()
        .map(|stop| {
            Ok(rve_scene::GradientStop {
                offset: stop.offset,
                color: resolve_color(&stop.color, theme, owner)?,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(match gradient {
        MotionGradient::Linear { start, end, .. } => rve_scene::Gradient::Linear {
            start: *start,
            end: *end,
            stops: resolved,
        },
        MotionGradient::Radial { center, radius, .. } => rve_scene::Gradient::Radial {
            center: *center,
            radius: *radius,
            stops: resolved,
        },
    })
}

// Use one content builder for actual compilation and measured counter labels.
fn text_content(element: &Element, text: &str) -> Result<Value, String> {
    if text.is_empty() {
        return Err(format!("text element `{}` needs nonempty text", element.id));
    }
    let size = element
        .size
        .filter(|size| size.is_finite() && *size > 0.0)
        .ok_or_else(|| format!("text element `{}` needs positive size", element.id))?;
    let max_width = element.max_width.unwrap_or(10_000.0);
    if !(max_width.is_finite() && max_width > 0.0) {
        return Err(format!(
            "text element `{}` needs positive max_width",
            element.id
        ));
    }
    let font_id = match element.font.as_deref() {
        Some(key) => format!("motion-font-{key}"),
        None => "motion-font".to_owned(),
    };
    Ok(json!({"type":"text", "text":text, "font":font_id, "size":size, "max_width":max_width}))
}

pub(crate) fn scene_fonts_json(composition: &Composition) -> Value {
    let mut fonts = Vec::with_capacity(1 + composition.fonts.len());
    fonts.push(json!({
        "id": "motion-font",
        "path": composition.font.path,
        "family": composition.font.family
    }));
    for (key, font) in &composition.fonts {
        fonts.push(json!({
            "id": format!("motion-font-{key}"),
            "path": font.path,
            "family": font.family
        }));
    }
    Value::Array(fonts)
}

fn element_content(
    element: &Element,
    assets: &[VisualAsset],
    components: &[MotionComponent],
) -> Result<Value, String> {
    if element.kind != "component" && element.component.is_some() {
        return Err(format!(
            "element `{}` uses component reference with non-component kind",
            element.id
        ));
    }
    if element.kind != "video_clip" && element.clip.is_some() {
        return Err(format!(
            "element `{}` uses clip timing with non-video kind",
            element.id
        ));
    }
    if element.kind != "vector" && element.shape.is_some() {
        return Err(format!(
            "element `{}` uses vector shape with non-vector kind",
            element.id
        ));
    }
    if element.kind != "brush" && element.brush.is_some() {
        return Err(format!(
            "element `{}` uses brush stroke with non-brush kind",
            element.id
        ));
    }
    if element.kind != "scene3d" && element.scene3d.is_some() {
        return Err(format!(
            "element `{}` uses scene3d content with non-scene3d kind",
            element.id
        ));
    }
    match element.kind.as_str() {
        "component" => {
            let id = element.component.as_deref().ok_or_else(|| {
                format!("component element `{}` needs a component id", element.id)
            })?;
            if !components.iter().any(|component| component.id == id) {
                return Err(format!(
                    "element `{}` references unknown component `{id}`",
                    element.id
                ));
            }
            Ok(json!({"type":"composition","composition":format!("motion-component-{id}")}))
        }
        "video_clip" => {
            let id = element
                .asset
                .as_deref()
                .ok_or_else(|| format!("video clip `{}` needs an asset id", element.id))?;
            let asset = assets.iter().find(|asset| asset.id == id).ok_or_else(|| {
                format!("element `{}` references unknown asset `{id}`", element.id)
            })?;
            if asset.kind != VisualAssetKind::Clip {
                return Err(format!(
                    "element `{}` asset `{id}` has the wrong kind",
                    element.id
                ));
            }
            let width = element
                .width
                .filter(|value| value.is_finite() && *value > 0.0)
                .ok_or_else(|| format!("video clip `{}` needs positive width", element.id))?;
            let height = element
                .height
                .filter(|value| value.is_finite() && *value > 0.0)
                .ok_or_else(|| format!("video clip `{}` needs positive height", element.id))?;
            let clip = element
                .clip
                .as_ref()
                .ok_or_else(|| format!("video clip `{}` needs clip timing", element.id))?;
            // The Scene24 validator checks source rate, range, limits and references.
            Ok(
                json!({"type":"video_clip", "asset":id, "width":width, "height":height,
                "source_fps":{"numerator":clip.source_fps.numerator,"denominator":clip.source_fps.denominator},
                "source_start_frame":clip.source_start_frame, "source_frames":clip.source_frames}),
            )
        }
        "vector" => {
            let shape = element
                .shape
                .as_ref()
                .ok_or_else(|| format!("vector element `{}` needs a shape", element.id))?;
            // Reuse the scene validator and vector renderer rather than a separate path parser.
            Ok(json!({"type": "vector", "shape": shape}))
        }
        "brush" => {
            let stroke = element
                .brush
                .as_ref()
                .ok_or_else(|| format!("brush element `{}` needs a brush", element.id))?;
            // Reuse the scene validator and procedural brush renderer directly.
            Ok(json!({"type": "brush_stroke", "stroke": stroke}))
        }
        "scene3d" => {
            let content = element.scene3d.as_ref().ok_or_else(|| {
                format!("scene3d element `{}` needs `scene3d` content", element.id)
            })?;
            Ok(content.clone())
        }
        "text" => {
            let text = element
                .text
                .as_deref()
                .ok_or_else(|| format!("text element `{}` needs nonempty text", element.id))?;
            text_content(element, text)
        }
        "rect" => {
            let width = element
                .width
                .filter(|width| width.is_finite() && *width > 0.0)
                .ok_or_else(|| format!("rect element `{}` needs positive width", element.id))?;
            let height = element
                .height
                .filter(|height| height.is_finite() && *height > 0.0)
                .ok_or_else(|| format!("rect element `{}` needs positive height", element.id))?;
            let radius = element.radius.unwrap_or(0.0);
            if !(radius.is_finite() && radius >= 0.0) {
                return Err(format!("rect element `{}` has invalid radius", element.id));
            }
            Ok(json!({
                "type": "rect",
                "width": width,
                "height": height,
                "radius": radius
            }))
        }
        "circle" => {
            let radius = element
                .radius
                .filter(|radius| radius.is_finite() && *radius > 0.0)
                .ok_or_else(|| format!("circle element `{}` needs positive radius", element.id))?;
            Ok(json!({"type": "circle", "radius": radius}))
        }
        "image" | "svg" => {
            let id = element
                .asset
                .as_deref()
                .ok_or_else(|| format!("element `{}` needs an asset id", element.id))?;
            let asset = assets.iter().find(|asset| asset.id == id).ok_or_else(|| {
                format!("element `{}` references unknown asset `{id}`", element.id)
            })?;
            let expected = if element.kind == "image" {
                VisualAssetKind::Png
            } else {
                VisualAssetKind::Svg
            };
            if asset.kind != expected {
                return Err(format!(
                    "element `{}` asset `{id}` has the wrong kind",
                    element.id
                ));
            }
            let width = element
                .width
                .filter(|n| n.is_finite() && *n > 0.0)
                .ok_or_else(|| format!("element `{}` needs positive width", element.id))?;
            let height = element
                .height
                .filter(|n| n.is_finite() && *n > 0.0)
                .ok_or_else(|| format!("element `{}` needs positive height", element.id))?;
            Ok(json!({"type": element.kind, "asset": id, "width": width, "height": height}))
        }
        other => Err(format!(
            "element `{}` has unsupported kind `{other}` (text/rect/circle/image/svg/vector/video_clip/component)",
            element.id
        )),
    }
}

fn resolve_element_color(element: &Element, theme: &Theme) -> Result<[f32; 4], String> {
    match &element.color {
        Some(color) => resolve_color(color, theme, &element.id),
        None if element.kind == "text" && element.gradient.is_none() => {
            resolve_color(&theme.text, theme, &element.id)
        }
        None => Ok([1.0, 1.0, 1.0, 1.0]),
    }
}

fn resolve_color(color: &ColorSpec, theme: &Theme, owner: &str) -> Result<[f32; 4], String> {
    match color {
        ColorSpec::Rgba(rgba) => validate_rgba(*rgba, owner),
        ColorSpec::Token(token) => match token.as_str() {
            "text" => resolve_theme_value(&theme.text, owner),
            "accent" => resolve_theme_value(&theme.accent, owner),
            "muted" => resolve_theme_value(&theme.muted, owner),
            value if value.starts_with('#') => parse_hex(value),
            value if value.starts_with("hsl(") || value.starts_with("hsla(") => parse_hsl(value),
            // Extra tokens resolve one level only, so they cannot reference each other in a cycle.
            other if theme.colors.contains_key(other) => {
                resolve_theme_value(&theme.colors[other], owner)
            }
            other => Err(format!(
                "unknown color token `{other}` for `{owner}` (text/accent/muted/#RRGGBB/#RRGGBBAA)"
            )),
        },
    }
}

fn resolve_theme_value(value: &ColorSpec, owner: &str) -> Result<[f32; 4], String> {
    match value {
        ColorSpec::Rgba(rgba) => validate_rgba(*rgba, owner),
        ColorSpec::Token(value) if value.starts_with('#') => parse_hex(value),
        ColorSpec::Token(value) if value.starts_with("hsl(") || value.starts_with("hsla(") => {
            parse_hsl(value)
        }
        ColorSpec::Token(value) => Err(format!(
            "theme color for `{owner}` must be concrete (#RRGGBB, #RRGGBBAA or RGBA), got token `{value}`"
        )),
    }
}

// Adapted from EffectCraft's MIT-licensed color::hsl_to_rgb; see attribution document.
fn parse_hsl(value: &str) -> Result<[f32; 4], String> {
    let (inner, count) = if let Some(inner) = value.strip_prefix("hsla(") {
        (inner, 4)
    } else if let Some(inner) = value.strip_prefix("hsl(") {
        (inner, 3)
    } else {
        return Err("invalid HSL color".into());
    };
    let inner = inner.strip_suffix(')').ok_or("invalid HSL color")?;
    let values: Vec<f32> = inner
        .split(',')
        .map(|part| part.trim().parse::<f32>())
        .collect::<Result<_, _>>()
        .map_err(|_| "invalid HSL color values")?;
    if values.len() != count
        || values.iter().any(|v| !v.is_finite())
        || !(0.0..=1.0).contains(&values[1])
        || !(0.0..=1.0).contains(&values[2])
        || (count == 4 && !(0.0..=1.0).contains(&values[3]))
    {
        return Err("HSL requires finite hue and saturation, lightness and alpha in 0..=1".into());
    }
    let (h, s, l) = (values[0].rem_euclid(1.0), values[1], values[2]);
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let channel = |t: f32| {
        let t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    Ok([
        channel(h + 1.0 / 3.0),
        channel(h),
        channel(h - 1.0 / 3.0),
        if count == 4 { values[3] } else { 1.0 },
    ])
}

fn parse_hex(value: &str) -> Result<[f32; 4], String> {
    let hex = value.trim_start_matches('#');
    if !matches!(hex.len(), 6 | 8) || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(format!("invalid #RRGGBB or #RRGGBBAA color `{value}`"));
    }
    let channel = |range: std::ops::Range<usize>| -> Result<f32, String> {
        u8::from_str_radix(&hex[range], 16)
            .map(|value| f32::from(value) / 255.0)
            .map_err(|error| error.to_string())
    };
    // EffectCraft's alpha-last hex representation stays in the same straight RGBA space as arrays.
    let alpha = if hex.len() == 8 { channel(6..8)? } else { 1.0 };
    Ok([channel(0..2)?, channel(2..4)?, channel(4..6)?, alpha])
}

fn validate_rgba(rgba: [f32; 4], owner: &str) -> Result<[f32; 4], String> {
    if rgba
        .iter()
        .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
    {
        Ok(rgba)
    } else {
        Err(format!(
            "color for `{owner}` must be finite components in 0..=1"
        ))
    }
}

fn validate_property(property: &str, element: &str) -> Result<(), String> {
    match property {
        "x" | "y" | "opacity" | "scale_x" | "scale_y" | "rotation_degrees" => Ok(()),
        other => Err(format!(
            "element `{element}` has unsupported animate property `{other}`"
        )),
    }
}

fn animate_value(property: &str, element: &Element, value: f64) -> Result<f64, String> {
    if !value.is_finite() {
        return Err(format!(
            "element `{}` animation values must be finite",
            element.id
        ));
    }
    if property == "opacity" && !(0.0..=1.0).contains(&value) {
        return Err(format!(
            "element `{}` opacity animation must stay in 0..=1",
            element.id
        ));
    }
    let _ = element;
    Ok(value)
}

fn push_auto_opacity(
    tracks: &mut Tracks,
    user_properties: &BTreeSet<String>,
    frames: [(u32, f64); 2],
) -> bool {
    if user_properties.contains("opacity") {
        return false;
    }
    let easing = json!({"type": "linear"});
    tracks
        .entry("opacity".to_owned())
        .or_default()
        .extend(frames.map(|(frame, value)| (frame, value, easing.clone())));
    true
}

fn push_auto_track(
    tracks: &mut Tracks,
    user_properties: &BTreeSet<String>,
    property: &str,
    frames: [(u32, f64); 2],
) -> bool {
    if user_properties.contains(property) || tracks.contains_key(property) {
        return false;
    }
    let easing = json!({"type": "linear"});
    tracks
        .entry(property.to_owned())
        .or_default()
        .extend(frames.map(|(frame, value)| (frame, value, easing.clone())));
    true
}

#[allow(clippy::too_many_arguments)]
fn apply_auto_enter(
    tracks: &mut Tracks,
    user_properties: &mut BTreeSet<String>,
    element_spec: &Element,
    kind: &str,
    start: u32,
    end: u32,
    canvas: (u32, u32),
) -> Result<(), String> {
    let [base_x, base_y] = element_spec.position();
    let base_opacity = f64::from(element_spec.opacity);
    let (width, height) = (f64::from(canvas.0), f64::from(canvas.1));
    let opacity = [(start, 0.0), (end, base_opacity)];
    push_auto_opacity(tracks, user_properties, opacity);
    match kind {
        "slide_left" => {
            push_auto_track(
                tracks,
                user_properties,
                "x",
                [(start, base_x + width), (end, base_x)],
            );
        }
        "slide_right" => {
            push_auto_track(
                tracks,
                user_properties,
                "x",
                [(start, base_x - width), (end, base_x)],
            );
        }
        // Incoming content travels in the named direction, entering from the opposite edge.
        "slide_up" => {
            push_auto_track(
                tracks,
                user_properties,
                "y",
                [(start, base_y + height), (end, base_y)],
            );
        }
        "slide_down" => {
            push_auto_track(
                tracks,
                user_properties,
                "y",
                [(start, base_y - height), (end, base_y)],
            );
        }
        "zoom" | "zoom_out" => {
            let from = if kind == "zoom" { 1.1 } else { 0.9 };
            push_auto_track(
                tracks,
                user_properties,
                "scale_x",
                [(start, from), (end, 1.0)],
            );
            push_auto_track(
                tracks,
                user_properties,
                "scale_y",
                [(start, from), (end, 1.0)],
            );
        }
        _ => {}
    }
    let _ = element_spec;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn apply_auto_exit(
    tracks: &mut Tracks,
    user_properties: &mut BTreeSet<String>,
    element_spec: &Element,
    kind: &str,
    start: u32,
    end: u32,
    canvas: (u32, u32),
) -> Result<(), String> {
    let [base_x, base_y] = element_spec.position();
    let base_opacity = f64::from(element_spec.opacity);
    let (width, height) = (f64::from(canvas.0), f64::from(canvas.1));
    push_auto_opacity(tracks, user_properties, [(start, base_opacity), (end, 0.0)]);
    match kind {
        "slide_left" => {
            push_auto_track(
                tracks,
                user_properties,
                "x",
                [(start, base_x), (end, base_x - width)],
            );
        }
        "slide_right" => {
            push_auto_track(
                tracks,
                user_properties,
                "x",
                [(start, base_x), (end, base_x + width)],
            );
        }
        "slide_up" => {
            push_auto_track(
                tracks,
                user_properties,
                "y",
                [(start, base_y), (end, base_y - height)],
            );
        }
        "slide_down" => {
            push_auto_track(
                tracks,
                user_properties,
                "y",
                [(start, base_y), (end, base_y + height)],
            );
        }
        "zoom" | "zoom_out" => {
            let to = if kind == "zoom" { 0.9 } else { 1.1 };
            push_auto_track(
                tracks,
                user_properties,
                "scale_x",
                [(start, 1.0), (end, to)],
            );
            push_auto_track(
                tracks,
                user_properties,
                "scale_y",
                [(start, 1.0), (end, to)],
            );
        }
        _ => {}
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn apply_motion(
    tracks: &mut Tracks,
    user_properties: &mut BTreeSet<String>,
    element: &str,
    kind: &str,
    start: u32,
    end: u32,
    element_spec: &Element,
    distance: Option<f32>,
    easing: Option<&str>,
    entering: bool,
) -> Result<(), String> {
    let easing = easing_json(easing.unwrap_or(if entering { "ease_out" } else { "ease_in" }))?;
    let [base_x, base_y] = element_spec.position();
    let base_opacity = f64::from(element_spec.opacity);
    let angle = f64::from(distance.unwrap_or(30.0));
    let distance = f64::from(distance.unwrap_or(36.0));
    let mut add = |property: &str, frames: [(u32, f64); 2]| -> Result<(), String> {
        if user_properties.contains(property) {
            return Err(format!(
                "element `{element}` property `{property}` is used by both animate/keyframes and {kind}"
            ));
        }
        let track = tracks.entry(property.to_owned()).or_default();
        track.extend(frames.map(|(frame, value)| (frame, value, easing.clone())));
        Ok(())
    };
    match kind {
        "fade" => {
            let opacity = if entering {
                [(start, 0.0), (end, base_opacity)]
            } else {
                [(start, base_opacity), (end, 0.0)]
            };
            add("opacity", opacity)?;
        }
        "slide_up" | "slide_down" | "slide_left" | "slide_right" => {
            let opacity = if entering {
                [(start, 0.0), (end, base_opacity)]
            } else {
                [(start, base_opacity), (end, 0.0)]
            };
            add("opacity", opacity)?;
            match kind {
                "slide_up" => add(
                    "y",
                    if entering {
                        [(start, base_y + distance), (end, base_y)]
                    } else {
                        [(start, base_y), (end, base_y - distance)]
                    },
                )?,
                "slide_down" => add(
                    "y",
                    if entering {
                        [(start, base_y - distance), (end, base_y)]
                    } else {
                        [(start, base_y), (end, base_y + distance)]
                    },
                )?,
                "slide_left" => add(
                    "x",
                    if entering {
                        [(start, base_x + distance), (end, base_x)]
                    } else {
                        [(start, base_x), (end, base_x - distance)]
                    },
                )?,
                "slide_right" => add(
                    "x",
                    if entering {
                        [(start, base_x - distance), (end, base_x)]
                    } else {
                        [(start, base_x), (end, base_x + distance)]
                    },
                )?,
                _ => unreachable!(),
            }
        }
        "scale_in" | "scale_out" => {
            let opacity = if kind == "scale_in" || entering {
                [(start, 0.0), (end, base_opacity)]
            } else {
                [(start, base_opacity), (end, 0.0)]
            };
            add("opacity", opacity)?;
            let scale = if kind == "scale_out" || !entering {
                [(start, 1.0), (end, 0.9)]
            } else {
                [(start, 0.9), (end, 1.0)]
            };
            add("scale_x", scale)?;
            add("scale_y", scale)?;
        }
        // A stronger scale than scale_in; pair with `back_out` or `spring` easing for overshoot.
        "pop" => {
            let (opacity, scale) = if entering {
                (
                    [(start, 0.0), (end, base_opacity)],
                    [(start, 0.6), (end, 1.0)],
                )
            } else {
                (
                    [(start, base_opacity), (end, 0.0)],
                    [(start, 1.0), (end, 0.6)],
                )
            };
            add("opacity", opacity)?;
            add("scale_x", scale)?;
            add("scale_y", scale)?;
        }
        // `distance` is an angular displacement for rotate presets.
        "rotate_in" | "rotate_out" => {
            let rotate_from = entering;
            let rotation = if rotate_from {
                [(start, -angle), (end, 0.0)]
            } else {
                [(start, 0.0), (end, angle)]
            };
            let opacity = if entering {
                [(start, 0.0), (end, base_opacity)]
            } else {
                [(start, base_opacity), (end, 0.0)]
            };
            add("rotation_degrees", rotation)?;
            add("opacity", opacity)?;
        }
        "none" => {}
        other => {
            return Err(format!(
                "element `{element}` has unsupported motion kind `{other}`"
            ));
        }
    }
    Ok(())
}

fn easing_json(name: &str) -> Result<Value, String> {
    match name {
        "linear" => Ok(json!({"type": "linear"})),
        // EffectCraft's hold interpolation maps to the native scene's step easing.
        "hold" | "step" => Ok(json!({"type": "step"})),
        // The native bounce easing implements the same piecewise ease-out family
        // as motion-canvas-rs; retain the existing scene evaluator for fractional frames.
        "bounce_out" => Ok(json!({"type": "bounce"})),
        // EffectCraft's Easy side has zero speed and one-third influence; its
        // linear side retains segment speed with one-sixth influence.
        "easy_ease" => {
            Ok(json!({"type":"cubic_bezier", "x1":1.0/3.0, "y1":0.0, "x2":2.0/3.0, "y2":1.0}))
        }
        "easy_ease_in" => {
            Ok(json!({"type":"cubic_bezier", "x1":1.0/6.0, "y1":1.0/6.0, "x2":2.0/3.0, "y2":1.0}))
        }
        "easy_ease_out" => {
            Ok(json!({"type":"cubic_bezier", "x1":1.0/3.0, "y1":0.0, "x2":5.0/6.0, "y2":5.0/6.0}))
        }
        // CSS spellings use CSS control points; existing underscore presets retain their own curves.
        "ease" => Ok(json!({
            "type": "cubic_bezier", "x1": 0.25, "y1": 0.1, "x2": 0.25, "y2": 1.0
        })),
        "ease-in" => Ok(json!({
            "type": "cubic_bezier", "x1": 0.42, "y1": 0.0, "x2": 1.0, "y2": 1.0
        })),
        "ease-out" => Ok(json!({
            "type": "cubic_bezier", "x1": 0.0, "y1": 0.0, "x2": 0.58, "y2": 1.0
        })),
        "ease-in-out" => Ok(json!({
            "type": "cubic_bezier", "x1": 0.42, "y1": 0.0, "x2": 0.58, "y2": 1.0
        })),
        "ease_in" => Ok(json!({
            "type": "cubic_bezier", "x1": 0.7, "y1": 0.0, "x2": 0.84, "y2": 0.0
        })),
        "ease_out" => Ok(json!({
            "type": "cubic_bezier", "x1": 0.16, "y1": 1.0, "x2": 0.3, "y2": 1.0
        })),
        "ease_in_out" => Ok(json!({
            "type": "cubic_bezier", "x1": 0.42, "y1": 0.0, "x2": 0.58, "y2": 1.0
        })),
        "elastic_out" => Ok(json!({"type": "elastic"})),
        // Remotion's default spring configuration, over the segment's normalized time.
        "spring" => Ok(
            json!({"type":"spring", "mass":1.0, "stiffness":100.0, "damping":10.0, "initial_velocity":0.0}),
        ),
        other => {
            // The easings.net cubic-bezier forms of the named Penner curves.
            const PENNER: [(&str, [f64; 4]); 24] = [
                ("sine_in", [0.12, 0.0, 0.39, 0.0]),
                ("sine_out", [0.61, 1.0, 0.88, 1.0]),
                ("sine_in_out", [0.37, 0.0, 0.63, 1.0]),
                ("quad_in", [0.11, 0.0, 0.5, 0.0]),
                ("quad_out", [0.5, 1.0, 0.89, 1.0]),
                ("quad_in_out", [0.45, 0.0, 0.55, 1.0]),
                ("cubic_in", [0.32, 0.0, 0.67, 0.0]),
                ("cubic_out", [0.33, 1.0, 0.68, 1.0]),
                ("cubic_in_out", [0.65, 0.0, 0.35, 1.0]),
                ("quart_in", [0.5, 0.0, 0.75, 0.0]),
                ("quart_out", [0.25, 1.0, 0.5, 1.0]),
                ("quart_in_out", [0.76, 0.0, 0.24, 1.0]),
                ("quint_in", [0.64, 0.0, 0.78, 0.0]),
                ("quint_out", [0.22, 1.0, 0.36, 1.0]),
                ("quint_in_out", [0.83, 0.0, 0.17, 1.0]),
                ("expo_in", [0.7, 0.0, 0.84, 0.0]),
                ("expo_out", [0.16, 1.0, 0.3, 1.0]),
                ("expo_in_out", [0.87, 0.0, 0.13, 1.0]),
                ("circ_in", [0.55, 0.0, 1.0, 0.45]),
                ("circ_out", [0.0, 0.55, 0.45, 1.0]),
                ("circ_in_out", [0.85, 0.0, 0.15, 1.0]),
                ("back_in", [0.36, 0.0, 0.66, -0.56]),
                ("back_out", [0.34, 1.56, 0.64, 1.0]),
                ("back_in_out", [0.68, -0.6, 0.32, 1.6]),
            ];
            if let Some((_, [x1, y1, x2, y2])) = PENNER.iter().find(|(name, _)| *name == other) {
                return Ok(json!({"type":"cubic_bezier", "x1":x1, "y1":y1, "x2":x2, "y2":y2}));
            }
            if let Some(parameters) = other
                .strip_prefix("spring(")
                .and_then(|s| s.strip_suffix(')'))
            {
                let values: Vec<f64> = parameters
                    .split(',')
                    .map(|part| part.trim().parse::<f64>())
                    .collect::<Result<_, _>>()
                    .map_err(|_| "invalid spring parameters")?;
                let [mass, stiffness, damping] = values[..] else {
                    return Err("spring requires mass, stiffness and damping".into());
                };
                // Scene validation rejects non-finite or non-positive values.
                return Ok(
                    json!({"type":"spring", "mass":mass, "stiffness":stiffness, "damping":damping, "initial_velocity":0.0}),
                );
            }
            if let Some(parameters) = other
                .strip_prefix("temporal-bezier(")
                .and_then(|s| s.strip_suffix(')'))
            {
                let values: Vec<f64> = parameters
                    .split(',')
                    .map(|part| part.trim().parse::<f64>())
                    .collect::<Result<_, _>>()
                    .map_err(|_| "invalid temporal-bezier parameters")?;
                if values.len() != 4
                    || values.iter().any(|value| !value.is_finite())
                    || !(0.0..=1.0).contains(&values[1])
                    || !(0.0..=1.0).contains(&values[3])
                {
                    return Err(
                        "temporal-bezier requires four finite parameters and influences in [0,1]"
                            .into(),
                    );
                }
                // EffectCraft normalizes speed by segment duration and value delta before building handles.
                let (out_speed, out_influence, in_speed, in_influence) =
                    (values[0], values[1], values[2], values[3]);
                let (y1, y2) = (out_speed * out_influence, 1.0 - in_speed * in_influence);
                if !y1.is_finite() || !y2.is_finite() {
                    return Err("temporal-bezier controls overflow".into());
                }
                return Ok(
                    json!({"type":"cubic_bezier", "x1":out_influence, "y1":y1, "x2":1.0 - in_influence, "y2":y2}),
                );
            }
            if let Some(controls) = other
                .strip_prefix("cubic-bezier(")
                .and_then(|s| s.strip_suffix(')'))
            {
                let values: Vec<f64> = controls
                    .split(',')
                    .map(|part| part.trim().parse::<f64>())
                    .collect::<Result<_, _>>()
                    .map_err(|_| "invalid cubic-bezier controls")?;
                if values.len() != 4
                    || values.iter().any(|value| !value.is_finite())
                    || !(0.0..=1.0).contains(&values[0])
                    || !(0.0..=1.0).contains(&values[2])
                {
                    return Err(
                        "cubic-bezier requires four finite controls with x controls in [0,1]"
                            .into(),
                    );
                }
                // Keep the existing native easing evaluator and scene validation as the source of truth.
                return Ok(
                    json!({"type":"cubic_bezier", "x1":values[0], "y1":values[1], "x2":values[2], "y2":values[3]}),
                );
            }
            Err(format!(
                "unknown easing `{other}` (linear/step/hold/bounce_out/elastic_out/spring/spring(mass,stiffness,damping)/sine|quad|cubic|quart|quint|expo|circ|back + _in|_out|_in_out/ease/ease-in/ease-out/ease-in-out/ease_in/ease_out/ease_in_out/cubic-bezier(...)/temporal-bezier(...))"
            ))
        }
    }
}

fn lint(
    composition: &Composition,
    starts: &[(u32, u32)],
    background: &[f32; 4],
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let width = f64::from(composition.width);
    let height = f64::from(composition.height);
    for (index, scene) in composition.scenes.iter().enumerate() {
        let (_, scene_end) = starts[index];
        if scene.elements.is_empty() && scene.captions.is_empty() {
            diagnostics.push(Diagnostic {
                severity: "warning".into(),
                code: "empty_scene".into(),
                message: format!("scene `{}` has no visible elements", scene.id),
            });
        }
        for bounds in &scene.layout_bounds {
            if bounds[0] < 0.0 || bounds[1] < 0.0 || bounds[2] > width || bounds[3] > height {
                diagnostics.push(Diagnostic {
                    severity: "warning".into(),
                    code: "stack_overflow".into(),
                    message: format!("stack in scene `{}` exceeds the canvas", scene.id),
                });
            }
        }
        let mut effective_bg = *background;
        for element in &scene.elements {
            let [ex, ey] = element.position();
            if element.kind == "rect"
                && element.gradient.is_none()
                && element.opacity >= 0.85
                && element.start_frame.unwrap_or(0) == 0
                && element.width.is_some_and(|w| f64::from(w) >= width * 0.85)
                && element
                    .height
                    .is_some_and(|h| f64::from(h) >= height * 0.85)
                && ex <= width * 0.08
                && ey <= height * 0.08
                && let Ok(rect_col) = resolve_element_color(element, &composition.theme)
                && rect_col[3] >= 0.85
            {
                effective_bg = rect_col;
            }
            let shown = element.opacity > 0.0
                || element.animate.iter().any(|track| {
                    track.property == "opacity" && (track.from > 0.0 || track.to > 0.0)
                })
                || element.keyframes.iter().any(|track| {
                    track.property == "opacity"
                        && track.points.iter().any(|point| point.value > 0.0)
                });
            if !shown
                || element.kind == "text"
                    && element
                        .text
                        .as_deref()
                        .is_some_and(|text| text.trim().is_empty())
            {
                diagnostics.push(Diagnostic {
                    severity: "warning".into(),
                    code: "never_visible".into(),
                    message: format!(
                        "element `{}` has zero opacity or blank text for its whole window",
                        element.id
                    ),
                });
            }
            if let Some(enter) = element.enter.as_ref().filter(|enter| enter.kind != "none") {
                // A longer entrance is a compile error; this one only reaches rest as the window closes.
                let start = element.start_frame.unwrap_or(0);
                let window = element
                    .end_frame
                    .unwrap_or(scene.duration_frames)
                    .saturating_sub(start);
                let boundary = if start == 0 {
                    incoming_transition_delay(transition_frames(scene))
                } else {
                    0
                };
                if boundary
                    .saturating_add(enter.delay_frames)
                    .saturating_add(enter.duration_frames)
                    >= window
                {
                    diagnostics.push(Diagnostic {
                        severity: "warning".into(),
                        code: "entrance_fills_window".into(),
                        message: format!("element `{}` entrance lasts its whole visibility window, so it is never seen at rest", element.id),
                    });
                }
            }
            let [x, y] = element.position();
            if x < 0.0 || y < 0.0 || x >= width || y >= height {
                diagnostics.push(Diagnostic {
                    severity: "warning".into(),
                    code: "off_canvas".into(),
                    message: format!(
                        "element `{}` origin ({}, {}) is outside the {}x{} canvas",
                        element.id, x, y, composition.width, composition.height
                    ),
                });
            }
            if element.kind == "text" {
                if element.size.is_some_and(|size| f64::from(size) > height) {
                    diagnostics.push(Diagnostic {
                        severity: "warning".into(),
                        code: "text_too_large".into(),
                        message: format!("text `{}` is taller than the canvas", element.id),
                    });
                }
                if element
                    .max_width
                    .is_some_and(|max_width| f64::from(max_width) > width)
                {
                    diagnostics.push(Diagnostic {
                        severity: "warning".into(),
                        code: "text_width".into(),
                        message: format!("text `{}` max_width exceeds the canvas", element.id),
                    });
                }
                if element.gradient.is_some() {
                    // Solid-tint contrast cannot establish the contrast of a changing gradient.
                    diagnostics.push(Diagnostic {
                        severity: "warning".into(),
                        code: "gradient_text_contrast_unchecked".into(),
                        message: format!(
                            "text `{}` gradient contrast requires visual review",
                            element.id
                        ),
                    });
                } else if let Ok(color) = resolve_element_color(element, &composition.theme) {
                    let ratio = contrast_ratio(color, effective_bg);
                    if ratio < 3.0 {
                        diagnostics.push(Diagnostic {
                            severity: "warning".into(),
                            code: "low_text_contrast".into(),
                            message: format!(
                                "text `{}` contrast ratio {ratio:.2} is below 3.0",
                                element.id
                            ),
                        });
                    }
                }
            }
            if element.kind == "rect"
                && (element.width.is_some_and(|value| value > width as f32)
                    || element.height.is_some_and(|value| value > height as f32))
            {
                diagnostics.push(Diagnostic {
                    severity: "warning".into(),
                    code: "oversized_rect".into(),
                    message: format!("rect `{}` exceeds the canvas", element.id),
                });
            }
        }
        for caption in &scene.captions {
            if scene_end < starts[index].0 + caption.end_frame {
                diagnostics.push(Diagnostic {
                    severity: "warning".into(),
                    code: "caption_overflow".into(),
                    message: format!("caption in `{}` exceeds the scene", scene.id),
                });
            }
        }
    }
    authoring_blocks::check_component_rig_bounds(composition, &mut diagnostics);
    authoring_blocks::check_nested_visibility(composition, &mut diagnostics);
    diagnostics
}

fn contrast_ratio(first: [f32; 4], second: [f32; 4]) -> f64 {
    let first = relative_luminance(first);
    let second = relative_luminance(second);
    let (light, dark) = if first > second {
        (first, second)
    } else {
        (second, first)
    };
    (light + 0.05) / (dark + 0.05)
}

fn relative_luminance(color: [f32; 4]) -> f64 {
    let channel = |value: f32| {
        let value = f64::from(value);
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(color[0]) + 0.7152 * channel(color[1]) + 0.0722 * channel(color[2])
}

/// Compile a motion file using the scene version required by its emitted layers and transforms.
pub fn compile_file(input: &Path, output: &Path) -> Result<Value, String> {
    compile_file_with_variables(input, output, None)
}

/// Compile using an optional JSON object of declared CLI variable overrides.
pub fn compile_file_with_variables(
    input: &Path,
    output: &Path,
    variables: Option<&Path>,
) -> Result<Value, String> {
    compile_file_with_options(input, output, variables, None)
}

/// Compile using optional CLI variable overrides and an optional non-destructive overrides file.
pub fn compile_file_with_options(
    input: &Path,
    output: &Path,
    variables: Option<&Path>,
    explicit_overrides: Option<&Path>,
) -> Result<Value, String> {
    let base = parent_or_current(input);
    let output_root = parent_or_current(output);
    let prepared = load_cli_composition(input, variables, explicit_overrides, output_root)?;
    let (document, summary) = compile_prepared_cli(&prepared, base, output_root)?;
    let bytes = serde_json::to_vec_pretty(&document)
        .map_err(|error| format!("cannot encode scene: {error}"))?;
    fs::write(output, bytes)
        .map_err(|error| format!("cannot write {}: {error}", output.display()))?;
    Ok(json!({"summary": summary, "scene": output}))
}

/// A separately compiled scene and its incoming two-source shader transition.
pub struct TimelineScene {
    pub document: Value,
    /// First frame of the scene document played by the shader timeline.
    pub source_start_frame: u64,
    pub duration_frames: u32,
    pub transition: Option<TimelineBoundary>,
}

pub struct TimelineBoundary {
    pub frames: u32,
    pub shader: String,
    pub ease: Option<String>,
    pub accent: Option<String>,
}

pub struct TimelineBuild {
    pub scenes: Vec<TimelineScene>,
    pub audio_document: Option<Value>,
    pub analysis_source: Option<String>,
    pub reserved_asset_paths: Vec<String>,
}

// Reactive specialization duplicates composition definitions, so every copied
// signal binding must retain the source binding's coverage identity.
fn select_timeline_signals(
    graph: &signals::SignalGraph,
    scene: &Value,
    variants: &BTreeMap<String, String>,
) -> Result<(signals::SignalGraph, Vec<usize>), String> {
    let mut expanded = graph.clone();
    expanded.bindings.clear();
    let mut origins = Vec::new();
    for (index, binding) in graph.bindings.iter().enumerate() {
        let mut add = |binding: signals::Binding| -> Result<(), String> {
            if expanded.bindings.len() >= 4096 {
                return Err("expanded signal binding count exceeds its limit".into());
            }
            expanded.bindings.push(binding);
            origins.push(index);
            Ok(())
        };
        add(binding.clone())?;
        if let Some(original) = binding
            .composition
            .as_deref()
            .and_then(|scope| scope.strip_prefix("motion-component-"))
        {
            for (variant, _) in variants
                .iter()
                .filter(|(_, source)| source.as_str() == original)
            {
                let mut copy = binding.clone();
                copy.composition = Some(format!("motion-component-{variant}"));
                add(copy)?;
            }
        }
    }
    let (selected, expanded_indices) = signals::select_for_scene(&expanded, scene);
    let source_indices = expanded_indices
        .into_iter()
        .map(|index| origins[index])
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    Ok((selected, source_indices))
}

/// Compile independent scene-local visuals for the CLI's version-3 shader timeline.
pub fn compile_timeline_with_variables(
    input: &Path,
    overrides: Option<&Path>,
) -> Result<TimelineBuild, String> {
    let CliInput {
        composition,
        signals,
        variables,
        component_contexts,
        pre_diagnostics: _,
    } = load_cli_composition(input, overrides, None, parent_or_current(input))?;
    if composition.format_version != FORMAT_VERSION {
        return Err("unsupported motion format version".into());
    }
    if composition.scenes.is_empty() || composition.scenes.len() > 64 {
        return Err("shader timeline needs 1..=64 scenes".into());
    }
    let has_component_reactive = composition
        .components
        .iter()
        .flat_map(|component| &component.elements)
        .any(|element| element.reactive.is_some());
    // Keep the existing compilation path unchanged when no component needs specialization.
    let component_graph = if has_component_reactive {
        Some(component_reactive::Graph::new(&composition)?)
    } else {
        None
    };
    let has_reactive = composition.scenes.iter().any(|scene| {
        scene
            .elements
            .iter()
            .any(|element| element.reactive.is_some())
            || component_graph
                .as_ref()
                .is_some_and(|graph| graph.scene_uses_audio(scene))
    });
    let link_count = composition.linked_audio_tracks.as_ref().map_or(0, Vec::len);
    if link_count > 0 && composition.audio_timeline.is_none() {
        return Err("linked audio requires an audio_timeline with declared assets".into());
    }
    // Check aggregate work before cloning the composition for each scene.
    let base_count = composition
        .audio_timeline
        .as_ref()
        .map_or(0, |audio| audio.tracks.len());
    let total = base_count
        .checked_add(link_count)
        .ok_or("audio track count overflow")?;
    if total > rve_scene::ResourceLimits::default().max_audio_tracks {
        return Err("audio exceeds the scene audio track budget".into());
    }
    let analysis_path = if has_reactive {
        Some(
            composition
                .audio
                .as_ref()
                .ok_or("audio-reactive elements require `audio.path`")?
                .path
                .clone(),
        )
    } else {
        None
    };
    // Check all specialized clones and envelope sizes before capturing any audio.
    if let Some(graph) = &component_graph {
        for scene in &composition.scenes {
            graph.preflight(scene)?;
        }
    } else {
        for scene in &composition.scenes {
            component_reactive::preflight_scene(&composition, scene)?;
        }
    }
    let mut analysis = default_analysis_budget();
    let reserved_asset_paths = std::iter::once(composition.font.path.clone())
        .chain(composition.fonts.values().map(|font| font.path.clone()))
        .chain(composition.assets.iter().map(|asset| asset.path.clone()))
        .chain(
            composition
                .audio_timeline
                .iter()
                .flat_map(|audio| audio.assets.iter().map(|asset| asset.path.clone())),
        )
        .chain(analysis_path.iter().cloned())
        .collect();
    // Root camera and rig tracks use the assembled timeline clock. Keep that
    // clock in each generated document and play just its scene window.
    let global_clock = composition.rig.as_ref().is_some_and(|rig| {
        rig.playback
            .poses
            .iter()
            .chain(&rig.playback.expressions)
            .any(|key| key.frame > 0)
            || rig
                .expressions
                .iter()
                .any(|expression| !expression.parts.is_empty())
    }) || composition
        .camera
        .as_ref()
        .is_some_and(|camera| !camera.keyframes.is_empty());
    let global_starts = if global_clock {
        Some(scene_starts(&composition)?)
    } else {
        None
    };
    let global_duration = global_starts
        .as_ref()
        .and_then(|starts| starts.last())
        .map(|(_, end)| *end)
        .unwrap_or(0);
    if let Some(rig) = &composition.rig {
        let mut layer_ids = BTreeSet::new();
        for scene in &composition.scenes {
            layer_ids.extend(scene.elements.iter().map(|element| element.id.clone()));
            for (index, caption) in scene.captions.iter().enumerate() {
                let id = format!("{}-caption-{index}", scene.id);
                if caption.words.is_empty() {
                    layer_ids.insert(id);
                } else {
                    layer_ids.extend((0..caption.words.len()).map(|word| format!("{id}-w{word}")));
                }
            }
        }
        for expression in &rig.expressions {
            for part in &expression.parts {
                if !layer_ids.contains(&part.layer) {
                    return Err(format!(
                        "rig expression references unknown layer `{}`",
                        part.layer
                    ));
                }
            }
        }
    }
    let mut scenes = Vec::with_capacity(composition.scenes.len());
    let mut scene_variants = Vec::with_capacity(composition.scenes.len());
    let mut starts: Vec<(u64, u64)> = Vec::with_capacity(composition.scenes.len());
    let mut total_bytes = 0_usize;
    for (index, source) in composition.scenes.iter().enumerate() {
        if source.duration_frames == 0 {
            return Err(format!("scene `{}` duration is zero", source.id));
        }
        let frames = transition_frames(source);
        let transition = if index == 0 {
            if frames != 0 || source.transition.is_some() {
                return Err("first scene cannot have an incoming transition".into());
            }
            None
        } else if frames == 0 {
            if source.transition.is_some() {
                return Err("shader transition frames must be positive; omit it for a cut".into());
            }
            None
        } else {
            let spec = source.transition.as_ref();
            let kind = spec.map_or("crossfade", |value| value.kind.as_str());
            if !matches!(
                kind,
                "flash-through-white"
                    | "chromatic-split"
                    | "whip-pan"
                    | "cinematic-zoom"
                    | "gravitational-lens"
                    | "sdf-iris"
                    | "ripple-waves"
                    | "light-leak"
                    | "crossfade"
                    | "ridged-burn"
                    | "swirl-vortex"
            ) {
                return Err(format!("unsupported shader transition `{kind}`"));
            }
            if frames > composition.scenes[index - 1].duration_frames
                || frames > source.duration_frames
            {
                return Err("shader transition frames must fit both scenes".into());
            }
            // Emit an explicit shader so existing v3 timeline consumers keep their defaults.
            Some(TimelineBoundary {
                frames,
                shader: kind.to_owned(),
                ease: spec.and_then(|value| value.ease.clone()),
                accent: spec.and_then(|value| value.accent.clone()),
            })
        };
        let start = if index == 0 {
            0
        } else {
            starts[index - 1]
                .1
                .checked_sub(u64::from(frames))
                .ok_or("timeline underflow")?
        };
        if index >= 2 && start < starts[index - 2].1 {
            return Err("three-scene overlaps are not supported".into());
        }
        let end = start
            .checked_add(u64::from(source.duration_frames))
            .ok_or("timeline duration overflow")?;
        starts.push((start, end));
        let mut isolated = composition.clone();
        let mut scene = source.clone();
        // Shader composition happens between complete scenes, so omit automatic per-layer transition tracks.
        scene.transition_frames = 0;
        scene.transition = None;
        isolated.scenes = vec![scene];
        // The global timeline is emitted once, never cloned into individual clips.
        isolated.audio_timeline = None;
        isolated.linked_audio_tracks = None;
        let reactive_count = source
            .elements
            .iter()
            .filter(|element| element.reactive.is_some())
            .count();
        let rms = if reactive_count > 0 {
            // Each reactive element emits one keyframe per scene frame, before other tracks.
            if (source.duration_frames as usize)
                .checked_mul(reactive_count)
                .is_none_or(|count| count > rve_scene::ResourceLimits::default().max_keyframes)
            {
                return Err("reactive keyframes exceed scene resource limit".into());
            }
            Some(analysis.window(
                parent_or_current(input),
                analysis_path.as_deref().ok_or("missing analysis audio")?,
                composition.fps,
                start,
                source.duration_frames,
            )?)
        } else {
            None
        };
        let specialized = component_graph
            .as_ref()
            .map(|graph| {
                graph.specialize(
                    &mut isolated,
                    &mut analysis,
                    parent_or_current(input),
                    analysis_path.as_deref(),
                    start,
                )
            })
            .transpose()?;
        let component_rms = specialized.as_ref().map(|value| &value.envelopes);
        let mut rms = rms;
        if global_clock {
            let (window_start, window_end) = global_starts.as_ref().unwrap()[index];
            let source_scene = isolated.scenes.pop().ok_or("missing isolated scene")?;
            if let Some(rig) = &mut isolated.rig {
                let mut layer_ids: BTreeSet<String> = source_scene
                    .elements
                    .iter()
                    .map(|element| element.id.clone())
                    .collect();
                for (caption_index, caption) in source_scene.captions.iter().enumerate() {
                    let id = format!("{}-caption-{caption_index}", source_scene.id);
                    if caption.words.is_empty() {
                        layer_ids.insert(id);
                    } else {
                        layer_ids
                            .extend((0..caption.words.len()).map(|word| format!("{id}-w{word}")));
                    }
                }
                // Preserve named states and interpolation, removing only parts
                // owned by a different scene in this isolated document.
                for expression in &mut rig.expressions {
                    expression
                        .parts
                        .retain(|part| layer_ids.contains(&part.layer));
                }
            }
            let blank = |id: &str, duration_frames| Scene {
                id: id.into(),
                duration_frames,
                transition_frames: 0,
                transition: None,
                elements: Vec::new(),
                captions: Vec::new(),
                stagger_frames: 0,
                chains: Vec::new(),
                stacks: Vec::new(),
                flow: None,
                layout_bounds: Vec::new(),
                exit_stagger_frames: 0,
                exit_chains: Vec::new(),
            };
            // The authored scene can legitimately use either internal name.
            let preroll_id = if source_scene.id == "timeline-preroll" {
                "timeline-preroll-internal"
            } else {
                "timeline-preroll"
            };
            let postroll_id = if source_scene.id == "timeline-postroll" {
                "timeline-postroll-internal"
            } else {
                "timeline-postroll"
            };
            if window_start > 0 {
                isolated.scenes.push(blank(preroll_id, window_start));
            }
            isolated.scenes.push(source_scene);
            if window_end < global_duration {
                isolated
                    .scenes
                    .push(blank(postroll_id, global_duration - window_end));
            }
            if let Some(envelope) = rms.take() {
                if global_duration as usize > rve_scene::ResourceLimits::default().max_keyframes {
                    return Err(
                        "global-clock reactive analysis exceeds scene resource limit".into(),
                    );
                }
                let mut padded = Vec::new();
                padded
                    .try_reserve_exact(window_start as usize + envelope.len())
                    .map_err(|_| "cannot allocate global reactive envelope")?;
                padded.resize(window_start as usize, 0.0);
                padded.extend(envelope.iter().copied());
                rms = Some(std::sync::Arc::new(padded));
            }
        }
        let (document, _) = compile_cli_with_roots_and_rms(
            &isolated,
            parent_or_current(input),
            parent_or_current(input),
            rms.as_ref().map(|values| values.as_slice()),
            component_rms,
        )?;
        validate_cli_scene(&document)?;
        let size = bounded_json_bytes(&document, false, 16 * 1024 * 1024)?.len();
        total_bytes = total_bytes
            .checked_add(size)
            .ok_or("compiled scene bytes overflow")?;
        if total_bytes > 64 * 1024 * 1024 {
            return Err("compiled scene documents exceed 64 MiB".into());
        }
        scenes.push(TimelineScene {
            document,
            source_start_frame: if global_clock { start } else { 0 },
            duration_frames: source.duration_frames,
            transition,
        });
        scene_variants.push(specialized.map_or_else(BTreeMap::new, |value| value.variants));
    }
    if let Some(graph) = &signals {
        let mut coverage = vec![0_usize; graph.bindings.len()];
        for (index, scene) in scenes.iter_mut().enumerate() {
            let old_bytes = bounded_json_bytes(&scene.document, false, 16 * 1024 * 1024)?.len();
            let (selected, indices) =
                select_timeline_signals(graph, &scene.document, &scene_variants[index])?;
            for binding in indices {
                coverage[binding] += 1;
                if coverage[binding] > 1 && graph.bindings[binding].composition.is_none() {
                    return Err(format!(
                        "signal root binding {binding} is ambiguous across timeline scenes"
                    ));
                }
            }
            // Definitions retain local clocks; root signals use the assembled timeline's origin.
            let mut contexts = component_contexts.clone();
            for (variant, source) in &scene_variants[index] {
                let context = component_contexts
                    .get(source)
                    .ok_or("missing reactive source component context")?
                    .clone();
                if contexts.insert(variant.clone(), context).is_some() {
                    return Err("reactive component context collision".into());
                }
            }
            signals::apply_with_offset_and_contexts(
                &mut scene.document,
                &selected,
                &variables,
                if global_clock { 0 } else { starts[index].0 },
                &contexts,
            )?;
            let new_bytes = bounded_json_bytes(&scene.document, false, 16 * 1024 * 1024)?.len();
            total_bytes = total_bytes
                .checked_sub(old_bytes)
                .and_then(|bytes| bytes.checked_add(new_bytes))
                .ok_or("compiled signal scene byte accounting overflow")?;
            if total_bytes > 64 * 1024 * 1024 {
                return Err("compiled signal scene documents exceed 64 MiB".into());
            }
        }
        if let Some(index) = coverage.iter().position(|count| *count == 0) {
            return Err(format!(
                "signal binding {index} does not match any timeline layer"
            ));
        }
    }
    let linked_audio = if let Some(links) = composition
        .linked_audio_tracks
        .as_ref()
        .filter(|links| !links.is_empty())
    {
        let duration = u32::try_from(starts.last().ok_or("no scenes")?.1)
            .map_err(|_| "timeline duration exceeds motion scene range")?;
        let absolute_starts = starts
            .iter()
            .map(|(start, end)| {
                Ok((
                    u32::try_from(*start).map_err(|_| "timeline start overflow")?,
                    u32::try_from(*end).map_err(|_| "timeline end overflow")?,
                ))
            })
            .collect::<Result<Vec<_>, &str>>()?;
        let mut link_layers = Vec::new();
        let roots: BTreeSet<&str> = links
            .iter()
            .map(|link| link.instance_path.first().unwrap_or(&link.clip).as_str())
            .collect();
        for id in &roots {
            // A root ID must identify one authored scene before its local clock can be translated.
            if composition
                .scenes
                .iter()
                .flat_map(|scene| &scene.elements)
                .filter(|element| element.id == *id)
                .count()
                > 1
            {
                return Err(format!(
                    "linked audio root `{id}` is ambiguous across scenes"
                ));
            }
        }
        for (index, scene) in scenes.iter().enumerate() {
            let layers = scene.document["layers"]
                .as_array()
                .ok_or("compiled scene missing layers")?;
            for layer in layers.iter().filter(|layer| {
                layer["id"].as_str().is_some_and(|id| {
                    roots.contains(id)
                        && composition.scenes[index]
                            .elements
                            .iter()
                            .any(|element| element.id == id)
                })
            }) {
                let start = layer["start_frame"]
                    .as_u64()
                    .ok_or("linked layer missing start")?
                    .checked_add(starts[index].0)
                    .ok_or("linked layer start overflow")?;
                let end = layer["end_frame"]
                    .as_u64()
                    .ok_or("linked layer missing end")?
                    .checked_add(starts[index].0)
                    .ok_or("linked layer end overflow")?;
                let mut translated = json!({"id":layer["id"],"start_frame":start,"end_frame":end,
                    "content":{"type":layer["content"]["type"]}});
                if let Some(clock) = layer.get("clip_clock") {
                    translated["clip_clock"] = clock.clone();
                }
                link_layers.push(translated);
            }
        }
        audio_links::resolve(&composition, &link_layers, duration, &absolute_starts)?
    } else {
        None
    };
    let output_audio = linked_audio
        .as_ref()
        .or(composition.audio_timeline.as_ref());
    let audio_document = if let Some(audio) = output_audio {
        let duration = u32::try_from(starts.last().ok_or("no scenes")?.1)
            .map_err(|_| "timeline duration exceeds motion scene range")?;
        // Reuse the validated canvas contract without inventing a visible placeholder layer.
        let mut document = scenes.first().ok_or("no scenes")?.document.clone();
        let object = document.as_object_mut().ok_or("invalid compiled scene")?;
        object.remove("assets");
        object.remove("compositions");
        object.insert("layers".into(), json!([]));
        object.insert("duration_frames".into(), json!(duration));
        object.insert("audio".into(), json!(audio));
        // The aggregate audio carrier is independently validated before publication.
        validate_cli_scene(&document)?;
        let bytes = bounded_json_bytes(&document, false, 16 * 1024 * 1024)?.len();
        total_bytes = total_bytes
            .checked_add(bytes)
            .ok_or("compiled scene bytes overflow")?;
        if total_bytes > 64 * 1024 * 1024 {
            return Err("compiled scene documents exceed 64 MiB".into());
        }
        Some(document)
    } else {
        None
    };
    Ok(TimelineBuild {
        scenes,
        audio_document,
        analysis_source: analysis_path,
        reserved_asset_paths,
    })
}

/// Compile a composition file and return its summary without writing a scene.
pub fn inspect_file(input: &Path) -> Result<Value, String> {
    inspect_file_with_variables(input, None)
}

/// Inspect the same resolved CLI composition that will be compiled.
pub fn inspect_file_with_variables(
    input: &Path,
    overrides: Option<&Path>,
) -> Result<Value, String> {
    inspect_file_with_variables_and_output(input, overrides, None)
}

/// Inspect using the asset root of an optional prospective output, without writing it.
pub fn inspect_file_with_variables_and_output(
    input: &Path,
    variables: Option<&Path>,
    output: Option<&Path>,
) -> Result<Value, String> {
    inspect_file_with_options(input, variables, output, None)
}

/// Inspect using optional variable overrides, prospective output root, and non-destructive overrides file.
pub fn inspect_file_with_options(
    input: &Path,
    variables: Option<&Path>,
    output: Option<&Path>,
    explicit_overrides: Option<&Path>,
) -> Result<Value, String> {
    let base = parent_or_current(input);
    // Audio still resolves from the input; fitted visual assets use the output root.
    let output_root = output.map_or(base, parent_or_current);
    let prepared = load_cli_composition(input, variables, explicit_overrides, output_root)?;
    let (document, summary) = compile_prepared_cli(&prepared, base, output_root)?;
    let scene_bytes = serde_json::to_vec_pretty(&document)
        .map_err(|error| error.to_string())?
        .len();
    Ok(json!({"summary": summary, "scene_bytes": scene_bytes}))
}

fn parent_or_current(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn load_cli_composition(
    input: &Path,
    variables: Option<&Path>,
    explicit_overrides: Option<&Path>,
    asset_root: &Path,
) -> Result<CliInput, String> {
    // Signals and component expansion share the CLI's bounded source admission.
    let bytes = rve_project::read_bounded_file(input, MAX_MOTION_INPUT_BYTES as u64)
        .map_err(|error| format!("cannot read {}: {error}", input.display()))?;
    let document: Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("invalid motion composition {}: {error}", input.display()))?;
    let mut values = serde_json::Map::new();
    if let Some(path) = variables {
        // Bound override input before JSON parsing, including files that grow while read.
        #[cfg(unix)]
        let file = {
            // Open nonblocking before checking the handle so FIFOs cannot hang the CLI.
            let flags = nix::fcntl::OFlag::O_RDONLY
                | nix::fcntl::OFlag::O_NONBLOCK
                | nix::fcntl::OFlag::O_CLOEXEC;
            #[cfg(not(target_os = "redox"))]
            let flags = flags | nix::fcntl::OFlag::O_NOCTTY;
            fs::File::from(
                nix::fcntl::open(path, flags, nix::sys::stat::Mode::empty())
                    .map_err(|error| format!("cannot open {}: {error}", path.display()))?,
            )
        };
        #[cfg(not(unix))]
        let file = fs::File::open(path)
            .map_err(|error| format!("cannot open {}: {error}", path.display()))?;
        let metadata = file
            .metadata()
            .map_err(|error| format!("cannot inspect {}: {error}", path.display()))?;
        if !metadata.is_file() || metadata.len() > 1_048_576 {
            return Err("variable override input must be a regular file of at most 1 MiB".into());
        }
        let mut bytes = Vec::new();
        file.take(1_048_577)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        if bytes.len() > 1_048_576 {
            return Err("variable override file exceeds 1 MiB".into());
        }
        values = serde_json::from_slice(&bytes)
            .map_err(|error| format!("variable overrides must be a JSON object: {error}"))?;
    }
    preprocess_cli_document(
        document,
        parent_or_current(input),
        asset_root,
        &values,
        explicit_overrides,
    )
    .map_err(|error| format!("invalid motion composition {}: {error}", input.display()))
}

fn preprocess_cli_document(
    document: Value,
    base: &Path,
    asset_root: &Path,
    values: &serde_json::Map<String, Value>,
    explicit_overrides: Option<&Path>,
) -> Result<CliInput, String> {
    let document = visual_blocks::apply_brand_file(document, base)?;
    let mut document = component_files::load(document, base)?;
    let doc_overrides_rel = overrides::take_overrides_file(&mut document)?;
    // The graph is CLI authoring data; it never becomes a new field in the frozen agent schema.
    let graph = document
        .as_object_mut()
        .ok_or("motion composition must be a JSON object")?
        .remove("signals")
        .map(serde_json::from_value::<signals::SignalGraph>)
        .transpose()
        .map_err(|error| format!("invalid signals: {error}"))?;
    let (resolved, variables) = variables::resolve_with_values(document, values)?;
    let (expanded, component_contexts) = component_params::expand_with_contexts(resolved)?;
    let graph = graph
        .as_ref()
        .map(|graph| signals::remap_scopes(graph, &component_contexts))
        .transpose()?;
    let mut expanded = expanded;
    let mut pre_diagnostics = overrides::apply(
        &mut expanded,
        base,
        doc_overrides_rel.as_deref(),
        explicit_overrides,
    )?;
    resolve_motion_tokens(&mut expanded)?;
    data_blocks::apply_beat_sync(&mut expanded, base)?;
    data_blocks::apply_secondary_physics(&mut expanded)?;
    visual_blocks::resolve_named_events_and_auto_duration(&mut expanded, base)?;
    pre_diagnostics.extend(authoring_blocks::expand_authoring_helpers(
        &mut expanded,
        base,
    )?);
    visual_blocks::expand(&mut expanded, base)?;
    visual_blocks::apply_scene_helpers(&mut expanded)?;
    notation_nodes::apply(&mut expanded, asset_root)?;
    model3d_blocks::apply(&mut expanded, base, asset_root)?;
    procedural3d_blocks::apply(&mut expanded, base, asset_root)?;
    // Check authored coordinates before serde supplies zero for an omitted stack origin.
    for owner in ["scenes", "components"].iter().flat_map(|key| {
        expanded
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
    }) {
        for stack in owner
            .get("stacks")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            for axis in ["x", "y"] {
                if stack.get(axis).is_some()
                    && stack["place"].get(axis).is_some_and(|v| !v.is_null())
                {
                    return Err(format!(
                        "stack sets both {axis} and place.{axis}; remove one"
                    ));
                }
            }
        }
    }
    let mut composition: Composition = serde_json::from_value(expanded)
        .map_err(|error| format!("invalid motion composition: {error}"))?;
    apply_stagger(&mut composition)?;
    apply_chains(&mut composition)?;
    apply_exit_order(&mut composition)?;
    apply_stacks(&mut composition, asset_root)?;
    for scene in &mut composition.scenes {
        let Some(flow) = scene.flow.take() else {
            continue;
        };
        let existing: BTreeSet<String> =
            scene.elements.iter().map(|item| item.id.clone()).collect();
        flow::apply(scene, &flow)?;
        if let Some(graph) = &graph {
            for binding in graph
                .bindings
                .iter()
                .filter(|binding| binding.composition.is_none())
            {
                let prefix = format!("{}-flow-", binding.layer);
                if existing.contains(&binding.layer)
                    && scene.elements.iter().any(|item| {
                        !existing.contains(&item.id)
                            && item.id.strip_prefix(&prefix).is_some_and(|suffix| {
                                !suffix.is_empty()
                                    && suffix.bytes().all(|byte| byte.is_ascii_digit())
                            })
                    })
                {
                    return Err(format!(
                        "flow duplicates signal target `{}`; bind each play explicitly",
                        binding.layer
                    ));
                }
            }
        }
    }
    apply_counters(&mut composition)?;
    apply_repeats(&mut composition)?;
    Ok(CliInput {
        composition,
        signals: graph,
        variables,
        component_contexts,
        pre_diagnostics,
    })
}

pub fn load_composition(input: &Path) -> Result<Composition, String> {
    let bytes =
        fs::read(input).map_err(|error| format!("cannot read {}: {error}", input.display()))?;
    serde_json::from_slice(&bytes)
        .map_err(|error| format!("invalid motion composition {}: {error}", input.display()))
}

pub const TEMPLATES: [&str; 20] = [
    "title",
    "statement",
    "product",
    "kinetic",
    "lower-third",
    "list",
    "onetake",
    "collage",
    "hand-drawn",
    "story-short",
    "math-explainer",
    "data-viz",
    "code-explainer",
    "kinetic-type",
    "architecture",
    "changelog",
    "terminal-demo",
    "audiogram",
    "comparison",
    "breakdown",
];

/// Write a ready-to-compile template project with the bundled font.
/// The one-page field reference, shipped in the binary so it cannot drift from the docs.
pub const REFERENCE: &str = include_str!("../../../docs/MOTION_REFERENCE.md");

/// The whole reference, or the `## ` section whose heading contains `topic` (case-insensitive).
mod templates;
#[cfg(test)]
use templates::template_value;
pub use templates::{STYLES, init_template, init_template_with_style, reference};

#[cfg(test)]
mod motion_tests;
