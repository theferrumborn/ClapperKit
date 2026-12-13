//! Compile source clocks without changing owner animation time or adding raster surfaces.
use crate::Element;
use serde_json::{Value, json};

// Prefixes that ended before visibility cannot influence any later sample.
fn rebase_prefix(keys: &[Value], start: u64) -> Option<usize> {
    let frames = keys
        .iter()
        .map(|key| key["frame"].as_u64())
        .collect::<Option<Vec<_>>>()?;
    if frames.is_empty() || frames.windows(2).any(|pair| pair[0] >= pair[1]) {
        return None;
    }
    let first_visible = frames.partition_point(|frame| *frame < start);
    if first_visible == 0 {
        Some(0)
    } else if first_visible == frames.len() {
        Some(frames.len() - 1)
    } else if frames[first_visible] == start {
        Some(first_visible)
    } else {
        None
    }
}

pub(crate) struct ClipClockCompiler;
impl ClipClockCompiler {
    pub(crate) fn new() -> Self {
        Self
    }
    pub(crate) fn apply(&mut self, element: &Element, layer: &mut Value) -> Result<(), String> {
        if element.kind != "video_clip" {
            return Ok(());
        }
        if let Some(rate) = element.clip.as_ref().and_then(|clip| clip.playback_rate) {
            if rate.numerator == 0 || rate.denominator == 0 {
                return Err(format!(
                    "clip `{}` playback rate must be positive",
                    element.id
                ));
            }
            if rate.numerator != rate.denominator {
                // The Scene25 source clock advances independently of the owner transform.
                layer["clip_clock"] =
                    json!({"numerator":rate.numerator,"denominator":rate.denominator});
                return Ok(());
            }
        }
        let start = layer["start_frame"]
            .as_u64()
            .ok_or("clip clock requires start")?;
        if start == 0 {
            return Ok(());
        }
        let end = layer["end_frame"]
            .as_u64()
            .ok_or("clip clock requires end")?;
        let duration = end
            .checked_sub(start)
            .filter(|n| *n > 0)
            .ok_or("invalid clip clock window")?;
        // Rebase tracks only when every knot is representable in the new local clock.
        // This keeps the video on the original raster path and avoids an extra sampling pass.
        let prefixes = layer["animations"].as_array().and_then(|tracks| {
            tracks
                .iter()
                .map(|track| rebase_prefix(track["keyframes"].as_array()?, start))
                .collect::<Option<Vec<_>>>()
        });
        if let Some(prefixes) = prefixes {
            let mut mapping_duration = duration
                .checked_add(1)
                .ok_or("clip clock duration overflow")?;
            for (track, prefix) in layer["animations"]
                .as_array_mut()
                .ok_or("clip clock missing tracks")?
                .iter_mut()
                .zip(prefixes)
            {
                let keys = track["keyframes"]
                    .as_array_mut()
                    .ok_or("clip clock missing keyframes")?;
                keys.drain(..prefix);
                for key in keys {
                    // A fully completed track holds its last value at local frame zero.
                    let frame = key["frame"]
                        .as_u64()
                        .ok_or("invalid clip keyframe")?
                        .saturating_sub(start);
                    mapping_duration = mapping_duration
                        .max(frame.checked_add(1).ok_or("clip clock keyframe overflow")?);
                    key["frame"] = json!(frame);
                }
            }
            // The extra interval prevents fractional samples near the end from being held early.
            layer["timeline"] = json!({"stages":[{"mapping":{"start_frame":start,"delay_frames":0,
                "stagger_frames":0,"duration_frames":mapping_duration,"iterations":1,"direction":"normal"},"stagger_index":0}]});
            return Ok(());
        }
        // Crossing curves keep the original knots and use a separate Scene25 clock.
        layer["clip_clock"] = json!({"numerator":1,"denominator":1});
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rve_scene::{FrameSample, TimelineChain, Track};

    #[test]
    fn early_completed_knots_rebase_without_changing_any_visible_sample() {
        let element: Element = serde_json::from_value(
            json!({"id":"clip","kind":"video_clip","x":0,"y":0,"width":16,"height":16}),
        )
        .unwrap();
        let tracks = [
            json!({"property":"x","keyframes":[{"frame":0,"value":0,"easing":{"type":"linear"}},
                {"frame":5,"value":4,"easing":{"type":"cubic_bezier","x1":0.42,"y1":0.0,"x2":0.58,"y2":1.0}},
                {"frame":15,"value":20,"easing":{"type":"linear"}}]}),
            json!({"property":"opacity","keyframes":[{"frame":0,"value":0,"easing":{"type":"step"}},
                {"frame":3,"value":0.75,"easing":{"type":"linear"}}]}),
        ];
        let mut layer = json!({"start_frame":5,"end_frame":20,"content":{"type":"video_clip"},"animations":tracks});
        let original = layer["animations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| serde_json::from_value::<Track>(v.clone()).unwrap())
            .collect::<Vec<_>>();
        ClipClockCompiler::new()
            .apply(&element, &mut layer)
            .unwrap();
        let rebased = layer["animations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| serde_json::from_value::<Track>(v.clone()).unwrap())
            .collect::<Vec<_>>();
        let timeline: TimelineChain = serde_json::from_value(layer["timeline"].clone()).unwrap();
        for frame in 5..20 {
            for numerator in [0, 1, 2] {
                let sample = FrameSample::new(frame, numerator, 3).unwrap();
                let local = timeline.map_sample(sample, 16).unwrap().unwrap().local;
                for (a, b) in original.iter().zip(&rebased) {
                    assert_eq!(
                        a.evaluate_sample(sample).to_bits(),
                        b.evaluate_sample(local).to_bits(),
                        "sample {sample}"
                    );
                }
            }
        }
        assert_eq!(layer["animations"][0]["keyframes"][0]["frame"], 0);
        assert_eq!(
            layer["animations"][1]["keyframes"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn crossing_segment_is_not_rebased() {
        let keys = json!([{"frame":0,"value":0},{"frame":10,"value":10}]);
        assert_eq!(rebase_prefix(keys.as_array().unwrap(), 5), None);
    }
}
