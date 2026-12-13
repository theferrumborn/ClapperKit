//! Read-only frame structure for agent workflows; this never renders or writes pixels.
use rve_scene::{Content, EvaluatedVisual, Scene, Track};
use serde_json::{Value, json};

pub(crate) fn inspect(scene: &Scene, frame: u64) -> Result<Value, String> {
    let tree = scene
        .evaluate_tree(frame)
        .map_err(|errors| format!("frame evaluation failed: {errors:?}"))?;
    let audio = scene.audio.as_ref().map(|audio| -> Result<Value, String> {
        // Floor maps the exact video frame boundary to the root audio sample clock.
        let sample = scene.fps.frame_ticks_floor(frame, audio.sample_rate).map_err(|error| error.to_string())?;
        let cue_index = audio.word_cues.partition_point(|cue| cue.end_sample <= sample);
        let active_cue = audio.word_cues.get(cue_index).filter(|cue| cue.start_sample <= sample)
            .map(|cue| json!({"index": cue_index, "text": cue.text, "start_sample": cue.start_sample, "end_sample_exclusive": cue.end_sample}));
        let tracks: Vec<_> = audio.tracks.iter().filter(|track| track.start_frame <= frame && frame < track.end_frame)
            .map(|track| json!({"id": track.id, "asset": track.asset, "start_frame": track.start_frame, "end_frame_exclusive": track.end_frame}))
            .collect();
        Ok(json!({"sample_rate": audio.sample_rate, "sample_at_frame_start": sample,
            "active_word_cue": active_cue, "active_tracks": tracks,
            "contract": "timeline membership only; not decoded audio, audibility or waveform analysis"}))
    }).transpose()?;
    Ok(json!({
        "schema": "rve.inspect-frame.v1",
        "scene": scene.name,
        "schema_version": scene.schema_version,
        "root_frame": frame,
        "fps": scene.fps,
        // Track transforms exclude path, rig, audio driver, projection and raster coverage.
        "transform_contract": "authored transform and scalar tracks only; excludes motion path, rig, audio driver and camera projection",
        "visibility_contract": "timeline membership only; not a pixel visibility or occlusion report",
        "audio": audio,
        "visual": visual(&tree, 0.0, 0.0),
    }))
}

fn rotated_bounds(x: f64, y: f64, w: f64, h: f64, sx: f64, sy: f64, rot_deg: f64) -> [f64; 4] {
    let bw = w * sx;
    let bh = h * sy;
    if rot_deg.abs() < 1e-6 {
        let x0 = x.min(x + bw);
        let y0 = y.min(y + bh);
        return [x0, y0, bw.abs(), bh.abs()];
    }
    let rad = rot_deg.to_radians();
    let (s, c) = rad.sin_cos();
    let corners = [(0.0, 0.0), (bw, 0.0), (0.0, bh), (bw, bh)];
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for (dx, dy) in corners {
        let px = x + dx * c - dy * s;
        let py = y + dx * s + dy * c;
        min_x = min_x.min(px);
        min_y = min_y.min(py);
        max_x = max_x.max(px);
        max_y = max_y.max(py);
    }
    [
        min_x,
        min_y,
        (max_x - min_x).max(0.0),
        (max_y - min_y).max(0.0),
    ]
}

fn layer_canvas_bounds(
    content: &Content,
    child: Option<&EvaluatedVisual<'_>>,
    x: f64,
    y: f64,
    sx: f64,
    sy: f64,
    rot_deg: f64,
) -> Option<Value> {
    let rect = match content {
        Content::Rect { width, height, .. }
        | Content::Image { width, height, .. }
        | Content::ImageRegion { width, height, .. }
        | Content::Svg { width, height, .. }
        | Content::VideoClip { width, height, .. } => {
            Some(rotated_bounds(x, y, *width, *height, sx, sy, rot_deg))
        }
        Content::Circle { radius } => {
            let rx = (*radius * sx).abs();
            let ry = (*radius * sy).abs();
            Some([x - rx, y - ry, rx * 2.0, ry * 2.0])
        }
        Content::Text {
            text,
            size,
            max_width,
            ..
        } => {
            let est_w = (text.chars().count() as f64 * *size * 0.56)
                .min(
                    if max_width.is_finite() && *max_width > 0.0 && *max_width < 9_000.0 {
                        *max_width
                    } else {
                        f64::INFINITY
                    },
                )
                .max(*size * 0.6);
            let lines = if max_width.is_finite() && *max_width > 0.0 && *max_width < 9_000.0 {
                ((text.chars().count() as f64 * *size * 0.56) / *max_width)
                    .ceil()
                    .max(1.0)
            } else {
                text.lines().count().max(1) as f64
            };
            let est_h = lines * *size * 1.22;
            Some(rotated_bounds(x, y, est_w, est_h, sx, sy, rot_deg))
        }
        Content::Composition { .. } => child.map(|c| {
            rotated_bounds(
                x,
                y,
                f64::from(c.visual.width),
                f64::from(c.visual.height),
                sx,
                sy,
                rot_deg,
            )
        }),
        _ => None,
    };
    rect.map(|[bx, by, bw, bh]| {
        json!({
            "x": (bx * 10.0).round() / 10.0,
            "y": (by * 10.0).round() / 10.0,
            "width": (bw * 10.0).round() / 10.0,
            "height": (bh * 10.0).round() / 10.0,
        })
    })
}

fn visual(tree: &EvaluatedVisual<'_>, ox: f64, oy: f64) -> Value {
    let inactive: Vec<Value> = tree
        .visual
        .layers
        .iter()
        .enumerate()
        .filter_map(|(index, layer)| {
            if layer.is_active(tree.frame, tree.visual.duration_frames) {
                return None;
            }
            let end = layer.end_frame.unwrap_or(tree.visual.duration_frames);
            let reason = if tree.frame < layer.start_frame {
                "before_window"
            } else if tree.frame >= end || tree.frame >= tree.visual.duration_frames {
                "after_window"
            } else {
                "timeline_inactive"
            };
            Some(json!({"index": index, "id": layer.id, "reason": reason,
            "start_frame": layer.start_frame, "end_frame_exclusive": end}))
        })
        .collect();
    let layers: Vec<Value> = tree.layers.iter().map(|evaluated| {
        let layer = evaluated.layer;
        let mapped = layer.timeline.as_ref().and_then(|chain| chain.map(tree.frame, 16).ok().flatten());
        let content = match &layer.content {
            Content::Scene3dAsset(_) => "scene3d_asset",
            Content::Scene3d { .. } => "scene3d",
            Content::Scene3dTextured { .. } => "scene3d_textured",
            Content::VideoClip { .. } => "video_clip",
            Content::GlyphField { .. } => "glyph_field",
            Content::BrushStroke { .. } => "brush_stroke",
            Content::LiquidField { .. } => "liquid_field",
            Content::Composition { .. } => "composition",
            Content::Vector { .. } => "vector",
            Content::Rect { .. } => "rect",
            Content::Circle { .. } => "circle",
            Content::Text { .. } => "text",
            Content::Svg { .. } => "svg",
            Content::Image { .. } => "image",
            Content::ImageRegion { .. } => "image_region",
            Content::IndexedImage { .. } => "indexed_image",
            Content::Particles { .. } => "particles",
        };
        let tr = layer.evaluated_transform(tree.frame);
        let eff_opacity = (tr.opacity * f64::from(layer.color[3]) * 1000.0).round() / 1000.0;
        let canvas_bounds = layer_canvas_bounds(
            &layer.content,
            evaluated.child.as_deref(),
            ox + tr.x,
            oy + tr.y,
            tr.scale_x,
            tr.scale_y,
            tr.rotation_degrees,
        );
        let text_preview = match &layer.content {
            Content::Text { text, .. } => {
                let s: String = text.chars().take(80).collect();
                Some(s)
            }
            _ => None,
        };
        let mut entry = json!({
            "index": evaluated.index,
            "id": layer.id,
            "content_type": content,
            "start_frame": layer.start_frame,
            "end_frame_exclusive": layer.end_frame.unwrap_or(tree.visual.duration_frames),
            "owner_frame": tree.frame,
            "track_frame": layer.local_frame(tree.frame),
            "timeline_reversed": mapped.map(|sample| sample.reversed),
            "timeline_iteration": mapped.map(|sample| sample.iteration),
            "track_transform": tr,
            "effective_opacity": eff_opacity,
            "effect_count": layer.effects.len(),
            "canvas_bounds": canvas_bounds,
            "track_samples": track_samples(&layer.animations, layer.local_frame(tree.frame).unwrap_or(tree.frame)),
            // Masks have an independent owner clock, not the layer's mapped local clock.
            "mask_track_transform": layer.mask.as_ref().map(|mask| mask.evaluated_transform(tree.frame)),
            "mask_track_samples": layer.mask.as_ref().map(|mask| track_samples(&mask.animations, tree.frame)),
            "has_motion_path": layer.motion_path.is_some(),
            "has_audio_driver": layer.audio_driver.is_some(),
            "has_rig_placement": evaluated.rig.is_some(),
            "has_camera_projection": evaluated.projection.is_some(),
            "depth": evaluated.depth,
            "child": evaluated.child.as_ref().map(|child| visual(child, ox + tr.x, oy + tr.y)),
        });
        if let Some(preview) = text_preview {
            entry["text_preview"] = json!(preview);
        }
        entry
    }).collect();
    json!({
        "scope": tree.scope,
        "frame": tree.frame,
        "width": tree.visual.width,
        "height": tree.visual.height,
        "duration_frames": tree.visual.duration_frames,
        "declared_layer_count": tree.visual.layers.len(),
        "active_layers": layers,
        "inactive_layers": inactive,
    })
}

fn track_samples(tracks: &[Track], frame: u64) -> Vec<Value> {
    tracks
        .iter()
        .map(|track| {
            let keys = &track.keyframes;
            let next = keys.partition_point(|key| key.frame <= frame);
            // Brackets follow the same left-key easing and half-open interval as the evaluator.
            let (phase, left, right) = match keys.first() {
                None => ("empty", None, None),
                Some(first) if frame <= first.frame => ("at_or_before_first", None, Some(first)),
                Some(_) if next == keys.len() => ("at_or_after_last", keys.last(), None),
                Some(_) => ("between_keys", keys.get(next - 1), keys.get(next)),
            };
            json!({
                "property": track.property,
                "frame": frame,
                "phase": phase,
                "left_key": left,
                "right_key": right,
                "sampled_value_before_transform_clamps": track.evaluate(frame),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_compact_native_model_as_its_own_content_type() {
        let source = br#"{"schema_version":35,"name":"model","width":8,"height":8,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,
            "background":[0,0,0,1],"fonts":[],
            "assets":[{"id":"model","path":"model.glb","kind":"glb"}],
            "layers":[{"id":"model","content":{"type":"scene3d_asset","asset":"model",
                "width":8,"height":8,"clear_rgba":[0,0,0,0]},"color":[1,1,1,1]}]}"#;
        let scene = rve_scene::parse_scene_bytes(source).unwrap();
        let report = inspect(&scene, 0).unwrap();
        assert_eq!(
            report["visual"]["active_layers"][0]["content_type"],
            "scene3d_asset"
        );
    }
}
