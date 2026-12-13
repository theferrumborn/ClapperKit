//! Aspect-preserving full-canvas storyboard motion using ordinary Compiler1 tracks.
use super::{RecipeDefinition, StoryboardLayout, StoryboardShot, prepare_storyboard};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryboardPose {
    /// Owner-local frame, relative to the shot group's start.
    pub frame: u64,
    pub zoom: f64,
    /// Alignment within the available cropped range: zero is left/top, one right/bottom.
    pub alignment: [f64; 2],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryboardMotionShot {
    pub shot: StoryboardShot,
    /// Actual source image pixel dimensions, supplied by the author.
    pub source_size: [u32; 2],
    pub poses: Vec<StoryboardPose>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryboardMotionLayout {
    pub version: u32,
    pub caption: [f64; 3],
    pub font_size: f64,
    pub shots: Vec<StoryboardMotionShot>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StoryboardSourceSize {
    pub asset: String,
    pub source_size: [u32; 2],
    pub blake3: String,
}

pub struct PreparedStoryboardSources {
    pub layout: StoryboardMotionLayout,
    pub definition: RecipeDefinition,
    pub sources: Vec<StoryboardSourceSize>,
}

/// Resolve motion-cover dimensions from a captured project's PNG bytes.
/// The returned recipe retains these aspects; other request assets must match.
pub fn prepare_storyboard_motion_from_project(
    project: &crate::Project,
    layout: &StoryboardMotionLayout,
) -> Result<PreparedStoryboardSources, String> {
    let (layout, sources) = resolve_storyboard_sources(project, layout)?;
    let definition = prepare_storyboard_motion(&layout)?;
    Ok(PreparedStoryboardSources {
        layout,
        definition,
        sources,
    })
}

pub(super) fn resolve_storyboard_sources(
    project: &crate::Project,
    layout: &StoryboardMotionLayout,
) -> Result<(StoryboardMotionLayout, Vec<StoryboardSourceSize>), String> {
    if layout.version != 2 || !(1..=16).contains(&layout.shots.len()) {
        return Err("captured storyboard sources require version 2 and 1..16 shots".into());
    }
    let mut resolved = std::collections::BTreeMap::new();
    let mut next = layout.clone();
    for shot in &mut next.shots {
        if let std::collections::btree_map::Entry::Vacant(entry) =
            resolved.entry(shot.shot.asset.clone())
        {
            let asset = project
                .scene
                .assets
                .iter()
                .find(|asset| asset.id == shot.shot.asset)
                .ok_or("storyboard source asset is not declared in the captured project")?;
            if asset.kind != rve_scene::AssetKind::Png {
                return Err(
                    "captured storyboard source sizing currently requires PNG assets".into(),
                );
            }
            let bytes = project
                .render_inputs
                .asset_bytes
                .get(&asset.id)
                .ok_or("storyboard source bytes are missing from the captured project")?;
            // Validate the complete image using the existing decoder admission;
            // read only immutable captured bytes and release pixels per asset.
            let image = rve_graphics::rasterize_png(bytes, &Default::default())
                .map_err(|error| error.to_string())?;
            entry.insert(StoryboardSourceSize {
                asset: asset.id.clone(),
                source_size: [image.width, image.height],
                blake3: blake3::hash(bytes).to_hex().to_string(),
            });
        }
        shot.source_size = resolved[&shot.shot.asset].source_size;
    }
    Ok((next, resolved.into_values().collect()))
}

/// Version 3 applies one bounded timing curve to every channel of each shot.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryboardEasedMotionLayout {
    pub version: u32,
    pub motion: StoryboardMotionLayout,
    pub easing: Vec<StoryboardMotionEasing>,
}

/// Version 4 links adjacent shots into source-over cross-dissolves.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryboardCrossfadeMotionLayout {
    pub version: u32,
    pub eased: StoryboardEasedMotionLayout,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoryboardMotionEasing {
    Linear,
    EaseInOut,
}

/// Resolve captured PNG aspects while retaining version 3 easing.
pub fn prepare_storyboard_eased_motion_from_project(
    project: &crate::Project,
    layout: &StoryboardEasedMotionLayout,
) -> Result<PreparedStoryboardSources, String> {
    if layout.version != 3 {
        return Err("storyboard eased motion requires version 3".into());
    }
    let (motion, sources) = resolve_storyboard_sources(project, &layout.motion)?;
    let mut resolved = layout.clone();
    resolved.motion = motion.clone();
    // Resolution changes only source dimensions, preserving authored curves.
    let definition = prepare_storyboard_eased_motion(&resolved)?;
    Ok(PreparedStoryboardSources {
        layout: motion,
        definition,
        sources,
    })
}

/// Resolve captured PNG aspects while retaining version 4 linked dissolves.
pub fn prepare_storyboard_crossfade_motion_from_project(
    project: &crate::Project,
    layout: &StoryboardCrossfadeMotionLayout,
) -> Result<PreparedStoryboardSources, String> {
    if layout.version != 4 {
        return Err("crossfade storyboard requires version 4".into());
    }
    let (motion, sources) = resolve_storyboard_sources(project, &layout.eased.motion)?;
    let mut resolved = layout.clone();
    resolved.eased.motion = motion.clone();
    // Linked timing and foreground-only fading remain the ordinary v4 path.
    let definition = prepare_storyboard_crossfade_motion(&resolved)?;
    Ok(PreparedStoryboardSources {
        layout: motion,
        definition,
        sources,
    })
}

/// Keep each outgoing shot opaque underneath the incoming shot until its end.
pub fn prepare_storyboard_crossfade_motion(
    layout: &StoryboardCrossfadeMotionLayout,
) -> Result<RecipeDefinition, String> {
    let shots = &layout.eased.motion.shots;
    if layout.version != 4 || shots.len() < 2 {
        return Err("crossfade storyboard requires version 4 and at least two shots".into());
    }
    // Shared event identities constrain each overlap to the incoming fade interval.
    for pair in shots.windows(2) {
        if pair[0].shot.exit_start_event != pair[1].shot.start_event
            || pair[0].shot.end_event != pair[1].shot.enter_end_event
        {
            return Err("adjacent crossfades must share start and end event names".into());
        }
    }
    let mut source = serde_json::to_value(prepare_storyboard_eased_motion(&layout.eased)?)
        .map_err(|e| e.to_string())?;
    let nodes = source
        .get_mut("nodes")
        .and_then(Value::as_array_mut)
        .filter(|nodes| nodes.len() == shots.len())
        .ok_or("invalid crossfade storyboard nodes")?;
    for node in nodes.iter_mut().take(shots.len() - 1) {
        let tracks = node
            .get_mut("animations")
            .and_then(Value::as_array_mut)
            .filter(|tracks| tracks.len() == 1)
            .ok_or("invalid crossfade group animation")?;
        let track = &mut tracks[0];
        if track.get("property").and_then(Value::as_str) != Some("opacity") {
            return Err("invalid crossfade group opacity".into());
        }
        let last = track
            .get_mut("keyframes")
            .and_then(Value::as_array_mut)
            .filter(|keys| keys.len() == 4)
            .and_then(|keys| keys.last_mut())
            .and_then(Value::as_object_mut)
            .ok_or("invalid crossfade group opacity keys")?;
        // Fading only the foreground prevents a background dip for opaque shots.
        last.insert("value".into(), json!({"type":"literal","value":1.0}));
    }
    let object = source
        .as_object_mut()
        .ok_or("invalid crossfade definition")?;
    object.insert("revision".into(), json!(4));
    object.insert("name".into(), json!("Storyboard Crossfade Motion"));
    object.insert(
        "description".into(),
        json!("Moving stills with linked source-over cross-dissolves."),
    );
    let mut result: RecipeDefinition = serde_json::from_value(source).map_err(|e| e.to_string())?;
    // Retain the recipe compiler's exact JSON readback contract.
    for _ in 0..8 {
        let bytes = serde_json::to_vec(&result).map_err(|e| e.to_string())?;
        let restored = super::parse_definition(&bytes).map_err(|e| e.to_string())?;
        if restored == result {
            return Ok(result);
        }
        result = restored;
    }
    Err("crossfade storyboard did not stabilize in canonical JSON".into())
}

pub fn prepare_storyboard_eased_motion(
    layout: &StoryboardEasedMotionLayout,
) -> Result<RecipeDefinition, String> {
    if layout.version != 3 || layout.easing.len() != layout.motion.shots.len() {
        return Err("storyboard eased motion requires version 3 and one easing per shot".into());
    }
    let base = prepare_storyboard_motion(&layout.motion)?;
    let mut source = serde_json::to_value(base).map_err(|e| e.to_string())?;
    for (index, easing) in layout.easing.iter().enumerate() {
        let curve = match easing {
            StoryboardMotionEasing::Linear => json!({"type":"linear"}),
            StoryboardMotionEasing::EaseInOut => json!({"type":"cubic_bezier",
                "x1":0.42,"y1":0.0,"x2":0.58,"y2":1.0}),
        };
        // Identical bounded progress on translation and scale preserves cover.
        let tracks = source
            .get_mut("nodes")
            .and_then(Value::as_array_mut)
            .and_then(|nodes| nodes.get_mut(index))
            .and_then(|node| node.get_mut("nodes"))
            .and_then(Value::as_array_mut)
            .and_then(|nodes| nodes.get_mut(1))
            .and_then(|node| node.get_mut("layer"))
            .and_then(|layer| layer.get_mut("animations"))
            .and_then(Value::as_array_mut)
            .filter(|tracks| tracks.len() == 4)
            .ok_or("invalid storyboard motion track structure")?;
        for (track, property) in tracks.iter_mut().zip(["x", "y", "scale_x", "scale_y"]) {
            if track.get("property").and_then(Value::as_str) != Some(property) {
                return Err("invalid storyboard motion track property".into());
            }
            let keys = track
                .get_mut("keyframes")
                .and_then(Value::as_array_mut)
                .filter(|keys| keys.len() == layout.motion.shots[index].poses.len())
                .ok_or("missing motion keys")?;
            for frame in keys {
                frame
                    .as_object_mut()
                    .ok_or("invalid storyboard motion key")?
                    .insert("easing".into(), curve.clone());
            }
        }
    }
    let object = source
        .as_object_mut()
        .ok_or("invalid storyboard definition")?;
    object.insert("revision".into(), json!(3));
    object.insert("name".into(), json!("Storyboard Eased Pan and Zoom"));
    object.insert(
        "description".into(),
        json!("Source-aspect cover with coordinated bounded motion easing."),
    );
    let mut result: RecipeDefinition = serde_json::from_value(source).map_err(|e| e.to_string())?;
    // Preserve the frozen compiler's canonical JSON readback requirement.
    for _ in 0..8 {
        let bytes = serde_json::to_vec(&result).map_err(|e| e.to_string())?;
        let restored = super::parse_definition(&bytes).map_err(|e| e.to_string())?;
        if restored == result {
            return Ok(result);
        }
        result = restored;
    }
    Err("eased storyboard motion did not stabilize in canonical JSON".into())
}

pub fn prepare_storyboard_motion(l: &StoryboardMotionLayout) -> Result<RecipeDefinition, String> {
    if l.version != 2 {
        return Err("storyboard motion requires version 2".into());
    }
    let base = prepare_storyboard(&StoryboardLayout {
        version: 1,
        image: [0.0, 0.0, 1.0, 1.0],
        caption: l.caption,
        font_size: l.font_size,
        shots: l.shots.iter().map(|s| s.shot.clone()).collect(),
    })?;
    let mut source = serde_json::to_value(base).map_err(|e| e.to_string())?;
    for (index, shot) in l.shots.iter().enumerate() {
        if !shot
            .source_size
            .into_iter()
            .all(|v| (1..=16384).contains(&v))
            || !(2..=16).contains(&shot.poses.len())
            || shot.poses[0].frame != 0
            || shot.poses.iter().any(|p| {
                p.frame > 1_000_000
                    || !p.zoom.is_finite()
                    || !(1.0..=8.0).contains(&p.zoom)
                    || !p
                        .alignment
                        .into_iter()
                        .all(|v| v.is_finite() && (0.0..=1.0).contains(&v))
            })
            || shot.poses.windows(2).any(|p| p[0].frame >= p[1].frame)
        {
            return Err("motion needs bounded source dimensions and 2..16 increasing local poses starting at zero".into());
        }
        let aspect = f64::from(shot.source_size[0]) / f64::from(shot.source_size[1]);
        if !(1.0 / 64.0..=64.0).contains(&aspect) {
            return Err("source aspect ratio exceeds storyboard motion budget".into());
        }
        // Cover derives both dimensions from one source aspect. Canvas expressions
        // keep the same source reusable across portrait and landscape requests.
        let width =
            json!({"type":"max","left":canvas("width",1.0),"right":canvas("height",aspect)});
        let height =
            json!({"type":"max","left":canvas("height",1.0),"right":canvas("width",1.0/aspect)});
        let image = &mut source["nodes"][index]["nodes"][1]["layer"];
        image["content"]["width"] = width.clone();
        image["content"]["height"] = height.clone();
        let mut tracks = Vec::new();
        for (property, axis, extent) in [("x", 0, width), ("y", 1, height)] {
            let keys: Vec<_> = shot.poses.iter().map(|p| {
                let alignment = p.alignment[axis];
                // Endpoint offsets are in [canvas-zoom*extent, 0]. Linear scale
                // and offset interpolation preserves these convex cover inequalities.
                let value = json!({"type":"add","left":canvas(if axis==0 {"width"} else {"height"},alignment),
                    "right":{"type":"multiply","left":extent,"right":{"type":"literal","value":-p.zoom*alignment}}});
                key(p.frame, value)
            }).collect();
            tracks.push(json!({"property":property,"keyframes":keys}));
        }
        for property in ["scale_x", "scale_y"] {
            tracks.push(
                json!({"property":property,"keyframes":shot.poses.iter().map(|p|
                key(p.frame,json!({"type":"literal","value":p.zoom}))).collect::<Vec<_>>()}),
            );
        }
        image["animations"] = json!(tracks);
    }
    source["revision"] = json!(2);
    source["name"] = json!("Storyboard Pan and Zoom");
    source["description"] =
        json!("Full-canvas source-aspect cover with owner-local linear pan and zoom.");
    let mut result: RecipeDefinition = serde_json::from_value(source).map_err(|e| e.to_string())?;
    // The frozen compiler still requires exact canonical source readback.
    for _ in 0..8 {
        let bytes = serde_json::to_vec(&result).map_err(|e| e.to_string())?;
        let restored = super::parse_definition(&bytes).map_err(|e| e.to_string())?;
        if restored == result {
            return Ok(result);
        }
        result = restored;
    }
    Err("storyboard motion did not stabilize in canonical JSON".into())
}

fn canvas(axis: &str, fraction: f64) -> Value {
    json!({"type":"canvas","axis":axis,"fraction":fraction})
}
fn key(frame: u64, value: Value) -> Value {
    json!({"at":{"type":"frame","frame":frame},"value":value,"easing":{"type":"linear"}})
}
