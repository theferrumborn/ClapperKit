//! Bounded frame scheduling for motion-document elements.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};

use super::{Element, Scene};

const MAX_DEPTH: usize = 64;
const MAX_VISITS: usize = 65_536;
const MAX_PLAYS: usize = 4_096;
const MAX_LOOP_COUNT: u32 = 4_096;

/// A frame-based flow tree. Child order controls scheduling, while scene order controls z-order.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Flow {
    Play {
        element: String,
        duration_frames: u32,
    },
    All {
        children: Vec<Flow>,
    },
    Chain {
        children: Vec<Flow>,
    },
    Sequence {
        offset_frames: u32,
        children: Vec<Flow>,
    },
    Loop {
        count: u32,
        child: Box<Flow>,
    },
}

#[derive(Clone, Copy)]
struct Play {
    element: usize,
    start: u32,
    end: u32,
}

struct Plan<'a> {
    elements: BTreeMap<&'a str, usize>,
    plays: Vec<Play>,
    visits: usize,
    duration: u32,
}

impl Plan<'_> {
    fn visit(&mut self, flow: &Flow, start: u32, depth: usize) -> Result<u32, String> {
        if depth >= MAX_DEPTH {
            return Err("flow nesting exceeds 64 levels".into());
        }
        self.visits = self.visits.checked_add(1).ok_or("flow work overflow")?;
        if self.visits > MAX_VISITS {
            return Err("flow scheduling work exceeds its limit".into());
        }
        let scene_duration = self.duration;
        let checked_end = |duration: u32| -> Result<u32, String> {
            let end = start.checked_add(duration).ok_or("flow frame overflow")?;
            if end > scene_duration {
                return Err("flow extends beyond its scene duration".into());
            }
            Ok(end)
        };
        match flow {
            Flow::Play {
                element,
                duration_frames,
            } => {
                if *duration_frames == 0 {
                    return Err("flow play duration must be positive".into());
                }
                let end = checked_end(*duration_frames)?;
                let index = *self
                    .elements
                    .get(element.as_str())
                    .ok_or_else(|| format!("flow references unknown element `{element}`"))?;
                if self.plays.len() >= MAX_PLAYS {
                    return Err("flow expands to more than 4096 plays".into());
                }
                self.plays.push(Play {
                    element: index,
                    start,
                    end,
                });
                Ok(end)
            }
            Flow::All { children } => {
                let mut end = start;
                for child in children {
                    end = end.max(self.visit(child, start, depth + 1)?);
                }
                Ok(end)
            }
            Flow::Chain { children } => {
                let mut end = start;
                for child in children {
                    end = self.visit(child, end, depth + 1)?;
                }
                Ok(end)
            }
            Flow::Sequence {
                offset_frames,
                children,
            } => {
                let mut end = start;
                for (index, child) in children.iter().enumerate() {
                    let index = u32::try_from(index).map_err(|_| "flow sequence index overflow")?;
                    let offset = index
                        .checked_mul(*offset_frames)
                        .ok_or("flow sequence offset overflow")?;
                    let child_start = checked_end(offset)?;
                    end = end.max(self.visit(child, child_start, depth + 1)?);
                }
                Ok(end)
            }
            Flow::Loop { count, child } => {
                if *count == 0 || *count > MAX_LOOP_COUNT {
                    return Err("flow loop count must be between 1 and 4096".into());
                }
                let mut end = start;
                for _ in 0..*count {
                    end = self.visit(child, end, depth + 1)?;
                }
                Ok(end)
            }
        }
    }
}

// Count serialized size without retaining a potentially large intermediate buffer.
struct ByteCount(usize);

impl Write for ByteCount {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self
            .0
            .checked_add(bytes.len())
            .ok_or_else(|| io::Error::other("flow byte count overflow"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn shifted(
    frame: u32,
    original_start: u32,
    target_start: u32,
    scene_end: u32,
) -> Result<u32, String> {
    // Authored animation tracks use scene-local time, unlike layer-local reveal tracks.
    let result = i64::from(frame) - i64::from(original_start) + i64::from(target_start);
    let frame = u32::try_from(result).map_err(|_| "flow shifts a track before scene start")?;
    if frame > scene_end {
        return Err("flow shifts a track beyond scene end".into());
    }
    Ok(frame)
}

fn validate_play(element: &Element, play: Play, scene_end: u32) -> Result<(), String> {
    let original_start = element.start_frame.unwrap_or(0);
    let original_end = element.end_frame.unwrap_or(scene_end);
    if original_start >= original_end || original_end > scene_end {
        return Err(format!(
            "element `{}` has an invalid original visibility window",
            element.id
        ));
    }
    if element.repeat != 0 || element.count.is_some() {
        return Err(format!(
            "flow element `{}` cannot also use element repeat or count",
            element.id
        ));
    }
    let duration = play.end - play.start;
    if element.enter.as_ref().is_some_and(|motion| {
        motion
            .delay_frames
            .checked_add(motion.duration_frames)
            .is_none_or(|length| length > duration)
    }) || element
        .exit
        .as_ref()
        .is_some_and(|motion| motion.duration_frames > duration)
    {
        return Err(format!(
            "flow play for `{}` is shorter than its entrance or exit",
            element.id
        ));
    }
    if let (Some(enter), Some(exit)) = (&element.enter, &element.exit)
        && enter.kind != "none"
        && exit.kind != "none"
        && enter
            .delay_frames
            .checked_add(enter.duration_frames)
            .and_then(|value| value.checked_add(exit.duration_frames))
            .is_none_or(|total| total > duration)
    {
        return Err(format!(
            "flow play for `{}` overlaps its entrance and exit",
            element.id
        ));
    }
    for animation in &element.animate {
        shifted(animation.start_frame, original_start, play.start, scene_end)?;
        shifted(animation.end_frame, original_start, play.start, scene_end)?;
    }
    for track in &element.keyframes {
        if track.points.is_empty() {
            return Err(format!(
                "element `{}` has an empty keyframe track",
                element.id
            ));
        }
        for point in super::repeated_points(track)? {
            shifted(point.frame, original_start, play.start, scene_end)?;
        }
    }
    Ok(())
}

/// Resolve the flow into ordinary scene elements. On error the input is untouched.
pub(crate) fn apply(scene: &mut Scene, flow: &Flow) -> Result<(), String> {
    if scene.duration_frames == 0
        || scene.elements.len() > rve_scene::ResourceLimits::default().max_layers
    {
        return Err("flow requires a nonempty bounded scene".into());
    }
    let mut elements = BTreeMap::new();
    let mut reserved = BTreeSet::new();
    for (index, element) in scene.elements.iter().enumerate() {
        if elements.insert(element.id.as_str(), index).is_some() {
            return Err(format!("duplicate flow element ID `{}`", element.id));
        }
        reserved.insert(element.id.clone());
    }
    let mut plan = Plan {
        elements,
        plays: Vec::new(),
        visits: 0,
        duration: scene.duration_frames,
    };
    plan.visit(flow, 0, 0)?;
    let mut by_element = vec![Vec::<Play>::new(); scene.elements.len()];
    for play in plan.plays {
        by_element[play.element].push(play);
    }
    let mut resulting_count = 0usize;
    let mut expansion_bytes = 0usize;
    let mut track_work = 0usize;
    let limits = rve_scene::ResourceLimits::default();
    let byte_limit = usize::try_from(limits.max_scene_bytes)
        .unwrap_or(usize::MAX)
        .saturating_mul(4);
    for (element, plays) in scene.elements.iter().zip(&mut by_element) {
        plays.sort_by_key(|play| (play.start, play.end));
        if plays.windows(2).any(|pair| pair[0].end > pair[1].start) {
            return Err(format!(
                "overlapping flow plays of `{}` are ambiguous",
                element.id
            ));
        }
        let count = plays.len().max(1);
        resulting_count = resulting_count
            .checked_add(count)
            .ok_or("flow layer count overflow")?;
        if resulting_count > limits.max_layers {
            return Err("flow expands beyond the scene layer limit".into());
        }
        let mut encoded = ByteCount(0);
        serde_json::to_writer(&mut encoded, element)
            .map_err(|error| format!("flow element size: {error}"))?;
        expansion_bytes = encoded
            .0
            .checked_add(64)
            .and_then(|size| size.checked_mul(count))
            .and_then(|size| expansion_bytes.checked_add(size))
            .ok_or("flow expansion size overflow")?;
        if expansion_bytes > byte_limit {
            return Err("flow expansion exceeds temporary byte budget".into());
        }
        let mut keys = element
            .animate
            .len()
            .checked_mul(2)
            .ok_or("flow track count overflow")?;
        for track in &element.keyframes {
            let plays = usize::try_from(track.repeat)
                .ok()
                .and_then(|value| value.checked_add(1))
                .ok_or("flow repeat count overflow")?;
            let expanded = track
                .points
                .len()
                .checked_mul(plays)
                .and_then(|n| n.checked_add(track.repeat as usize))
                .ok_or("flow keyframe count overflow")?;
            keys = keys
                .checked_add(expanded)
                .ok_or("flow keyframe count overflow")?;
        }
        track_work = keys
            .checked_mul(count)
            .and_then(|n| track_work.checked_add(n))
            .ok_or("flow track work overflow")?;
        if track_work > limits.max_keyframes {
            return Err("flow expansion exceeds the scene keyframe limit".into());
        }
        for (ordinal, play) in plays.iter().copied().enumerate() {
            validate_play(element, play, scene.duration_frames)?;
            if ordinal > 0 {
                let id = format!("{}-flow-{ordinal}", element.id);
                if id.len() > 128 {
                    return Err("flow-generated element ID exceeds 128 bytes".into());
                }
                if !reserved.insert(id.clone()) {
                    return Err(format!(
                        "flow-generated element ID `{id}` collides with an existing ID"
                    ));
                }
            }
        }
    }

    // Build independent copies before replacing the scene, keeping failure transactional.
    let mut result = Vec::new();
    result
        .try_reserve_exact(resulting_count)
        .map_err(|_| "flow layer allocation failed")?;
    for (element, plays) in scene.elements.iter().zip(by_element) {
        if plays.is_empty() {
            result.push(element.clone());
            continue;
        }
        for (ordinal, play) in plays.into_iter().enumerate() {
            let mut copy = element.clone();
            if ordinal > 0 {
                copy.id = format!("{}-flow-{ordinal}", element.id);
            }
            let original_start = copy.start_frame.unwrap_or(0);
            copy.start_frame = Some(play.start);
            copy.end_frame = Some(play.end);
            for animation in &mut copy.animate {
                animation.start_frame = shifted(
                    animation.start_frame,
                    original_start,
                    play.start,
                    scene.duration_frames,
                )?;
                animation.end_frame = shifted(
                    animation.end_frame,
                    original_start,
                    play.start,
                    scene.duration_frames,
                )?;
            }
            for point in copy
                .keyframes
                .iter_mut()
                .flat_map(|track| &mut track.points)
            {
                point.frame = shifted(
                    point.frame,
                    original_start,
                    play.start,
                    scene.duration_frames,
                )?;
            }
            result.push(copy);
        }
    }
    scene.elements = result;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scene() -> Scene {
        serde_json::from_value(json!({
            "id":"example","duration_frames":100,
            "elements":[
                {"id":"a","kind":"rect","x":0,"y":0,"start_frame":10,"end_frame":20,
                 "animate":[{"property":"x","from":0,"to":10,"start_frame":10,"end_frame":19}],
                 "keyframes":[{"property":"y","points":[{"frame":10,"value":0},{"frame":19,"value":1}]}]},
                {"id":"b","kind":"text","x":0,"y":0,"text":"hello","size":16,
                 "reveal":{"kind":"typewriter","start_frame":2,"stagger_frames":1}},
                {"id":"c","kind":"rect","x":0,"y":0}
            ]
        })).unwrap()
    }

    fn flow(value: serde_json::Value) -> Flow {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn nested_parallel_sequence_and_loop_preserve_order_and_local_clocks() {
        let mut scene = scene();
        let spec = flow(json!({"type":"chain","children":[
            {"type":"all","children":[
                {"type":"play","element":"a","duration_frames":10},
                {"type":"sequence","offset_frames":5,"children":[
                    {"type":"play","element":"b","duration_frames":10},
                    {"type":"play","element":"c","duration_frames":5}
                ]}
            ]},
            {"type":"loop","count":2,"child":{"type":"play","element":"a","duration_frames":10}}
        ]}));
        apply(&mut scene, &spec).unwrap();
        let ids: Vec<_> = scene
            .elements
            .iter()
            .map(|element| element.id.as_str())
            .collect();
        assert_eq!(ids, ["a", "a-flow-1", "a-flow-2", "b", "c"]);
        for (index, start) in [0, 10, 20].into_iter().enumerate() {
            let element = &scene.elements[index];
            assert_eq!(
                (element.start_frame, element.end_frame),
                (Some(start), Some(start + 10))
            );
            assert_eq!(
                (element.animate[0].start_frame, element.animate[0].end_frame),
                (start, start + 9)
            );
            assert_eq!(
                (
                    element.keyframes[0].points[0].frame,
                    element.keyframes[0].points[1].frame
                ),
                (start, start + 9)
            );
        }
        assert_eq!(scene.elements[3].reveal.as_ref().unwrap().start_frame, 2);
        assert_eq!(
            (scene.elements[4].start_frame, scene.elements[4].end_frame),
            (Some(5), Some(10))
        );
    }

    #[test]
    fn errors_are_transactional_and_generated_ids_cannot_collide() {
        let mut original = scene();
        original.elements[2].id = "a-flow-1".into();
        let before = serde_json::to_value(&original.elements).unwrap();
        let collision = flow(
            json!({"type":"loop","count":2,"child":{"type":"play","element":"a","duration_frames":10}}),
        );
        assert!(apply(&mut original, &collision).is_err());
        assert_eq!(serde_json::to_value(&original.elements).unwrap(), before);
        let invalid = flow(json!({"type":"play","element":"missing","duration_frames":10}));
        assert!(apply(&mut original, &invalid).is_err());
        assert_eq!(serde_json::to_value(&original.elements).unwrap(), before);
        let overlap = flow(json!({"type":"all","children":[
            {"type":"play","element":"a","duration_frames":10},
            {"type":"play","element":"a","duration_frames":10}
        ]}));
        assert!(apply(&mut original, &overlap).is_err());
        assert_eq!(serde_json::to_value(&original.elements).unwrap(), before);
    }

    #[test]
    fn node_depth_time_and_repeat_limits_are_checked_before_mutation() {
        let mut scene = scene();
        let before = serde_json::to_value(&scene.elements).unwrap();
        let too_long = flow(json!({"type":"play","element":"a","duration_frames":101}));
        let too_many = flow(json!({"type":"loop","count":4097,"child":
            {"type":"play","element":"a","duration_frames":1}}));
        let too_deep = (0..65).fold(
            Flow::Play {
                element: "a".into(),
                duration_frames: 1,
            },
            |child, _| Flow::All {
                children: vec![child],
            },
        );
        for spec in [&too_long, &too_many, &too_deep] {
            assert!(apply(&mut scene, spec).is_err());
            assert_eq!(serde_json::to_value(&scene.elements).unwrap(), before);
        }
    }
}
