//! Convert bounded Canvas 2D draw commands to editable native scene layers.
//!
//! The graphics compiler supports solid and restricted linear source-over draws.
//! This bridge neither executes JavaScript nor claims browser pixel equivalence.

use rve_graphics::canvas::{CanvasCommand, CanvasLinearGradient, CanvasOutput, CanvasPaint};
use rve_scene::Scene;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

fn scene_gradient(value: CanvasLinearGradient) -> serde_json::Value {
    let requires_srgb = value.stops.first().is_some_and(|first| {
        value
            .stops
            .iter()
            .any(|stop| stop.color[..3] != first.color[..3])
    }) || value.stops.windows(2).any(|p| p[0].offset == p[1].offset);
    // Equal RGB stops produce the same result in both spaces, preserving legacy scene bytes.
    let kind = if requires_srgb {
        "linear_srgb"
    } else {
        "linear"
    };
    json!({"type":kind,"start":value.start,"end":value.end,"stops":value.stops})
}

/// Shared CLI and Studio wire format; unknown fields are rejected at the boundary.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanvasDocument {
    pub version: u32,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub fps_numerator: u32,
    pub fps_denominator: u32,
    pub duration_frames: u64,
    pub background: [f32; 4],
    /// Deterministic native font declarations; text never falls back to system fonts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fonts: Vec<rve_scene::FontAsset>,
    pub commands: Vec<CanvasCommand>,
    /// Optional native animation for emitted draws; ordinals follow draw order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub motions: Vec<CanvasDrawMotion>,
    /// Name-bound motions remain attached when unrelated draw commands are inserted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub named_motions: Vec<CanvasNamedMotion>,
    /// Optional guard against binding draw ordinals to an edited command stream.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion_source_hash: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanvasDrawMotion {
    pub draw_index: usize,
    pub start_frame: u64,
    pub end_frame: u64,
    pub tracks: Vec<rve_scene::Track>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanvasNamedMotion {
    pub draw_name: String,
    pub start_frame: u64,
    pub end_frame: u64,
    pub tracks: Vec<rve_scene::Track>,
}

pub fn compile_document(document: &CanvasDocument) -> Result<Scene, String> {
    compile_document_labeled(document).map(|(scene, _)| scene)
}

/// Compile once and retain the emitted labels for inspection or authoring.
pub fn compile_document_labeled(
    document: &CanvasDocument,
) -> Result<(Scene, BTreeMap<String, usize>), String> {
    if document.version != 1 {
        return Err("unsupported canvas document version".into());
    }
    // Bound borrowed metadata before cloning options or serializing generated scene values.
    if document.name.len() > 256 || document.name.trim().is_empty() {
        return Err("canvas scene requires a nonempty name of at most 256 bytes".into());
    }
    if let Some(expected) = &document.motion_source_hash
        && expected != &commands_hash(&document.commands)?
    {
        return Err("canvas commands changed since motion binding".into());
    }
    let options = CanvasSceneOptions {
        name: document.name.clone(),
        width: document.width,
        height: document.height,
        fps_numerator: document.fps_numerator,
        fps_denominator: document.fps_denominator,
        duration_frames: document.duration_frames,
        background: document.background,
    };
    let (mut scene, labels) = compile_scene_labeled(&document.commands, &options, &document.fonts)?;
    let mut seen = BTreeSet::new();
    for motion in &document.motions {
        if !seen.insert(motion.draw_index) {
            return Err("duplicate canvas draw motion".into());
        }
        let layer = scene
            .layers
            .get_mut(motion.draw_index)
            .ok_or("canvas motion draw index is out of range")?;
        layer.start_frame = motion.start_frame;
        layer.end_frame = Some(motion.end_frame);
        // Tracks use the native scene's absolute frame and transform semantics.
        layer.animations = motion.tracks.clone();
    }
    for motion in &document.named_motions {
        let index = *labels
            .get(&motion.draw_name)
            .ok_or_else(|| format!("unknown canvas draw label {}", motion.draw_name))?;
        if !seen.insert(index) {
            return Err("duplicate canvas draw motion".into());
        }
        let layer = scene
            .layers
            .get_mut(index)
            .ok_or("canvas named motion draw is out of range")?;
        layer.start_frame = motion.start_frame;
        layer.end_frame = Some(motion.end_frame);
        layer.animations = motion.tracks.clone();
    }
    scene
        .validate()
        .map_err(|errors| format!("canvas motion validation failed: {errors:?}"))?;
    Ok((scene, labels))
}

/// Stable identity of the normalized command stream for this wire version.
pub fn commands_hash(commands: &[CanvasCommand]) -> Result<String, String> {
    let bytes = serde_json::to_vec(commands)
        .map_err(|error| format!("canvas command serialization failed: {error}"))?;
    let mut hash = blake3::Hasher::new();
    // Domain separation prevents confusion with unrelated asset hashes.
    hash.update(b"rve-canvas-commands-v1\0");
    hash.update(&bytes);
    Ok(hash.finalize().to_hex().to_string())
}

/// Scene clock and canvas surface for a static Canvas display list.
#[derive(Debug, Clone)]
pub struct CanvasSceneOptions {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub fps_numerator: u32,
    pub fps_denominator: u32,
    pub duration_frames: u64,
    /// Initial destination color; use transparent black for a cleared canvas.
    pub background: [f32; 4],
}

/// Compile a static display list into one ordered editable layer per draw.
pub fn compile_scene(
    commands: &[CanvasCommand],
    options: &CanvasSceneOptions,
) -> Result<Scene, String> {
    compile_scene_labeled(commands, options, &[]).map(|(scene, _)| scene)
}

fn compile_scene_labeled(
    commands: &[CanvasCommand],
    options: &CanvasSceneOptions,
    fonts: &[rve_scene::FontAsset],
) -> Result<(Scene, BTreeMap<String, usize>), String> {
    if options.name.len() > 256 || options.name.trim().is_empty() {
        return Err("canvas scene requires a nonempty name of at most 256 bytes".into());
    }
    let limits = rve_scene::ResourceLimits::default();
    if fonts.len() > limits.max_fonts {
        return Err("canvas font declaration limit exceeded".into());
    }
    for font in fonts {
        if font.id.len() > 128
            || font.id.is_empty()
            || !rve_scene::safe_relative_path(&font.path)
            || font.family.len() > 256
            || font.family.trim().is_empty()
        {
            return Err("canvas font declaration exceeds native ID/path/family bounds".into());
        }
    }
    let (draws, labels) = rve_graphics::canvas::compile_labeled(commands)?;
    let mut layers = Vec::with_capacity(draws.len());
    let mut assets = Vec::new();
    let mut asset_ids = BTreeMap::<String, String>::new();
    for (index, draw) in draws.into_iter().enumerate() {
        let draw = match draw {
            CanvasOutput::Vector(draw) => draw,
            CanvasOutput::Text {
                text,
                font,
                size,
                x,
                y,
                scale_x,
                scale_y,
                rotation_degrees,
                color,
                gradient,
                alignment,
                direction,
                baseline,
                max_width,
                clip,
                clip_path,
            } => {
                // Keep editable text and its anchor policy; font-dependent placement belongs
                // to shared CPU/GPU preparation after project font bytes are captured.
                let mut text_layout = json!({"alignment":alignment,"max_width":max_width});
                if let Some(direction) = direction {
                    text_layout["direction"] = json!(direction);
                }
                if !baseline.is_alphabetic() {
                    text_layout["baseline"] = json!(baseline);
                }
                let mut layer = json!({"id":format!("canvas_draw_{index}"),
                    "content":{"type":"text","text":text,"font":font,"size":size,"max_width":1_000_000.0},
                    "text_layout":text_layout,
                    "color":color,
                    "transform":{"x":x,"y":y,"scale_x":scale_x,"scale_y":scale_y,"rotation_degrees":rotation_degrees},
                    "mask":clip_mask(clip,clip_path),"start_frame":0,"end_frame":options.duration_frames});
                if let Some(value) = gradient {
                    layer["gradient"] = scene_gradient(value);
                }
                layers.push(layer);
                continue;
            }
            image @ (CanvasOutput::Image { .. }
            | CanvasOutput::TransformedImage { .. }
            | CanvasOutput::ImageRegion { .. }) => {
                let (source, width, height, transform, clip, clip_path, source_rect) = match image {
                    CanvasOutput::Image {
                        source,
                        x,
                        y,
                        width,
                        height,
                        opacity,
                        clip,
                        clip_path,
                    } => (
                        source,
                        width,
                        height,
                        json!({"x":x,"y":y,"opacity":opacity}),
                        clip,
                        clip_path,
                        None,
                    ),
                    CanvasOutput::TransformedImage {
                        source,
                        x,
                        y,
                        width,
                        height,
                        scale_x,
                        scale_y,
                        rotation_degrees,
                        opacity,
                        clip,
                        clip_path,
                    } => (
                        source,
                        width,
                        height,
                        json!({"x":x,"y":y,"scale_x":scale_x,"scale_y":scale_y,
                            "rotation_degrees":rotation_degrees,"opacity":opacity}),
                        clip,
                        clip_path,
                        None,
                    ),
                    CanvasOutput::ImageRegion {
                        source,
                        source_rect,
                        x,
                        y,
                        width,
                        height,
                        scale_x,
                        scale_y,
                        rotation_degrees,
                        opacity,
                        clip,
                        clip_path,
                    } => (
                        source,
                        width,
                        height,
                        json!({"x":x,"y":y,"scale_x":scale_x,"scale_y":scale_y,
                            "rotation_degrees":rotation_degrees,"opacity":opacity}),
                        clip,
                        clip_path,
                        Some(source_rect),
                    ),
                    CanvasOutput::Vector(_) | CanvasOutput::Text { .. } => {
                        unreachable!("the outer pattern selects image variants")
                    }
                };
                // URLs and encoded traversal are not equivalent to safe project-relative paths.
                if !rve_scene::safe_relative_path(&source)
                    || source.trim() != source
                    || source
                        .chars()
                        .any(|c| c.is_control() || matches!(c, '?' | '#' | '%'))
                {
                    return Err("canvas image source must be a plain project-relative path".into());
                }
                // SVG rendering uses the engine's bounded SVG rasterizer; browser equivalence is not implied.
                let lower = source.to_ascii_lowercase();
                let (asset_kind, content_type) = if lower.ends_with(".png") {
                    ("png", "image")
                } else if lower.ends_with(".svg") {
                    if source_rect.is_some() {
                        return Err(
                            "canvas source-region draw currently requires a PNG file".into()
                        );
                    }
                    ("svg", "svg")
                } else {
                    return Err("canvas image source must be a PNG or SVG file".into());
                };
                let asset_id = if let Some(id) = asset_ids.get(&source) {
                    id.clone()
                } else {
                    let id = format!("canvas_image_{}", assets.len());
                    assets.push(json!({"id":id.clone(), "path":source.clone(), "kind":asset_kind}));
                    asset_ids.insert(source, id.clone());
                    id
                };
                // Source coordinates survive compilation; asset dimensions are known only during raster preparation.
                let content = match source_rect {
                    Some(rect) => {
                        json!({"type":"image_region","asset":asset_id,"width":width,"height":height,"source_rect":rect})
                    }
                    None => {
                        json!({"type":content_type,"asset":asset_id,"width":width,"height":height})
                    }
                };
                layers.push(json!({"id":format!("canvas_draw_{index}"),
                    "content":content,
                    "color":[1.0,1.0,1.0,1.0],"transform":transform,
                    "mask":clip_mask(clip, clip_path),
                    "start_frame":0,"end_frame":options.duration_frames}));
                continue;
            }
        };
        let (fill, stroke) = match draw.paint {
            CanvasPaint::Fill => (true, None),
            CanvasPaint::Stroke(style) => (false, Some(style)),
        };
        let gradient = draw.gradient.map(scene_gradient);
        // A separate layer keeps the exact command ordering and independent paint.
        layers.push(json!({
            "id": format!("canvas_draw_{index}"),
            "content": {"type":"vector", "shape": {
                "source":{"type":"inline", "path":draw.path},
                "fill":fill, "stroke":stroke
            }},
            "color":draw.color,
            "gradient":gradient,
            "mask":clip_mask(draw.clip, draw.clip_path),
            "start_frame":0,
            "end_frame":options.duration_frames
        }));
    }
    // Newly compiled Canvas documents use the current native scene contract.
    let document = json!({
        "schema_version":rve_scene::SCHEMA_VERSION,
        "name":options.name,
        "width":options.width,
        "height":options.height,
        "fps":{"numerator":options.fps_numerator,"denominator":options.fps_denominator},
        "duration_frames":options.duration_frames,
        "background":options.background,
        "fonts":fonts, "assets":assets,
        "layers":layers
    });
    // All native builders share the same byte budget and modern decimal decoding policy.
    let scene = crate::generated_scene::parse_generated_scene(&document)
        .map_err(|error| format!("canvas scene conversion failed: {error}"))?;
    // Scene limits can be tighter than Canvas compiler limits and remain authoritative.
    scene
        .validate()
        .map_err(|errors| format!("canvas scene validation failed: {errors:?}"))?;
    Ok((scene, labels))
}

fn clip_mask(
    clip: Option<rve_graphics::canvas::CanvasClipRect>,
    path: Option<rve_scene::vector::VectorPath>,
) -> serde_json::Value {
    // Mask coordinates are canvas-global; they must not inherit image layer placement.
    if let Some(path) = path {
        return json!({"content":{"type":"vector","shape":{"source":{"type":"inline","path":path},"fill":true}}});
    }
    match clip {
        Some(rect) => json!({"content":{"type":"rect","width":rect.width,"height":rect.height},
            "transform":{"x":rect.x,"y":rect.y}}),
        None => serde_json::Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvas_output_uses_current_scene_contract() {
        let options = CanvasSceneOptions {
            name: "Current canvas".into(),
            width: 64,
            height: 64,
            fps_numerator: 30,
            fps_denominator: 1,
            duration_frames: 30,
            background: [0.0, 0.0, 0.0, 1.0],
        };
        // An empty display list exercises the default output, independent of feature selection.
        let scene = compile_scene(&[], &options).unwrap();
        assert_eq!(scene.schema_version, rve_scene::SCHEMA_VERSION);
        scene.validate().unwrap();
    }
}
