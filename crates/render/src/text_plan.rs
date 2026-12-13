//! Shared random-access cluster transforms, root-clock paints and bounded immutable layouts.

use crate::text_layout::{TextLayoutSnapshot, shape_snapshot};
use crate::{Affine, RenderError, RendererInputs, Scene, TextKey, premultiply_srgb};
use cosmic_text::FontSystem;
use rve_scene::{
    ClusterAnchor, ClusterOrder, Content, FrameSample, KaraokeMode, Layer, Property, Transform,
};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

const MAX_LAYOUT_ENTRIES: usize = 512;
pub(super) const MAX_TEXT_PAINT_WORK: u64 = 268_435_456;

#[derive(Default)]
pub(super) struct TextLayoutCache {
    entries: VecDeque<Arc<TextLayoutSnapshot>>,
    bytes: usize,
}

impl TextLayoutCache {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(
        &mut self,
        system: &mut FontSystem,
        path: &str,
        key: &TextKey,
    ) -> Result<Arc<TextLayoutSnapshot>, RenderError> {
        if let Some(index) = self.entries.iter().position(|entry| entry.key == *key) {
            let entry = self.entries.remove(index).expect("observed cache entry");
            self.entries.push_back(Arc::clone(&entry));
            return Ok(entry);
        }
        let snapshot = Arc::new(shape_snapshot(system, path, key)?);
        // The same immutable shape may serve multiple instances, clocks and palettes.
        while self.entries.len() >= MAX_LAYOUT_ENTRIES
            || self.bytes.saturating_add(snapshot.bytes) > crate::MAX_CACHED_TEXT_BYTES
        {
            let old = self.entries.pop_front().ok_or(RenderError::ResourceLimit(
                "single shaped layout exceeds cache budget",
            ))?;
            self.bytes -= old.bytes;
        }
        self.bytes += snapshot.bytes;
        self.entries.push_back(Arc::clone(&snapshot));
        Ok(snapshot)
    }
}

#[derive(Clone)]
pub(super) struct PreparedText {
    pub layout: Arc<TextLayoutSnapshot>,
    pub draws: Vec<ClusterDraw>,
}

/// Static Canvas text retains one shared shape and one glyph-local anchor transform.
pub(super) struct CanvasTextPlan {
    pub layout: Arc<TextLayoutSnapshot>,
    pub affine: Affine,
}

fn canvas_plan(
    layout: Arc<TextLayoutSnapshot>,
    layer: &Layer,
) -> Result<CanvasTextPlan, RenderError> {
    let options = layer
        .text_layout
        .as_ref()
        .ok_or_else(|| RenderError::Validation("missing Canvas text layout".into()))?;
    if options
        .max_width
        .is_some_and(|width| !width.is_finite() || width <= 0.0)
    {
        return Err(RenderError::InvalidGeometry);
    }
    if layer.text_motion.is_some() || layer.karaoke.is_some() {
        return Err(RenderError::Validation(
            "Canvas text layout with text motion, karaoke or gradient is not supported".into(),
        ));
    }
    let (advance, baseline) = layout
        .canvas_line
        .ok_or_else(|| RenderError::Validation("missing Canvas line metrics".into()))?;
    if !advance.is_finite() || advance < 0.0 || !baseline.is_finite() {
        return Err(RenderError::InvalidGeometry);
    }
    let scale = match options.max_width {
        Some(width) if advance > width && advance > 0.0 => width / advance,
        _ => 1.0,
    };
    if !scale.is_finite() || scale <= 0.0 || (scale as f32) <= 0.0 {
        return Err(RenderError::InvalidGeometry);
    }
    let align = match options.alignment {
        rve_scene::CanvasTextAlign::Left => 0.0,
        rve_scene::CanvasTextAlign::Center => 0.5,
        rve_scene::CanvasTextAlign::Right => 1.0,
        rve_scene::CanvasTextAlign::Start => {
            if layout.canvas_rtl.unwrap_or(false) {
                1.0
            } else {
                0.0
            }
        }
        rve_scene::CanvasTextAlign::End => {
            if layout.canvas_rtl.unwrap_or(false) {
                0.0
            } else {
                1.0
            }
        }
    };
    let baseline_shift = match options.baseline {
        rve_scene::CanvasTextBaseline::Alphabetic => 0.0,
        baseline => match layout.canvas_metrics {
            // Empty text has no glyphs to position, including when no visible run was produced.
            None if layout.key.text.is_empty() => 0.0,
            None => {
                return Err(RenderError::Validation(
                    "missing Canvas font baselines".into(),
                ));
            }
            Some(metrics) => match baseline {
                rve_scene::CanvasTextBaseline::Top => metrics.top,
                rve_scene::CanvasTextBaseline::Hanging => metrics.hanging,
                rve_scene::CanvasTextBaseline::Middle => metrics.middle,
                rve_scene::CanvasTextBaseline::Ideographic => metrics.ideographic,
                rve_scene::CanvasTextBaseline::Bottom => metrics.bottom,
                rve_scene::CanvasTextBaseline::Alphabetic => 0.0,
            },
        },
    };
    // Horizontal condensation and alignment are applied before the owner transform.
    let affine = Affine {
        a: scale,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        x: -advance * scale * align,
        y: -baseline + baseline_shift,
    };
    affine.raster_transform()?;
    let _ = crate::paint::inverse(affine)?;
    Ok(CanvasTextPlan { layout, affine })
}

pub(super) fn canvas_for_renderer(
    renderer: &mut crate::Renderer,
    layer: &Layer,
    key: &str,
) -> Result<CanvasTextPlan, RenderError> {
    let shape_key = text_key(layer, &renderer.fonts, renderer.active_font_scope_digest)?;
    let layout = renderer
        .text_layouts
        .get(&mut renderer.font_system, key, &shape_key)?;
    canvas_plan(layout, layer)
}

pub(super) fn digest_canvas(plan: &CanvasTextPlan) -> String {
    let mut hash = blake3::Hasher::new();
    hash.update(b"canvas-text-plan-v1");
    hash.update(&plan.layout.identity);
    for value in [
        plan.affine.a,
        plan.affine.b,
        plan.affine.c,
        plan.affine.d,
        plan.affine.x,
        plan.affine.y,
    ] {
        hash.update(&value.to_le_bytes());
    }
    hash.finalize().to_hex().to_string()
}

#[derive(Clone)]
pub(super) struct ClusterDraw {
    pub cluster: usize,
    pub affine: Affine,
    // Already linear-premultiplied, including cluster opacity and layer color alpha.
    pub color: [f32; 4],
}

pub(super) fn compose_affines(owner: Affine, local: Affine) -> Affine {
    Affine {
        a: owner.a * local.a + owner.c * local.b,
        b: owner.b * local.a + owner.d * local.b,
        c: owner.a * local.c + owner.c * local.d,
        d: owner.b * local.c + owner.d * local.d,
        x: owner.a * local.x + owner.c * local.y + owner.x,
        y: owner.b * local.x + owner.d * local.y + owner.y,
    }
}

fn text_key(
    layer: &Layer,
    fonts: &HashMap<String, String>,
    scope: [u8; 32],
) -> Result<TextKey, RenderError> {
    let Content::Text {
        text,
        font,
        size,
        max_width,
    } = &layer.content
    else {
        return Err(RenderError::Validation(
            "cluster features require text".into(),
        ));
    };
    Ok(TextKey {
        scope,
        text: text.clone(),
        family: fonts
            .get(font)
            .ok_or_else(|| RenderError::MissingFont(font.clone()))?
            .clone(),
        size: size.to_bits(),
        max_width: max_width.to_bits(),
        single_line: layer.text_layout.is_some(),
        direction: layer
            .text_layout
            .as_ref()
            .and_then(|layout| layout.direction),
        canvas_baseline_metrics: layer
            .text_layout
            .as_ref()
            .is_some_and(|layout| !layout.baseline.is_alphabetic()),
    })
}

pub(super) fn glyph_text_key(
    source: &rve_scene::GlyphFieldSource,
    fonts: &HashMap<String, String>,
    scope: [u8; 32],
) -> Result<TextKey, RenderError> {
    // Native resolution is explicit; no fabricated Text layer or new shaping path is required.
    let size = source.size / source.texel_size;
    let width = source.max_width / source.texel_size;
    if !size.is_finite() || !width.is_finite() || size <= 0. || width <= 0. {
        return Err(RenderError::GlyphFieldDynamicRange);
    }
    Ok(TextKey {
        scope,
        text: source.text.clone(),
        family: fonts
            .get(&source.font)
            .ok_or_else(|| RenderError::MissingFont(source.font.clone()))?
            .clone(),
        size: size.to_bits(),
        max_width: width.to_bits(),
        single_line: false,
        direction: None,
        canvas_baseline_metrics: false,
    })
}

pub(super) fn prepare(
    layout: Arc<TextLayoutSnapshot>,
    scene: &Scene,
    layer: &Layer,
    local_frame: u64,
    root_frame: u64,
) -> Result<PreparedText, RenderError> {
    prepare_sample(
        layout,
        scene,
        layer,
        FrameSample::integer(local_frame),
        FrameSample::integer(root_frame),
    )
}

pub(super) fn prepare_sample(
    layout: Arc<TextLayoutSnapshot>,
    scene: &Scene,
    layer: &Layer,
    local_sample: FrameSample,
    root_sample: FrameSample,
) -> Result<PreparedText, RenderError> {
    layout.validate_features(layer)?;
    let count = layout.clusters.len();
    let mut order: Vec<usize> = (0..count).collect();
    if let Some(motion) = &layer.text_motion {
        match motion.order {
            ClusterOrder::Logical => {}
            ClusterOrder::VisualLeftToRight | ClusterOrder::VisualRightToLeft => {
                order.sort_by(|&a, &b| {
                    let (a, b) = (&layout.clusters[a], &layout.clusters[b]);
                    a.visual_y
                        .total_cmp(&b.visual_y)
                        .then_with(|| {
                            if motion.order == ClusterOrder::VisualRightToLeft {
                                b.visual_x.total_cmp(&a.visual_x)
                            } else {
                                a.visual_x.total_cmp(&b.visual_x)
                            }
                        })
                        .then(a.span.start.cmp(&b.span.start))
                });
            }
        }
    }
    let mut ranks = vec![0usize; count];
    for (rank, cluster) in order.into_iter().enumerate() {
        ranks[cluster] = rank;
    }
    let mut colors = vec![premultiply_srgb(layer.color); count];
    if let Some(karaoke) = &layer.karaoke {
        let audio = scene
            .audio
            .as_ref()
            .ok_or_else(|| RenderError::Validation("karaoke requires root audio".into()))?;
        let sample = scene
            .fps
            .sample_ticks_floor(root_sample, audio.sample_rate)
            .map_err(|error| RenderError::Validation(error.to_string()))?;
        for binding in &karaoke.bindings {
            let cue = audio
                .word_cues
                .get(binding.cue_index as usize)
                .ok_or_else(|| RenderError::Validation("unknown root word cue".into()))?;
            let first = layout
                .clusters
                .partition_point(|cluster| cluster.span.end <= binding.byte_start as usize);
            let end = layout
                .clusters
                .partition_point(|cluster| cluster.span.start < binding.byte_end as usize);
            let n = end.saturating_sub(first);
            let sung = if sample < cue.start_sample {
                0
            } else if sample >= cue.end_sample {
                n
            } else {
                // Integer root samples never follow a child's reverse/loop clock.
                ((u128::from(sample - cue.start_sample) * n as u128)
                    / u128::from(cue.end_sample - cue.start_sample)) as usize
            };
            for (rank, color) in colors[first..end].iter_mut().enumerate() {
                let palette = if sample < cue.start_sample {
                    karaoke.before_color
                } else if sample >= cue.end_sample {
                    karaoke.after_color
                } else if karaoke.mode == KaraokeMode::Step || rank < sung {
                    karaoke.active_color
                } else {
                    karaoke.before_color
                };
                *color = premultiply_srgb(palette).map(|value| value * layer.color[3]);
            }
        }
    }
    let mut draws = Vec::with_capacity(count);
    for (index, cluster) in layout.clusters.iter().enumerate() {
        let mut transform = Transform::default();
        let mut anchor = cluster.baseline_center;
        if let Some(motion) = &layer.text_motion {
            anchor = match motion.anchor {
                ClusterAnchor::BaselineCenter => cluster.baseline_center,
                ClusterAnchor::InkCenter => cluster.ink_center,
            };
            let onset = u128::from(motion.start_frame)
                + ranks[index] as u128 * u128::from(motion.stagger_frames);
            // Subtract before progress conversion, retaining half frames above 2^53 exactly.
            let time = if onset > u128::from(u64::MAX) {
                FrameSample::integer(0)
            } else {
                local_sample.saturating_sub_integer(onset as u64)
            };
            for track in &motion.tracks {
                let value = rve_animation::evaluate_keyframes_sample(&track.keyframes, time);
                match track.property {
                    Property::X => transform.x = value,
                    Property::Y => transform.y = value,
                    Property::ScaleX => transform.scale_x = value,
                    Property::ScaleY => transform.scale_y = value,
                    Property::RotationDegrees => transform.rotation_degrees = value,
                    Property::Opacity => transform.opacity = value.clamp(0.0, 1.0),
                }
            }
        }
        let mut affine = Affine::new(&transform)?;
        // Pivot in the original shaped layout, preserving kerning, wrapping and fallback.
        affine.x += anchor[0] - affine.a * anchor[0] - affine.c * anchor[1];
        affine.y += anchor[1] - affine.b * anchor[0] - affine.d * anchor[1];
        affine.raster_transform()?;
        let color = colors[index].map(|channel| channel * transform.opacity as f32);
        if color[3] > 0.0
            && affine.determinant().abs() >= f64::MIN_POSITIVE
            && cluster
                .glyph_indices
                .iter()
                .any(|&i| layout.glyphs[i].bitmap.is_some())
        {
            draws.push(ClusterDraw {
                cluster: index,
                affine,
                color,
            });
        }
    }
    // Animation rank is independent from COSMIC's painter order.
    draws.sort_by_key(|draw| layout.clusters[draw.cluster].glyph_indices[0]);
    Ok(PreparedText { layout, draws })
}

pub(super) fn prepared_for_renderer(
    renderer: &mut crate::Renderer,
    scene: &Scene,
    layer: &Layer,
    key: &str,
    local_frame: u64,
) -> Result<PreparedText, RenderError> {
    let text = text_key(layer, &renderer.fonts, renderer.active_font_scope_digest)?;
    let layout = renderer
        .text_layouts
        .get(&mut renderer.font_system, key, &text)?;
    prepare(layout, scene, layer, local_frame, renderer.root_frame)
}

pub(super) fn prepared_for_renderer_sample(
    renderer: &mut crate::Renderer,
    scene: &Scene,
    layer: &Layer,
    key: &str,
    local_sample: FrameSample,
    root_sample: FrameSample,
) -> Result<PreparedText, RenderError> {
    let text = text_key(layer, &renderer.fonts, renderer.active_font_scope_digest)?;
    let layout = renderer
        .text_layouts
        .get(&mut renderer.font_system, key, &text)?;
    prepare_sample(layout, scene, layer, local_sample, root_sample)
}

// Cache identity is derived from the exact retained draw plan, not a second time evaluation.
pub(super) fn digest_plan(plan: &PreparedText) -> String {
    let mut hash = blake3::Hasher::new();
    hash.update(b"shaped-cluster-plan-v7");
    hash.update(&plan.layout.identity);
    for draw in &plan.draws {
        let cluster = &plan.layout.clusters[draw.cluster];
        hash.update(&(cluster.span.start as u64).to_le_bytes());
        hash.update(&(cluster.span.end as u64).to_le_bytes());
        for value in [
            draw.affine.a,
            draw.affine.b,
            draw.affine.c,
            draw.affine.d,
            draw.affine.x,
            draw.affine.y,
        ] {
            hash.update(&value.to_le_bytes());
        }
        for value in draw.color {
            hash.update(&value.to_le_bytes());
        }
    }
    hash.finalize().to_hex().to_string()
}

struct StateRuntime {
    fonts: HashMap<String, String>,
    system: FontSystem,
    cache: TextLayoutCache,
    scope: [u8; 32],
}

/// Bounded font-aware state used before frame-cache lookup, sharing rendering's evaluator.
#[derive(Default)]
pub struct TextStateCache {
    inner: Mutex<Option<StateRuntime>>,
}

impl std::fmt::Debug for TextStateCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextStateCache").finish_non_exhaustive()
    }
}

impl TextStateCache {
    pub fn digest(
        &self,
        scene: &Scene,
        inputs: &RendererInputs,
        layer: &Layer,
        local_frame: u64,
        root_frame: u64,
    ) -> Result<String, RenderError> {
        self.digest_sample(
            scene,
            inputs,
            layer,
            FrameSample::integer(local_frame),
            FrameSample::integer(root_frame),
        )
    }

    pub fn digest_sample(
        &self,
        scene: &Scene,
        inputs: &RendererInputs,
        layer: &Layer,
        local_sample: FrameSample,
        root_sample: FrameSample,
    ) -> Result<String, RenderError> {
        self.digest_sample_for_owner(scene, inputs, None, layer, local_sample, root_sample)
    }

    /// Evaluate integer frame state in a root or composition definition scope.
    pub fn digest_for_owner(
        &self,
        scene: &Scene,
        inputs: &RendererInputs,
        composition: Option<&str>,
        layer: &Layer,
        local_frame: u64,
        root_frame: u64,
    ) -> Result<String, RenderError> {
        self.digest_sample_for_owner(
            scene,
            inputs,
            composition,
            layer,
            FrameSample::integer(local_frame),
            FrameSample::integer(root_frame),
        )
    }

    /// Evaluate a layer in its definition owner's static font scope.
    pub fn digest_sample_for_owner(
        &self,
        scene: &Scene,
        inputs: &RendererInputs,
        composition: Option<&str>,
        layer: &Layer,
        local_sample: FrameSample,
        root_sample: FrameSample,
    ) -> Result<String, RenderError> {
        let ids = crate::effective_font_scope(scene, composition)?;
        let scope = crate::font_scope_digest(scene, inputs, &ids)?;
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| RenderError::InputSnapshot("text cache lock poisoned".into()))?;
        if guard.as_ref().is_none_or(|state| state.scope != scope) {
            let (fonts, system) =
                crate::load_font_system_for_ids(scene, inputs, ids.iter().map(String::as_str))?;
            // Only one shaping database is retained; immutable layouts share one bounded cache.
            let cache = guard.take().map(|state| state.cache).unwrap_or_default();
            *guard = Some(StateRuntime {
                fonts,
                system,
                cache,
                scope,
            });
        }
        let state = guard.as_mut().expect("initialized text state");
        let key = text_key(layer, &state.fonts, state.scope)?;
        let layout = state.cache.get(&mut state.system, &layer.id, &key)?;
        if layer.text_layout.is_some() {
            return Ok(digest_canvas(&canvas_plan(layout, layer)?));
        }
        let plan = prepare_sample(layout, scene, layer, local_sample, root_sample)?;
        Ok(digest_plan(&plan))
    }
}

pub(super) fn validate_inputs(scene: &Scene, inputs: &RendererInputs) -> Result<(), RenderError> {
    let mut cache = TextLayoutCache::default();
    let mut active = None;
    let mut scope_digests: HashMap<Vec<String>, [u8; 32]> = HashMap::new();
    let mut cached_scope_refs = 0_usize;
    let (mut hash_work, mut build_work) = (0_u64, 0_u64);
    let (mut native_samples, mut glyph_visits, mut model_work) = (0_u64, 0_u64, 0_u64);
    for (owner, layers) in std::iter::once((None, &scene.layers)).chain(
        scene
            .compositions
            .iter()
            .map(|definition| (Some(definition.id.as_str()), &definition.layers)),
    ) {
        let features = layers
            .iter()
            .filter(|layer| {
                layer.text_motion.is_some()
                    || layer.karaoke.is_some()
                    || layer.text_layout.is_some()
                    || matches!(layer.content, Content::GlyphField { .. })
                    || layer
                        .mask
                        .as_ref()
                        .is_some_and(|mask| matches!(mask.content, Content::GlyphField { .. }))
            })
            .collect::<Vec<_>>();
        if features.is_empty() {
            continue;
        }
        let ids = crate::effective_font_scope(scene, owner)?;
        // Charge real byte hashing and database construction separately, before each operation.
        let bytes = ids
            .iter()
            .filter_map(|id| inputs.font_bytes.get(id))
            .map(|bytes| bytes.len() as u64)
            .sum::<u64>();
        let scope = if let Some(scope) = scope_digests.get(&ids) {
            *scope
        } else {
            // Keep the memoized owner scopes bounded even for an unvalidated input snapshot.
            cached_scope_refs = cached_scope_refs
                .checked_add(ids.len())
                // An implicit 64-font root may accompany 4096 explicit references.
                .filter(|count| *count <= 4160)
                .ok_or(RenderError::ResourceLimit("font scope digest references"))?;
            if ids.len() > 64 || scope_digests.len() >= 257 {
                return Err(RenderError::ResourceLimit("font scope digest entries"));
            }
            hash_work = hash_work
                .checked_add(bytes)
                .filter(|work| *work <= 1_073_741_824)
                .ok_or(RenderError::ResourceLimit("font scope hashing bytes"))?;
            let scope = crate::font_scope_digest(scene, inputs, &ids)?;
            scope_digests.insert(ids.clone(), scope);
            scope
        };
        for layer in features {
            if active
                .as_ref()
                .is_none_or(|(digest, _, _)| *digest != scope)
            {
                build_work = build_work
                    .checked_add(bytes)
                    .filter(|work| *work <= 1_073_741_824)
                    .ok_or(RenderError::ResourceLimit("font scope construction bytes"))?;
                let (fonts, system) =
                    crate::load_font_system_for_ids(scene, inputs, ids.iter().map(String::as_str))?;
                active = Some((scope, fonts, system));
            }
            let (_, fonts, system) = active.as_mut().expect("initialized owner font scope");
            // Validate every definition at immutable admission, even when its pixels are cached or inactive.
            if layer.text_motion.is_some() || layer.karaoke.is_some() {
                let key = text_key(layer, fonts, scope)?;
                cache
                    .get(system, &layer.id, &key)?
                    .validate_features(layer)?;
            }
            if layer.text_layout.is_some() {
                // Check every declaration, including inactive layers, with its captured font scope.
                let key = text_key(layer, fonts, scope)?;
                let layout = cache.get(system, &layer.id, &key)?;
                let _ = canvas_plan(layout, layer)?;
            }
            let source = match &layer.content {
                Content::GlyphField { field } => Some(field),
                _ => None,
            };
            let mask = layer.mask.as_ref().and_then(|mask| match &mask.content {
                Content::GlyphField { field } => Some(field),
                _ => None,
            });
            for field in source.into_iter().chain(mask) {
                let key = glyph_text_key(&field.glyph, fonts, scope)?;
                let layout = cache.get(system, &layer.id, &key)?;
                let admitted = crate::glyph_field::admit_source(field, &layout)?;
                native_samples = native_samples
                    .checked_add(admitted.native_samples as u64)
                    .filter(|count| *count <= crate::glyph_field::MAX_NATIVE_SAMPLE_VISITS)
                    .ok_or(RenderError::ResourceLimit(
                        "declared glyph field native samples",
                    ))?;
                glyph_visits = glyph_visits
                    .checked_add(admitted.glyph_visits as u64)
                    .filter(|count| *count <= crate::glyph_field::MAX_GLYPH_PIXEL_VISITS)
                    .ok_or(RenderError::ResourceLimit(
                        "declared glyph field bitmap visits",
                    ))?;
                model_work = model_work
                    .checked_add(admitted.prepare_work)
                    .filter(|work| *work <= 1_000_000_000)
                    .ok_or(RenderError::ResourceLimit(
                        "declared glyph field preparation work",
                    ))?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documented_paint_budget_matches_renderer() {
        let page = include_str!("../../../docs/MOTION_REFERENCE.md");
        let row = page
            .lines()
            .find(|line| line.starts_with("| Per-cluster text reveal |"))
            .unwrap();
        // Print grouping is editorial; compare the actual unit count.
        assert!(
            row.replace(',', "")
                .contains(&format!("{} units per output frame", MAX_TEXT_PAINT_WORK))
        );
    }
    use crate::{Backend, Renderer};
    use serde_json::json;

    fn fixture() -> (Scene, Renderer) {
        let scene: Scene = serde_json::from_value(json!({
            "schema_version":7,"name":"independent text clock and pose oracles",
            "width":128,"height":64,"fps":{"numerator":60000,"denominator":1001},
            "duration_frames":8,"background":[0,0,0,0],
            "fonts":[{"id":"body","path":"body.ttf","family":"Noto Sans"}],
            "layers":[{"id":"title","content":{"type":"text","text":"AB","font":"body","size":24,"max_width":120},
                "color":[0.2,0.7,0.4,0.25],"text_motion":{"unit":"shaped_cluster"}}]
        })).unwrap();
        let mut inputs = RendererInputs::default();
        inputs.font_bytes.insert(
            "body".into(),
            Arc::from(&include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf")[..]),
        );
        let renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).unwrap();
        (scene, renderer)
    }

    #[test]
    fn state_cache_and_dormant_admission_respect_owner_scope() {
        let (mut scene, renderer) = fixture();
        scene.schema_version = 19;
        let cache = TextStateCache::default();
        let root = cache
            .digest(&scene, &renderer.inputs, &scene.layers[0], 0, 0)
            .unwrap();
        let mut definition: rve_scene::Composition = serde_json::from_value(json!({
            "id":"dormant", "width":128, "height":64, "duration_frames":8,
            "layers":[], "font_scope":[], "background":[0,0,0,0]
        }))
        .unwrap();
        definition.layers = scene.layers.clone();
        scene.compositions.push(definition);
        // Neither a warm root layout nor inactivity grants access to excluded font IDs.
        assert!(matches!(
            cache.digest_sample_for_owner(
                &scene,
                &renderer.inputs,
                Some("dormant"),
                &scene.layers[0],
                FrameSample::integer(0),
                FrameSample::integer(0)
            ),
            Err(RenderError::MissingFont(_))
        ));
        assert!(matches!(
            validate_inputs(&scene, &renderer.inputs),
            Err(RenderError::MissingFont(_))
        ));
        assert_eq!(
            cache
                .digest(&scene, &renderer.inputs, &scene.layers[0], 0, 0)
                .unwrap(),
            root
        );
    }

    #[test]
    fn shared_legacy_scope_is_hashed_and_built_only_once_for_dormant_owners() {
        let (mut scene, renderer) = fixture();
        scene.schema_version = 18;
        let mut definition: rve_scene::Composition = serde_json::from_value(json!({
            "id":"dormant", "width":128, "height":64, "duration_frames":8,
            "layers":[], "background":[0,0,0,0]
        }))
        .unwrap();
        definition.layers = scene.layers.clone();
        for index in 0..33 {
            definition.id = format!("dormant{index}");
            scene.compositions.push(definition.clone());
        }
        let mut inputs = renderer.inputs.clone();
        let mut padded = inputs.font_bytes["body"].to_vec();
        // Trailing padding keeps the TTF valid while exercising the full permitted font budget.
        padded.resize(32 * 1024 * 1024, 0);
        inputs.font_bytes.insert("body".into(), Arc::from(padded));
        // Per-owner charging would incorrectly exceed 1 GiB although one database is reused.
        validate_inputs(&scene, &inputs).unwrap();
    }

    fn plan(renderer: &mut Renderer, scene: &Scene, local: u64, root: u64) -> PreparedText {
        renderer.root_frame = root;
        prepared_for_renderer(renderer, scene, &scene.layers[0], "fixture", local).unwrap()
    }

    fn cue(scene: &mut Scene, mode: &str) {
        scene.audio = Some(serde_json::from_value(json!({"sample_rate":48000,"channels":1,
            "assets":[],"tracks":[],"word_cues":[{"text":"AB","start_sample":800,"end_sample":2402}]})).unwrap());
        scene.layers[0].karaoke = Some(serde_json::from_value(json!({
            "clock":{"type":"root_audio_word_cues"},"bindings":[{"cue_index":0,"byte_start":0,"byte_end":2}],
            "mode":mode,"before_color":[0,0,1,0.8],"active_color":[1,0,0,0.8],"after_color":[0,1,0,0.8]
        })).unwrap());
    }

    #[test]
    fn fractional_root_samples_drive_half_open_step_and_atomic_sweep_independent_of_local_time() {
        let (mut scene, mut renderer) = fixture();
        cue(&mut scene, "step");
        // Manual floor(48000*frame*1001/60000) oracle: 0,800,1601,2402.
        for (frame, expected) in [
            (0, [0., 0., 0.2, 0.2]),
            (1, [0.2, 0., 0., 0.2]),
            (2, [0.2, 0., 0., 0.2]),
            (3, [0., 0.2, 0., 0.2]),
        ] {
            let state = plan(&mut renderer, &scene, u64::MAX, frame);
            assert_eq!(state.draws.len(), 2);
            for draw in state.draws {
                assert_eq!(draw.color, expected);
            }
        }
        cue(&mut scene, "cluster_sweep");
        let start = plan(&mut renderer, &scene, 7, 1);
        assert!(
            start
                .draws
                .iter()
                .all(|draw| draw.color == [0., 0., 0.2, 0.2])
        );
        let middle = plan(&mut renderer, &scene, 0, 2);
        assert_eq!(middle.draws[0].color, [0.2, 0., 0., 0.2]);
        assert_eq!(middle.draws[1].color, [0., 0., 0.2, 0.2]);
        let end = plan(&mut renderer, &scene, 0, 3);
        assert!(
            end.draws
                .iter()
                .all(|draw| draw.color == [0., 0.2, 0., 0.2])
        );
    }

    #[test]
    fn checked_stagger_above_f64_integer_precision_uses_pose_endpoints_and_preserves_draw_order() {
        let (mut scene, mut renderer) = fixture();
        let base = (1u64 << 53) + 17;
        scene.duration_frames = base + 10;
        let motion = scene.layers[0].text_motion.as_mut().unwrap();
        motion.start_frame = base;
        motion.stagger_frames = 2;
        motion.tracks = serde_json::from_value(json!([{"property":"x","keyframes":[
            {"frame":0,"value":0},{"frame":1,"value":6}]}]))
        .unwrap();
        for (frame, expected) in [
            (base - 1, [0., 0.]),
            (base, [0., 0.]),
            (base + 1, [6., 0.]),
            (base + 3, [6., 6.]),
        ] {
            let state = plan(&mut renderer, &scene, frame, 0);
            assert_eq!(
                state
                    .draws
                    .iter()
                    .map(|draw| draw.affine.x)
                    .collect::<Vec<_>>(),
                expected
            );
        }
        scene.layers[0].text_motion.as_mut().unwrap().order = ClusterOrder::VisualRightToLeft;
        let state = plan(&mut renderer, &scene, base + 1, 0);
        assert_eq!(
            state
                .draws
                .iter()
                .map(|draw| draw.affine.x)
                .collect::<Vec<_>>(),
            [0., 6.]
        );
        assert_eq!(
            state
                .draws
                .iter()
                .map(|draw| state.layout.clusters[draw.cluster].span.start)
                .collect::<Vec<_>>(),
            [0, 1]
        );
    }

    #[test]
    fn pivot_pose_and_framewide_work_limits_apply_before_cluster_rasterization() {
        let (mut scene, mut renderer) = fixture();
        scene.layers[0].text_motion.as_mut().unwrap().tracks = serde_json::from_value(json!([
            {"property":"rotation_degrees","keyframes":[{"frame":0,"value":90}]},
            {"property":"scale_x","keyframes":[{"frame":0,"value":2}]},
            {"property":"x","keyframes":[{"frame":0,"value":4}]}
        ]))
        .unwrap();
        let state = plan(&mut renderer, &scene, 0, 0);
        for draw in &state.draws {
            let anchor = state.layout.clusters[draw.cluster].baseline_center;
            let point = draw.affine.point(anchor[0], anchor[1]);
            assert!((point.0 - anchor[0] - 4.).abs() < 1e-10);
            assert!((point.1 - anchor[1]).abs() < 1e-10);
        }
        renderer.frame_work.text_paint = MAX_TEXT_PAINT_WORK - 1;
        assert!(matches!(
            renderer.prepared_text(&scene, &scene.layers[0], "fixture", 0, 128, 64),
            Err(RenderError::ResourceLimit("text cluster paint work"))
        ));
    }

    #[test]
    fn combining_cluster_glyph_multiplicity_spends_the_framewide_work_budget() {
        let (mut scene, mut renderer) = fixture();
        if let Content::Text { text, .. } = &mut scene.layers[0].content {
            *text = "e\u{301}\u{301}\u{301}\u{301}".into();
        }
        let state = plan(&mut renderer, &scene, 0, 0);
        assert_eq!(state.draws.len(), 1);
        let glyphs = state.layout.clusters[0]
            .glyph_indices
            .iter()
            .filter(|&&index| state.layout.glyphs[index].bitmap.is_some())
            .count();
        assert!(
            glyphs > 1,
            "pinned font must exercise one cluster with multiple masks"
        );
        renderer.frame_work.text_paint = 0;
        renderer
            .prepared_text(&scene, &scene.layers[0], "fixture", 0, 128, 64)
            .unwrap();
        assert_eq!(
            renderer.frame_work.text_paint,
            128 * 64 * (2 + glyphs as u64)
        );
        renderer.frame_work.text_paint = MAX_TEXT_PAINT_WORK - 128 * 64 * 3;
        assert!(matches!(
            renderer.prepared_text(&scene, &scene.layers[0], "fixture", 0, 128, 64),
            Err(RenderError::ResourceLimit("text cluster paint work"))
        ));
    }

    #[test]
    fn rational_cluster_motion_preserves_half_frames_above_integer_float_precision() {
        let (mut scene, mut renderer) = fixture();
        let base = (1u64 << 53) + 17;
        scene.duration_frames = base + 10;
        let motion = scene.layers[0].text_motion.as_mut().unwrap();
        motion.start_frame = base;
        motion.stagger_frames = 2;
        motion.tracks = serde_json::from_value(json!([{"property":"x","keyframes":[
            {"frame":0,"value":0},{"frame":1,"value":8}]}]))
        .unwrap();
        let sample = FrameSample::new(base, 1, 2).unwrap();
        let state = prepared_for_renderer_sample(
            &mut renderer,
            &scene,
            &scene.layers[0],
            "fractional",
            sample,
            FrameSample::integer(0),
        )
        .unwrap();
        // The absolute clock exceeds 2^53, but the local ramp is exactly one half of eight pixels.
        assert_eq!(
            state
                .draws
                .iter()
                .map(|draw| draw.affine.x)
                .collect::<Vec<_>>(),
            [4.0, 0.0]
        );
        let other = prepared_for_renderer_sample(
            &mut renderer,
            &scene,
            &scene.layers[0],
            "fractional",
            FrameSample::new(base, 3, 4).unwrap(),
            FrameSample::integer(0),
        )
        .unwrap();
        assert_ne!(digest_plan(&state), digest_plan(&other));
        let cache = TextStateCache::default();
        assert_eq!(
            cache
                .digest_sample(
                    &scene,
                    &renderer.inputs,
                    &scene.layers[0],
                    sample,
                    FrameSample::integer(0)
                )
                .unwrap(),
            digest_plan(&state)
        );
        for frame in [base, base + 1, base + 3] {
            let integral = plan(&mut renderer, &scene, frame, 0);
            assert_eq!(
                cache
                    .digest(&scene, &renderer.inputs, &scene.layers[0], frame, 0)
                    .unwrap(),
                digest_plan(&integral)
            );
        }
    }

    #[test]
    fn rational_root_cue_boundaries_ignore_fractional_local_reverse_clock() {
        let (mut scene, mut renderer) = fixture();
        cue(&mut scene, "cluster_sweep");
        let cases = [
            (
                FrameSample::new(0, 999, 1000).unwrap(),
                [[0., 0., 0.2, 0.2]; 2],
            ),
            (
                FrameSample::new(2, 1, 2).unwrap(),
                [[0.2, 0., 0., 0.2], [0., 0., 0.2, 0.2]],
            ),
            (
                FrameSample::new(2, 999, 1000).unwrap(),
                [[0.2, 0., 0., 0.2], [0., 0., 0.2, 0.2]],
            ),
            (FrameSample::integer(3), [[0., 0.2, 0., 0.2]; 2]),
        ];
        for (root, colors) in cases {
            let state = prepared_for_renderer_sample(
                &mut renderer,
                &scene,
                &scene.layers[0],
                "root-cue",
                FrameSample::new(7, 3, 4).unwrap(),
                root,
            )
            .unwrap();
            // Root samples are floor(frame * 1001 * 48000 / 60000), not the local child clock.
            assert_eq!(
                state
                    .draws
                    .iter()
                    .map(|draw| draw.color)
                    .collect::<Vec<_>>(),
                colors
            );
        }
    }

    #[test]
    fn cpu_admission_bills_clipped_cluster_boxes_and_validation_reports_the_layer() {
        use crate::prepared::text_paint_work;
        let mut scene: Scene = serde_json::from_value(json!({
            "schema_version":7,"name":"portrait reveal","width":1080,"height":1920,
            "fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,1],
            "fonts":[{"id":"body","path":"body.ttf","family":"Noto Sans"}],
            "layers":[{"id":"reveal","transform":{"x":90,"y":900},
                "content":{"type":"text","text":"The quick brown fox jumps over the lazy dog and runs on",
                    "font":"body","size":70,"max_width":900},
                "color":[1,1,1,1],"text_motion":{"unit":"shaped_cluster"}}]
        })).unwrap();
        let mut inputs = RendererInputs::default();
        inputs.font_bytes.insert(
            "body".into(),
            Arc::from(&include_bytes!("../../../assets/fonts/NotoSans-Regular.ttf")[..]),
        );
        let mut renderer = Renderer::new_with_inputs(&scene, inputs.clone(), Backend::Cpu).unwrap();
        let state = plan(&mut renderer, &scene, 0, 0);
        assert!(state.draws.len() >= 40);
        let matrix = Affine::new(&scene.layers[0].transform).unwrap();
        // Metal's model (and the CPU's former one) bills every cluster two viewports plus its glyphs.
        let viewports = text_paint_work(&state, None, 1080, 1920).unwrap();
        assert_eq!(viewports, 1080 * 1920 * 3 * state.draws.len() as u64);
        assert!(viewports > MAX_TEXT_PAINT_WORK);
        // The CPU clears, samples and paints only each cluster's clipped box.
        let clipped = text_paint_work(&state, Some(matrix), 1080, 1920).unwrap();
        let boxes: u64 = state
            .draws
            .iter()
            .map(|draw| {
                let (b, glyphs) = crate::cluster_coverage_bounds(
                    &state.layout,
                    draw.cluster,
                    compose_affines(matrix, draw.affine),
                    1080,
                    1920,
                );
                2 * u64::from(b[1] - b[0]) * u64::from(b[3] - b[2]) + glyphs
            })
            .sum();
        assert_eq!(clipped, boxes);
        assert!(clipped > 0 && clipped < 1080 * 1920, "{clipped}");
        renderer.prepare_frame(&scene, 1).unwrap();
        assert_eq!(renderer.frame_work.text_paint, clipped);
        assert_eq!(crate::preflight_text_paint(&scene, &inputs), Ok(()));
        // A missing captured font must fail admission instead of skipping preflight.
        let mut missing_font = inputs.clone();
        missing_font.font_bytes.clear();
        assert!(matches!(
            crate::preflight_text_paint(&scene, &missing_font),
            Err(crate::TextPaintPreflightError::Failed(_))
        ));
        // Audio-driven placement is conservatively billed without requiring eager audio analysis.
        let mut driven = scene.clone();
        driven.schema_version = 16;
        driven.audio = Some(
            serde_json::from_value(json!({
                "sample_rate": 1000, "channels": 1, "assets": [], "tracks": [], "word_cues": []
            }))
            .unwrap(),
        );
        driven.layers[0].audio_driver = Some(
            serde_json::from_value(json!({
                "property": "x", "measure": "peak", "window_samples": 100,
                "gain": 8.0, "bias": 0.0, "min": 0.0, "max": 12.0
            }))
            .unwrap(),
        );
        assert!(matches!(
            crate::preflight_text_paint(&driven, &inputs),
            Err(crate::TextPaintPreflightError::Overrun(_))
        ));
        // Both CPU and GPU backends crop each cluster's pass to its clipped bounds.
        assert_eq!(
            crate::preflight_text_paint_for_backend(&scene, &inputs, Backend::Gpu),
            Ok(())
        );
        // An isolated frame must not be rejected because a later frame exceeds the budget (audio-driven viewport cost).
        let mut delayed = driven.clone();
        delayed.layers[0].text_motion.as_mut().unwrap().tracks =
            serde_json::from_value(json!([{"property":"opacity","keyframes":[
                {"frame":0,"value":0}, {"frame":1,"value":1}
            ]}]))
            .unwrap();
        assert_eq!(
            crate::preflight_text_paint_range(&delayed, &inputs, Backend::Gpu, 0..1),
            Ok(())
        );
        assert!(matches!(
            crate::preflight_text_paint_range(&delayed, &inputs, Backend::Gpu, 1..2),
            Err(crate::TextPaintPreflightError::Overrun(_))
        ));
        assert!(matches!(
            crate::preflight_text_paint_range(&delayed, &inputs, Backend::Gpu, 1..3),
            Err(crate::TextPaintPreflightError::Failed(_))
        ));

        // Clusters magnified to the viewport really cost viewports; validation names the layer on both backends.
        scene.layers[0].text_motion.as_mut().unwrap().tracks = serde_json::from_value(json!([
            {"property":"scale_x","keyframes":[{"frame":0,"value":400}]},
            {"property":"scale_y","keyframes":[{"frame":0,"value":400}]}
        ]))
        .unwrap();
        let mut second = scene.layers[0].clone();
        second.id = "second".into();
        scene.layers.push(second);
        for backend in [Backend::Cpu, Backend::Gpu] {
            let crate::TextPaintPreflightError::Overrun(overrun) =
                crate::preflight_text_paint_for_backend(&scene, &inputs, backend).unwrap_err()
            else {
                panic!("expected {backend:?} budget overrun")
            };
            assert_eq!((overrun.layer_id.as_str(), overrun.frame), ("second", 0));
            assert!(overrun.requested > overrun.allowed && overrun.allowed == MAX_TEXT_PAINT_WORK);
            assert!(
                overrun.to_string().starts_with(
                    "layer \"second\": resource limit: exposure text cluster paint work: frame 0 requests"
                ),
                "{overrun}"
            );
        }
        let mut renderer = Renderer::new_with_inputs(&scene, inputs, Backend::Cpu).unwrap();
        assert!(matches!(
            renderer.prepare_frame(&scene, 0),
            Err(RenderError::ResourceLimit(
                "exposure text cluster paint work"
            ))
        ));
    }
}
