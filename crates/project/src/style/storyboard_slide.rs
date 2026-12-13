//! Linked full-canvas slide-over transitions using ordinary composition transforms.
use super::{
    RecipeDefinition, StoryboardCrossfadeMotionLayout, StoryboardEasedMotionLayout,
    StoryboardMotionEasing, prepare_storyboard_crossfade_motion,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Resolve captured PNG aspects while retaining version 5 slide direction.
pub fn prepare_storyboard_slide_motion_from_project(
    project: &crate::Project,
    layout: &StoryboardSlideMotionLayout,
) -> Result<super::PreparedStoryboardSources, String> {
    if layout.version != 5 {
        return Err("slide storyboard requires version 5".into());
    }
    let (motion, sources) =
        super::storyboard_motion::resolve_storyboard_sources(project, &layout.eased.motion)?;
    let mut resolved = layout.clone();
    resolved.eased.motion = motion.clone();
    // The existing slide preparer still owns transition and direction validation.
    let definition = prepare_storyboard_slide_motion(&resolved)?;
    Ok(super::PreparedStoryboardSources {
        layout: motion,
        definition,
        sources,
    })
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
/// Direction of the incoming group as it covers the stationary outgoing group.
pub enum StoryboardSlideDirection {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// Version 5 retains linked event timing and inner image motion from version 3.
pub struct StoryboardSlideMotionLayout {
    pub version: u32,
    pub eased: StoryboardEasedMotionLayout,
    pub direction: StoryboardSlideDirection,
}

/// Version 6 adds a bounded timing curve to each incoming slide.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoryboardEasedSlideMotionLayout {
    pub version: u32,
    pub slide: StoryboardSlideMotionLayout,
    pub transition_easing: StoryboardMotionEasing,
}

/// Resolve PNG dimensions before applying the independently authored slide curve.
pub fn prepare_storyboard_eased_slide_motion_from_project(
    project: &crate::Project,
    layout: &StoryboardEasedSlideMotionLayout,
) -> Result<super::PreparedStoryboardSources, String> {
    if layout.version != 6 {
        return Err("eased slide storyboard requires version 6".into());
    }
    let (motion, sources) =
        super::storyboard_motion::resolve_storyboard_sources(project, &layout.slide.eased.motion)?;
    let mut resolved = layout.clone();
    resolved.slide.eased.motion = motion.clone();
    let definition = prepare_storyboard_eased_slide_motion(&resolved)?;
    Ok(super::PreparedStoryboardSources {
        layout: motion,
        definition,
        sources,
    })
}

/// Retain the opaque-underlay slide while changing only its incoming motion curve.
pub fn prepare_storyboard_eased_slide_motion(
    layout: &StoryboardEasedSlideMotionLayout,
) -> Result<RecipeDefinition, String> {
    if layout.version != 6 {
        return Err("eased slide storyboard requires version 6".into());
    }
    let base = prepare_storyboard_slide_motion(&layout.slide)?;
    let mut source = serde_json::to_value(base).map_err(|error| error.to_string())?;
    let property = match layout.slide.direction {
        StoryboardSlideDirection::Left | StoryboardSlideDirection::Right => "x",
        StoryboardSlideDirection::Up | StoryboardSlideDirection::Down => "y",
    };
    let curve = match layout.transition_easing {
        StoryboardMotionEasing::Linear => json!({"type":"linear"}),
        StoryboardMotionEasing::EaseInOut => {
            json!({"type":"cubic_bezier","x1":0.42,"y1":0.0,"x2":0.58,"y2":1.0})
        }
    };
    let nodes = source
        .get_mut("nodes")
        .and_then(Value::as_array_mut)
        .filter(|nodes| nodes.len() == layout.slide.eased.motion.shots.len())
        .ok_or("invalid eased slide storyboard nodes")?;
    for node in nodes.iter_mut().skip(1) {
        // Easing belongs to the first key's outgoing transition segment.
        let key = node
            .get_mut("animations")
            .and_then(Value::as_array_mut)
            .and_then(|tracks| {
                tracks
                    .iter_mut()
                    .find(|track| track.get("property").and_then(Value::as_str) == Some(property))
            })
            .and_then(|track| track.get_mut("keyframes"))
            .and_then(Value::as_array_mut)
            .and_then(|keys| keys.first_mut())
            .and_then(Value::as_object_mut)
            .ok_or("missing eased slide transition key")?;
        key.insert("easing".into(), curve.clone());
    }
    let object = source
        .as_object_mut()
        .ok_or("invalid eased slide definition")?;
    object.insert("revision".into(), json!(6));
    object.insert("name".into(), json!("Storyboard Eased Slide-over Motion"));
    object.insert(
        "description".into(),
        json!("Linked directional slides with bounded transition easing."),
    );
    let mut result: RecipeDefinition =
        serde_json::from_value(source).map_err(|error| error.to_string())?;
    for _ in 0..8 {
        let bytes = serde_json::to_vec(&result).map_err(|error| error.to_string())?;
        let restored = super::parse_definition(&bytes).map_err(|error| error.to_string())?;
        if restored == result {
            return Ok(result);
        }
        result = restored;
    }
    Err("eased slide storyboard did not stabilize in canonical JSON".into())
}

pub fn prepare_storyboard_slide_motion(
    layout: &StoryboardSlideMotionLayout,
) -> Result<RecipeDefinition, String> {
    if layout.version != 5 {
        return Err("slide storyboard requires version 5".into());
    }
    // Reuse the existing linked-event validation and owner-local image motion.
    let base = prepare_storyboard_crossfade_motion(&StoryboardCrossfadeMotionLayout {
        version: 4,
        eased: layout.eased.clone(),
    })?;
    let mut source = serde_json::to_value(base).map_err(|e| e.to_string())?;
    let shots = &layout.eased.motion.shots;
    let count = shots.len();
    let (property, axis, motion) = match layout.direction {
        StoryboardSlideDirection::Left => ("x", "width", -1.0),
        StoryboardSlideDirection::Right => ("x", "width", 1.0),
        StoryboardSlideDirection::Up => ("y", "height", -1.0),
        StoryboardSlideDirection::Down => ("y", "height", 1.0),
    };
    let nodes = source
        .get_mut("nodes")
        .and_then(Value::as_array_mut)
        .filter(|nodes| nodes.len() == count)
        .ok_or("invalid slide storyboard nodes")?;
    for (index, (node, shot)) in nodes.iter_mut().zip(shots).enumerate() {
        let tracks = node
            .get_mut("animations")
            .and_then(Value::as_array_mut)
            .filter(|tracks| tracks.len() == 1)
            .ok_or("invalid slide storyboard opacity track")?;
        if tracks[0].get("property").and_then(Value::as_str) != Some("opacity") {
            return Err("invalid slide storyboard opacity property".into());
        }
        let keys = tracks[0]
            .get_mut("keyframes")
            .and_then(Value::as_array_mut)
            .filter(|keys| keys.len() == 4)
            .ok_or("invalid slide storyboard opacity keys")?;
        if index > 0 {
            // Incoming shots must be opaque while sliding; opacity would expose the backdrop.
            keys[0]
                .as_object_mut()
                .ok_or("invalid slide opacity key")?
                .insert("value".into(), json!({"type":"literal","value":1.0}));
        }
        let events = [
            &shot.shot.start_event,
            &shot.shot.enter_end_event,
            &shot.shot.exit_start_event,
            &shot.shot.end_event,
        ];
        let positions = [if index == 0 { 0.0 } else { -motion }, 0.0, 0.0, 0.0];
        // Incoming shots cover the stationary outgoing shot with a linear edge.
        let keys: Vec<_> = events
            .into_iter()
            .zip(positions)
            .map(|(event, fraction)| {
                json!({"at":{"type":"event","name":event},
                "value":{"type":"canvas","axis":axis,"fraction":fraction},
                "easing":{"type":"linear"}})
            })
            .collect();
        tracks.push(json!({"property":property,"keyframes":keys}));
    }
    let object = source.as_object_mut().ok_or("invalid slide definition")?;
    object.insert("revision".into(), json!(5));
    object.insert("name".into(), json!("Storyboard Slide-over Motion"));
    object.insert(
        "description".into(),
        json!("Linked directional full-canvas slide-over transitions."),
    );
    let mut result: RecipeDefinition = serde_json::from_value(source).map_err(|e| e.to_string())?;
    // Keep the exact canonical JSON contract required by the frozen recipe compiler.
    for _ in 0..8 {
        let bytes = serde_json::to_vec(&result).map_err(|e| e.to_string())?;
        let restored = super::parse_definition(&bytes).map_err(|e| e.to_string())?;
        if restored == result {
            return Ok(result);
        }
        result = restored;
    }
    Err("slide storyboard did not stabilize in canonical JSON".into())
}
