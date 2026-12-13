//! CPU reference execution of linear paint, ordered effects and inline masks.

use crate::paint::{GradientPlan, coverage_bounds, gaussian_kernel, raster_bounds, set_bounds};
use crate::{
    Affine, Content, Frame, PreparedFrame, RenderError, Renderer, Scene, composite_glyph_coverage,
    frame_pixel_count, linear_to_srgb, over, premultiply_srgb, quantize, rounded_rectangle,
};
use rve_scene::{Effect, EvaluatedVisual, FrameSample, Gradient, SampleEdge, VisualView};
use tiny_skia::{Mask, PathBuilder};

// Sample adjacent pixels before enabling reuse; noisy imagery retains a direct loop.
fn encode_nondithered(pixels: &[[f32; 4]], rgba: &mut Vec<u8>) {
    let probes = pixels.len().saturating_sub(1).min(16);
    let repeated = (0..probes)
        .filter(|&probe| {
            let index = probe * (pixels.len() - 2) / (probes - 1).max(1);
            pixels[index] == pixels[index + 1]
        })
        .count();
    if probes != 0 && repeated * 4 >= probes * 3 {
        // Reuse only equal complete linear pixels. The selector never substitutes
        // an unverified color, and coordinate-dependent dithering bypasses this path.
        let mut previous = [f32::NAN; 4];
        let mut code = [0; 4];
        for &pixel in pixels {
            if pixel != previous {
                code = encode_linear_pixel(pixel);
                previous = pixel;
            }
            rgba.extend_from_slice(&code);
        }
    } else {
        for &pixel in pixels {
            rgba.extend_from_slice(&encode_linear_pixel(pixel));
        }
    }
}

#[inline]
fn encode_linear_pixel(pixel: [f32; 4]) -> [u8; 4] {
    let alpha = pixel[3].clamp(0.0, 1.0);
    let mut code = [0; 4];
    for channel in 0..3 {
        code[channel] = quantize(linear_to_srgb(if alpha > 0.0 {
            pixel[channel] / alpha
        } else {
            0.0
        }));
    }
    code[3] = quantize(alpha);
    code
}

const MAX_CPU_FRAME_BYTES: usize = 1024 * 1024 * 1024;

#[derive(Default)]
pub(super) struct CpuResources {
    width: u32,
    height: u32,
    pixels: Vec<[f32; 4]>,
    layer: Vec<[f32; 4]>,
    scratch_a: Vec<[f32; 4]>,
    scratch_b: Vec<[f32; 4]>,
    coverage: Option<Mask>,
    text_alpha: Vec<f32>,
    temporal_sum: Vec<[f32; 4]>,
    rendered_samples: u64,
    native3d_headroom: u64,
    // Drop GPU history with its renderer, before graphics thread-local teardown.
    cinema_history: Option<crate::scene3d::cinema::History>,
}

impl CpuResources {
    pub(crate) fn preparation_live_bytes(&self) -> Result<usize, RenderError> {
        self.reserved_bytes()
    }

    pub(crate) fn release_preparation_targets(&mut self) {
        // No CPU render is active during preparation, so all reusable target planes can end here.
        *self = Self::default();
    }

    pub(crate) fn release_obsolete_preparation_targets(
        &mut self,
        width: u32,
        height: u32,
        temporal: bool,
        optional_scratch: bool,
        compact_paint: bool,
    ) {
        // Asset preparation may allocate before render_prepared; obsolete planes must end here.
        if self.width != width || self.height != height {
            *self = Self::default();
        } else if !temporal {
            self.temporal_sum = Vec::new();
        }
        if !optional_scratch {
            // A scratch-free scene must not keep a prior scene's filter planes through decoding.
            self.scratch_a = Vec::new();
            self.scratch_b = Vec::new();
        }
        if compact_paint {
            // Image/native-only roots never consume coverage or glyph alpha during painting.
            if self
                .coverage
                .as_ref()
                .is_some_and(|mask| mask.data().len() != 1)
            {
                self.coverage = None;
            }
            self.text_alpha = Vec::new();
        }
    }

    pub(crate) fn temporal_bytes(&self) -> usize {
        self.temporal_sum.capacity() * std::mem::size_of::<[f32; 4]>()
    }

    pub(crate) fn temporal_sample_count(&self) -> u64 {
        self.rendered_samples
    }

    #[cfg(test)]
    pub(super) fn allocated_pixels(&self) -> usize {
        self.pixels.len()
    }

    #[cfg(test)]
    pub(super) fn allocated_filter_pixels(&self) -> usize {
        self.scratch_a.len() + self.scratch_b.len()
    }

    #[cfg(all(test, feature = "gpu"))]
    pub(super) fn linear_pixel(&self, x: usize, y: usize) -> [f32; 4] {
        self.pixels[y * self.width as usize + x]
    }

    #[cfg(all(test, feature = "gpu"))]
    pub(super) fn source_linear_pixel(&self, x: usize, y: usize) -> [f32; 4] {
        self.layer[y * self.width as usize + x]
    }

    pub(crate) fn preflight_prepared(
        &self,
        renderer: &Renderer,
        scene: &Scene,
        prepared: &PreparedFrame<'_>,
    ) -> Result<u64, RenderError> {
        let count = frame_pixel_count(scene.width, scene.height)?;
        // A simple native viewport never allocates filter planes. Keep the full
        // legacy bound for all other trees and any previously retained scratch.
        let simple_native = prepared.native3d_source_allowance() != 0
            && !prepared.is_temporal()
            && self.scratch_a.capacity() == 0
            && self.scratch_b.capacity() == 0
            && self.temporal_sum.capacity() == 0
            && prepared.trees().iter().all(tree_needs_no_optional_scratch);
        let bytes = if simple_native {
            count
                .checked_mul(41)
                .ok_or(RenderError::ResourceLimit("CPU target bytes"))?
        } else {
            prepared.trees().iter().try_fold(0usize, |maximum, tree| {
                Ok::<_, RenderError>(maximum.max(peak_float_bytes(tree)?))
            })?
        };
        let temporal_bytes = if prepared.is_temporal() {
            count
                .checked_mul(16)
                .ok_or(RenderError::ResourceLimit("CPU temporal target bytes"))?
        } else {
            0
        };
        // Different-sized targets are dropped before allocation; same-sized retained capacity remains live.
        let existing_bytes = if self.width == scene.width && self.height == scene.height {
            self.reserved_bytes()?
        } else {
            0
        };
        let nominal_root = count
            .checked_mul(if simple_native { 37 } else { 69 })
            .and_then(|n| n.checked_add(temporal_bytes))
            .ok_or(RenderError::ResourceLimit("CPU target bytes"))?;
        let reserved = bytes
            .checked_add(temporal_bytes)
            .and_then(|n| n.checked_add(prepared.metadata_bytes()))
            .and_then(|n| n.checked_add(existing_bytes.saturating_sub(nominal_root)))
            .and_then(|n| n.checked_add(renderer.retained_memory_allowance()))
            // A frame whose prepared images were evicted may decode again while targets are live.
            .and_then(|n| n.checked_add(prepared.runtime_raster_reserve(&renderer.asset_cache)))
            .and_then(|n| n.checked_add(prepared.native3d_source_allowance()))
            .filter(|total| *total <= MAX_CPU_FRAME_BYTES)
            .ok_or(RenderError::ResourceLimit(
                "CPU live targets and caches (1 GiB)",
            ))?;
        let headroom = (MAX_CPU_FRAME_BYTES - reserved) as u64;
        prepared.preflight_cpu_native3d(headroom, &renderer.inputs)?;
        Ok(headroom)
    }

    pub fn render_prepared(
        &mut self,
        renderer: &mut Renderer,
        scene: &Scene,
        prepared: &PreparedFrame<'_>,
    ) -> Result<Frame, RenderError> {
        self.rendered_samples = 0;
        let count = frame_pixel_count(scene.width, scene.height)?;
        if self.width != scene.width || self.height != scene.height {
            // Release the previous resolution before admitting any replacement storage.
            *self = Self::default();
        }
        if !prepared.is_temporal() {
            self.temporal_sum.clear();
            self.temporal_sum.shrink_to_fit();
        }
        let native_headroom = self.preflight_prepared(renderer, scene, prepared)?;
        self.ensure_dimensions(
            scene.width,
            scene.height,
            count,
            prepared.trees().iter().all(tree_uses_compact_paint),
        )?;
        self.native3d_headroom = native_headroom;
        if prepared.is_temporal() {
            self.temporal_sum.resize(count, [0.; 4]);
            self.temporal_sum.fill([0.; 4]);
        }
        for (index, tree) in prepared.trees().iter().enumerate() {
            if let Err(error) = self.render_float(renderer, scene, tree, "root", prepared, index) {
                self.temporal_sum.fill([0.; 4]);
                return Err(error);
            }
            self.rendered_samples += 1;
            if prepared.is_temporal() {
                // Fixed midpoint order sums unscaled linear-premultiplied samples, never RGBA8.
                for (sum, pixel) in self.temporal_sum.iter_mut().zip(&self.pixels) {
                    for channel in 0..4 {
                        sum[channel] += pixel[channel];
                    }
                }
            }
        }
        if prepared.is_temporal() {
            let reciprocal = 1.0 / prepared.trees().len() as f32;
            for (pixel, sum) in self.pixels.iter_mut().zip(&self.temporal_sum) {
                for channel in 0..4 {
                    pixel[channel] = sum[channel] * reciprocal;
                }
            }
        }
        let mut rgba = Vec::with_capacity(count * 4);
        let dither = scene
            .output
            .as_ref()
            .and_then(|output| output.dither)
            .is_some();
        if let Some(canvas) = scene
            .output
            .as_ref()
            .and_then(|output| output.pixel_canvas.as_ref())
        {
            let palette = prepared
                .owner_palette(0, "root")
                .ok_or_else(|| RenderError::Graph("missing root pixel palette".into()))?;
            for y in 0..scene.height {
                for x in 0..scene.width {
                    let source = crate::pixel::grid_source([x, y], canvas.cell_px, [0, 0]);
                    let source =
                        self.pixels[source[1] as usize * scene.width as usize + source[0] as usize];
                    let code = if source[3] < canvas.alpha_threshold {
                        [0; 4]
                    } else {
                        palette.entries[palette.nearest(source)?].rgba.to_le_bytes()
                    };
                    rgba.extend_from_slice(&code);
                }
            }
            return Ok(Frame {
                width: scene.width,
                height: scene.height,
                rgba,
            });
        }
        if !dither {
            encode_nondithered(&self.pixels, &mut rgba);
            return Ok(Frame {
                width: scene.width,
                height: scene.height,
                rgba,
            });
        }
        for (index, pixel) in self.pixels.iter().enumerate() {
            let alpha = pixel[3].clamp(0.0, 1.0);
            let alpha_code = quantize(alpha);
            for channel in &pixel[..3] {
                let encoded = linear_to_srgb(if alpha > 0.0 { *channel / alpha } else { 0.0 });
                rgba.push(if dither {
                    // The root alone selects spatial byte codes; child surfaces remain linear floats.
                    if alpha_code == 0 {
                        0
                    } else {
                        crate::fx::dither_code(
                            encoded,
                            index as u32 % scene.width,
                            (index / scene.width as usize) as u32,
                        )
                    }
                } else {
                    quantize(encoded)
                });
            }
            rgba.push(alpha_code);
        }
        Ok(Frame {
            width: scene.width,
            height: scene.height,
            rgba,
        })
    }

    fn reserved_bytes(&self) -> Result<usize, RenderError> {
        let vectors = [
            &self.pixels,
            &self.layer,
            &self.scratch_a,
            &self.scratch_b,
            &self.temporal_sum,
        ];
        vectors
            .iter()
            .try_fold(std::mem::size_of::<Self>(), |bytes, v| {
                bytes.checked_add(v.capacity().checked_mul(16)?)
            })
            .and_then(|bytes| bytes.checked_add(self.text_alpha.capacity().checked_mul(4)?))
            .and_then(|bytes| {
                bytes.checked_add(self.coverage.as_ref().map_or(0, |mask| mask.data().len()))
            })
            .ok_or(RenderError::ResourceLimit("CPU retained target bytes"))
    }

    fn ensure_dimensions(
        &mut self,
        width: u32,
        height: u32,
        count: usize,
        compact_paint: bool,
    ) -> Result<(), RenderError> {
        if self.width != width || self.height != height {
            let native3d_headroom = self.native3d_headroom;
            *self = Self::default();
            self.native3d_headroom = native3d_headroom;
            self.width = width;
            self.height = height;
            self.pixels = vec![[0.; 4]; count];
            self.layer = vec![[0.; 4]; count];
        }
        if compact_paint {
            self.text_alpha = Vec::new();
            if self
                .coverage
                .as_ref()
                .is_none_or(|mask| mask.data().len() != 1)
            {
                // raster_content's image/native branches do not use this placeholder.
                self.coverage = Some(
                    Mask::new(1, 1)
                        .ok_or(RenderError::ResourceLimit("CPU coverage placeholder"))?,
                );
            }
        } else {
            self.text_alpha.resize(count, 0.0);
            if self
                .coverage
                .as_ref()
                .is_none_or(|mask| mask.width() != width || mask.height() != height)
            {
                self.coverage = Some(
                    Mask::new(width, height)
                        .ok_or(RenderError::ResourceLimit("CPU coverage dimensions"))?,
                );
            }
        }
        Ok(())
    }
    fn render_float(
        &mut self,
        renderer: &mut Renderer,
        scene: &Scene,
        tree: &EvaluatedVisual<'_, FrameSample>,
        path: &str,
        prepared: &PreparedFrame<'_>,
        sample_index: usize,
    ) -> Result<(), RenderError> {
        let visual = tree.visual;
        let frame = tree.frame;
        let count = frame_pixel_count(visual.width, visual.height)?;
        let mut visible = Vec::new();
        for evaluated in &tree.layers {
            let layer = evaluated.layer;
            if matches!(layer.content, Content::Composition { .. }) && evaluated.child.is_none() {
                continue;
            }
            let key = crate::scoped_layer_key(path, &layer.id);
            let placement = prepared.placement(sample_index, &key)?;
            // Empty sources require no child surfaces, scratch filters or inline mask work.
            if !placement.is_empty() {
                visible.push((evaluated, key, placement));
            }
        }
        let effects = visible.iter().any(|(item, _, _)| {
            item.layer.backdrop.is_some() || item.layer.effects.iter().any(effect_active)
        });
        let mask = visible.iter().any(|(item, _, _)| item.layer.mask.is_some());
        self.ensure_dimensions(
            visual.width,
            visual.height,
            count,
            tree_uses_compact_paint(tree),
        )?;
        if effects || mask {
            self.scratch_a.resize(count, [0.0; 4]);
        } else {
            self.scratch_a.clear();
            self.scratch_a.shrink_to_fit();
        }
        if effects {
            self.scratch_b.resize(count, [0.0; 4]);
        } else {
            self.scratch_b.clear();
            self.scratch_b.shrink_to_fit();
        }
        self.pixels.fill(premultiply_srgb(visual.background));
        for (evaluated, key, placement) in visible {
            let layer = evaluated.layer;
            let transform = placement.transform;
            let affine = placement.affine;
            let child_pixels = if let Some(child) = &evaluated.child {
                // Only live ancestors and this child survive the depth-first render stack.
                let mut resources = CpuResources {
                    native3d_headroom: self.native3d_headroom,
                    ..CpuResources::default()
                };
                resources.render_float(renderer, scene, child, &key, prepared, sample_index)?;
                Some((child.visual, resources.pixels))
            } else {
                None
            };
            let bounds = raster_content(
                renderer,
                scene,
                visual,
                &key,
                prepared,
                sample_index,
                self.native3d_headroom,
                &mut self.cinema_history,
                &layer.content,
                affine,
                layer.color,
                layer.gradient.as_ref(),
                child_pixels
                    .as_ref()
                    .map(|(view, pixels)| (*view, pixels.as_slice())),
                Some(layer),
                &mut self.layer,
                self.coverage.as_mut().unwrap(),
                &mut self.text_alpha,
            )?;
            for (effect_index, effect) in layer.effects.iter().enumerate() {
                if effect_active(effect) {
                    if apply_pixel_effect(
                        effect,
                        prepared.effect_palette(sample_index, &key, effect_index),
                        visual.width,
                        visual.height,
                        &mut self.layer,
                        &mut self.scratch_a,
                    )? {
                        continue;
                    }
                    apply_effect(
                        effect,
                        crate::layer_effect_has_downstream_agx(layer, effect_index),
                        renderer,
                        visual.width,
                        visual.height,
                        visual.seed,
                        frame,
                        layer.local_sample(frame).ok_or_else(|| {
                            RenderError::Validation("inactive effect clock".into())
                        })?,
                        &mut self.layer,
                        &mut self.scratch_a,
                        &mut self.scratch_b,
                    )?;
                }
            }
            if let Some(mask) = &layer.mask {
                let (transform, affine) = placement.mask.expect("placement evaluates inline mask");
                let mask_key = crate::scoped_mask_key(&key);
                raster_content(
                    renderer,
                    scene,
                    visual,
                    &mask_key,
                    prepared,
                    sample_index,
                    self.native3d_headroom,
                    &mut self.cinema_history,
                    &mask.content,
                    affine,
                    [1.0; 4],
                    None,
                    None,
                    None,
                    &mut self.scratch_a,
                    self.coverage.as_mut().unwrap(),
                    &mut self.text_alpha,
                )?;
                for (source, mask_pixel) in self.layer.iter_mut().zip(&self.scratch_a) {
                    let alpha = (mask_pixel[3] * transform.opacity as f32).clamp(0.0, 1.0);
                    let amount = if mask.invert { 1.0 - alpha } else { alpha };
                    for channel in source {
                        *channel *= amount;
                    }
                }
            }
            let opacity = transform.opacity as f32;
            if let Some(backdrop) = &layer.backdrop {
                // Snapshot lower siblings only after the source mask has finished using scratch A.
                self.scratch_a.copy_from_slice(&self.pixels);
                if backdrop.sigma > 0.0 {
                    let weights = gaussian_kernel(backdrop.sigma)?;
                    blur_pass(
                        &self.scratch_a,
                        &mut self.scratch_b,
                        visual.width,
                        visual.height,
                        &weights,
                        true,
                    );
                    blur_pass(
                        &self.scratch_b,
                        &mut self.scratch_a,
                        visual.width,
                        visual.height,
                        &weights,
                        false,
                    );
                }
                let tint = premultiply_srgb(backdrop.tint);
                let local = layer
                    .local_sample(frame)
                    .ok_or_else(|| RenderError::Validation("inactive backdrop clock".into()))?;
                let mut field = backdrop.refraction.as_ref().map(|config| {
                    crate::fx::DisplacementField::new(
                        visual.seed ^ config.seed,
                        config.clock.tick_sample(frame, local, config.hold_frames),
                        config.cell_size_px as f32,
                    )
                });
                for y in 0..visual.height {
                    for x in 0..visual.width {
                        let index = y as usize * visual.width as usize + x as usize;
                        let mut point = [x as f32 + 0.5, y as f32 + 0.5];
                        let mut edge = SampleEdge::Transparent;
                        if let (Some(config), Some(field)) = (&backdrop.refraction, &mut field) {
                            let offset = field.at(point);
                            for axis in 0..2 {
                                point[axis] += offset[axis] * config.amplitude_px[axis] as f32;
                            }
                            edge = config.edge;
                        }
                        let mut glass = crate::fx::bilinear(
                            &self.scratch_a,
                            visual.width,
                            visual.height,
                            point,
                            edge,
                        );
                        over(&mut glass, tint);
                        let amount = (self.layer[index][3] * opacity).clamp(0.0, 1.0);
                        for (destination, filtered) in self.pixels[index].iter_mut().zip(glass) {
                            *destination = *destination * (1.0 - amount) + filtered * amount;
                        }
                    }
                }
                continue;
            }
            // Effects can spread a layer; a mask only scales it, so zero pixels stay zero.
            let clip = if layer.effects.iter().any(effect_active) {
                [0, visual.width, 0, visual.height]
            } else {
                bounds
            };
            for y in clip[2] as usize..clip[3] as usize {
                let row = y * visual.width as usize;
                let span = row + clip[0] as usize..row + clip[1] as usize;
                for (destination, source) in
                    self.pixels[span.clone()].iter_mut().zip(&self.layer[span])
                {
                    if source[3] > 0.0 {
                        over(destination, source.map(|channel| channel * opacity));
                    }
                }
            }
        }
        if path != "root"
            && let Some(canvas) = visual.pixel_canvas
        {
            self.scratch_a.resize(count, [0.0; 4]);
            self.scratch_a.copy_from_slice(&self.pixels);
            let palette = prepared
                .owner_palette(sample_index, path)
                .ok_or_else(|| RenderError::Graph("missing child pixel palette".into()))?;
            for y in 0..visual.height {
                for x in 0..visual.width {
                    let source = crate::pixel::grid_source([x, y], canvas.cell_px, [0, 0]);
                    let source = self.scratch_a
                        [source[1] as usize * visual.width as usize + source[0] as usize];
                    self.pixels[y as usize * visual.width as usize + x as usize] =
                        palette.quantize(source, Some(canvas.alpha_threshold))?;
                }
            }
        }
        Ok(())
    }
}

// Inspect every evaluated layer, not only the currently visible placement subset.
fn tree_needs_no_optional_scratch(tree: &EvaluatedVisual<'_, FrameSample>) -> bool {
    tree.visual.pixel_canvas.is_none()
        && tree.layers.iter().all(|entry| {
            let layer = entry.layer;
            entry.child.is_none()
                && !matches!(layer.content, Content::Composition { .. })
                && layer.mask.is_none()
                && layer.effects.is_empty()
                && layer.backdrop.is_none()
        })
}

pub(crate) fn scene_needs_no_optional_scratch(scene: &Scene) -> bool {
    // Raw root layers suffice only without compositions; masks and pixel grids also need scratch.
    scene
        .output
        .as_ref()
        .and_then(|output| output.pixel_canvas.as_ref())
        .is_none()
        && scene.layers.iter().all(|layer| {
            !matches!(layer.content, Content::Composition { .. })
                && layer.mask.is_none()
                && layer.effects.is_empty()
                && layer.backdrop.is_none()
        })
}

fn compact_paint_layer(layer: &rve_scene::Layer) -> bool {
    matches!(
        layer.content,
        Content::Image { .. }
            | Content::Scene3d { .. }
            | Content::Scene3dTextured { .. }
            | Content::Scene3dAsset(_)
    ) && layer.mask.is_none()
        && layer.effects.is_empty()
        && layer.backdrop.is_none()
        && layer.text_motion.is_none()
        && layer.karaoke.is_none()
}

pub(crate) fn scene_uses_compact_paint(scene: &Scene) -> bool {
    // Inspect declarations, including dormant layers, before decoding any new asset.
    scene
        .output
        .as_ref()
        .and_then(|output| output.pixel_canvas.as_ref())
        .is_none()
        && scene.layers.iter().all(compact_paint_layer)
}

fn tree_uses_compact_paint(tree: &EvaluatedVisual<'_, FrameSample>) -> bool {
    tree.visual.pixel_canvas.is_none()
        && tree
            .layers
            .iter()
            .all(|entry| entry.child.is_none() && compact_paint_layer(entry.layer))
}

// Conservative peak includes accumulator, layer, both filter scratch planes, coverage, text and root bytes.
fn peak_float_bytes(tree: &EvaluatedVisual<'_, FrameSample>) -> Result<usize, RenderError> {
    let own = frame_pixel_count(tree.visual.width, tree.visual.height)?
        .checked_mul(73)
        .ok_or(RenderError::ResourceLimit("CPU target bytes"))?;
    let mut child_peak = 0;
    for child in tree
        .layers
        .iter()
        .filter_map(|layer| layer.child.as_deref())
    {
        child_peak = child_peak.max(peak_float_bytes(child)?);
    }
    own.checked_add(child_peak)
        .ok_or(RenderError::ResourceLimit("CPU live target bytes"))
}

#[allow(clippy::too_many_arguments)]
fn raster_content(
    renderer: &mut Renderer,
    scene: &Scene,
    visual: VisualView<'_>,
    key: &str,
    prepared: &PreparedFrame<'_>,
    sample_index: usize,
    native3d_headroom: u64,
    cinema_history: &mut Option<crate::scene3d::cinema::History>,
    content: &Content,
    affine: Affine,
    color: [f32; 4],
    paint: Option<&Gradient>,
    child: Option<(VisualView<'_>, &[[f32; 4]])>,
    text_features: Option<&rve_scene::Layer>,
    target: &mut [[f32; 4]],
    coverage: &mut Mask,
    text_alpha: &mut [f32],
) -> Result<[u32; 4], RenderError> {
    target.fill([0.0; 4]);
    let row_width = visual.width as usize;
    // Columns [0]..[1] and rows [2]..[3] that may hold a nonzero pixel; everything else stays
    // exactly the [0.0; 4] written above, which is what every skipped iteration produced.
    let mut bounds = [0, visual.width, 0, visual.height];
    if affine.determinant().abs() < f64::MIN_POSITIVE {
        return Ok(bounds);
    }
    let inverse = crate::paint::inverse(affine)?;
    let plan = paint.map(GradientPlan::new);
    if text_features.is_some_and(|layer| layer.text_motion.is_some() || layer.karaoke.is_some()) {
        let text = prepared.prepared_text(sample_index, key)?;
        for draw in &text.draws {
            let matrix = crate::text_plan::compose_affines(affine, draw.affine);
            matrix.raster_transform()?;
            if matrix.determinant().abs() < f64::MIN_POSITIVE {
                continue;
            }
            let _ = crate::paint::inverse(matrix)?;
            // The same clipped glyph bounds used by sampling cover every scratch pixel read below.
            // Clearing each current union also handles scratch left by earlier layers or frames.
            let (cluster_bounds, _) = crate::cluster_coverage_bounds(
                &text.layout,
                draw.cluster,
                matrix,
                visual.width,
                visual.height,
            );
            let glyph_indices = &text.layout.clusters[draw.cluster].glyph_indices;
            for y in cluster_bounds[2] as usize..cluster_bounds[3] as usize {
                let row = y * row_width;
                text_alpha[row + cluster_bounds[0] as usize..row + cluster_bounds[1] as usize]
                    .fill(0.0);
            }
            for &glyph in glyph_indices {
                if let Some(bitmap) = &text.layout.glyphs[glyph].bitmap {
                    composite_glyph_coverage(
                        text_alpha,
                        visual.width,
                        visual.height,
                        bitmap,
                        matrix,
                    );
                }
            }
            // Assemble each whole cluster once in linear light, then apply the ordinary layer stack.
            for y in cluster_bounds[2]..cluster_bounds[3] {
                for x in cluster_bounds[0]..cluster_bounds[1] {
                    let index = y as usize * visual.width as usize + x as usize;
                    let coverage = text_alpha[index];
                    if coverage > 0.0 {
                        let (local_x, local_y) =
                            affine.inverse_point(f64::from(x) + 0.5, f64::from(y) + 0.5);
                        let modulation = plan
                            .as_ref()
                            .map_or([1.0; 4], |plan| plan.at(local_x, local_y));
                        let source = std::array::from_fn(|channel| {
                            draw.color[channel] * coverage * modulation[channel]
                        });
                        over(&mut target[index], source);
                    }
                }
            }
        }
        return Ok(bounds);
    }
    let footprint = [
        0.5 * f64::from(inverse[0].abs() + inverse[2].abs()),
        0.5 * f64::from(inverse[1].abs() + inverse[3].abs()),
    ];
    match content {
        Content::Scene3d { .. } | Content::Scene3dTextured { .. } | Content::Scene3dAsset(_) => {
            let (native_width, native_height) = match content {
                Content::Scene3d { scene } | Content::Scene3dTextured { scene, .. } => {
                    (scene.width, scene.height)
                }
                Content::Scene3dAsset(model) => (model.width, model.height),
                _ => return Err(RenderError::Graph("invalid native 3D content".into())),
            };
            let scope = prepared.native3d_scope(sample_index, key)?;
            let textures = match content {
                Content::Scene3dTextured { textures, .. } => Some(textures.as_ref()),
                Content::Scene3dAsset(_) => scope.map(|scope| scope.bindings.as_ref()),
                _ => None,
            };
            let texture_inputs: &dyn crate::inputs::NativeTextureInputs = scope.map_or(
                &renderer.inputs as &dyn crate::inputs::NativeTextureInputs,
                |scope| scope,
            );
            let hdr_3d = text_features.is_some_and(|layer| crate::layer_wants_hdr_3d(layer, false));
            let viewport = if renderer.backend() == crate::Backend::Cinema {
                use crate::scene3d::{cinema, environment::LinearLatLong};
                let Content::Scene3d { scene: native } = content else {
                    return Err(RenderError::Validation(
                        "cinema needs embedded scene3d geometry".into(),
                    ));
                };
                // The prepared clock includes nesting, remapping and temporal sample offsets.
                let (clock, duration) = prepared.native_clock(sample_index, key)?;
                let state = rve_scene::scene3d_eval::sample_scene3d(
                    native,
                    clock,
                    duration,
                    &Default::default(),
                    key,
                )
                .map_err(|e| RenderError::Validation(e.to_string()))?;
                let a = state.admission();
                // GPU per pixel: 2x48 guide, 48 paths, 32 scratch, 12 photons,
                // 16 linear output, 16 staging, 16 host copy plus allocation headroom.
                let compute = cinema::uses_gpu(&state);
                let required = a.native_pixels
                    * if compute {
                        272
                    } else if a.native_pixels <= 262144 {
                        288
                    } else {
                        208
                    }
                    + if compute {
                        a.object_vertex_instances * 128 + a.object_triangle_instances * 256
                    } else {
                        0
                    }
                    + cinema::acceleration_bytes(
                        compute,
                        a.native_pixels,
                        a.object_triangle_instances,
                    )
                    + a.object_vertex_instances * 416
                    + a.object_triangle_instances * 512
                    + (72 << 20);
                let remaining = native3d_headroom
                    .checked_sub(required)
                    .ok_or(RenderError::ResourceLimit("cinema frame working set"))?;
                let env = native
                    .environment_asset
                    .as_ref()
                    .map(|id| {
                        let bytes = renderer.inputs.asset_bytes.get(id).ok_or_else(|| {
                            RenderError::Validation(format!("missing environment {id}"))
                        })?;
                        LinearLatLong::from_rgbe(bytes, remaining.min(128 << 20) as usize).map_err(
                            |e| RenderError::Validation(format!("cinema environment {e:?}")),
                        )
                    })
                    .transpose()?;
                let mut options = cinema::Settings {
                    environment: env.as_ref(),
                    samples: 16,
                    bounces: 6,
                    ..Default::default()
                };
                if let Some(atmosphere) = &native.camera.atmosphere {
                    options.fog = atmosphere.fog_density.into();
                    options.fog_rgb = atmosphere.fog_color_rgb.map(f64::from);
                }
                let pixels = cinema::linear(&state, &options, cinema_history)
                    .map_err(RenderError::Validation)?;
                crate::scene3d::cpu::CpuViewport3d::from_scene_linear_pixels(
                    state.size(),
                    pixels,
                    native3d_headroom,
                )
            } else if let Some(textures) = textures {
                #[cfg(feature = "experimental-native3d-mip-cpu")]
                {
                    let (owner, admission) = prepared.native3d_filtered(sample_index, key)?;
                    let total = native3d_headroom
                        .checked_add(owner.retained_bytes())
                        .ok_or(RenderError::ResourceLimit("filtered native CPU headroom"))?;
                    let budget = crate::scene3d::prepare::PreparationBudget3d {
                        remaining_bytes: total,
                        ..crate::scene3d::prepare::PreparationBudget3d::default()
                    };
                    // The owner is already charged in frame metadata; mip memory is additional.
                    let (result, _) =
                        owner.with_mip_chains(budget, |geometry, bound, chains, receipt| {
                            let extra = receipt.peak_bytes.saturating_sub(owner.retained_bytes());
                            let room = native3d_headroom
                                .checked_sub(extra)
                                .ok_or(crate::scene3d::cpu::CpuExecutionError3d::Budget)?;
                            if hdr_3d {
                                crate::scene3d::cpu::CpuViewport3d::render_filtered_scene_linear(
                                    geometry,
                                    textures,
                                    bound,
                                    chains,
                                    texture_inputs,
                                    room,
                                    admission.draw_work,
                                )
                            } else {
                                crate::scene3d::cpu::CpuViewport3d::render_filtered(
                                    geometry,
                                    textures,
                                    bound,
                                    chains,
                                    texture_inputs,
                                    room,
                                    admission.draw_work,
                                )
                            }
                        })?;
                    result
                }
                #[cfg(not(feature = "experimental-native3d-mip-cpu"))]
                {
                    let owner = prepared.native3d_texture(sample_index, key)?;
                    // Preparation already debited this per-draw work from the full exposure.
                    let admitted_work = prepared.native3d_texture_work(sample_index, key)?;
                    if hdr_3d {
                        crate::scene3d::cpu::CpuViewport3d::render_textured_scene_hdr_studio(
                            owner.geometry(),
                            textures,
                            owner.textures(),
                            texture_inputs,
                            native3d_headroom,
                            admitted_work,
                        )
                    } else {
                        crate::scene3d::cpu::CpuViewport3d::render_textured(
                            owner.geometry(),
                            textures,
                            owner.textures(),
                            texture_inputs,
                            native3d_headroom,
                            admitted_work,
                        )
                    }
                }
            } else if hdr_3d {
                crate::scene3d::cpu::CpuViewport3d::render_scene_hdr_studio(
                    prepared.native3d(sample_index, key)?,
                    native3d_headroom,
                )
            } else {
                crate::scene3d::cpu::CpuViewport3d::render(
                    prepared.native3d(sample_index, key)?,
                    native3d_headroom,
                )
            }
            .map_err(|cause| RenderError::Validation(cause.to_string()))?;
            let raster = prepared
                .raster(sample_index, key)
                .ok_or_else(|| RenderError::Graph("missing native 3D raster plan".into()))?;
            let extent = [f64::from(native_width), f64::from(native_height)];
            bounds = raster_bounds(
                raster,
                affine,
                extent,
                footprint,
                visual.width,
                visual.height,
            );
            for y in bounds[2]..bounds[3] {
                for x in bounds[0]..bounds[1] {
                    let (local_x, local_y) =
                        affine.inverse_point(f64::from(x) + 0.5, f64::from(y) + 0.5);
                    target[y as usize * visual.width as usize + x as usize] =
                        crate::paint::sample_raster(
                            raster,
                            viewport.linear_premultiplied(),
                            [x, y],
                            [local_x, local_y],
                            [f64::from(native_width), f64::from(native_height)],
                            footprint,
                        );
                }
            }
        }
        Content::GlyphField { .. } => {
            let field = prepared.glyph_field(sample_index, key)?;
            // Immutable native distances feed the same quarter-sample geometry used by WGSL.
            for y in 0..visual.height {
                for x in 0..visual.width {
                    target[y as usize * visual.width as usize + x as usize] = field.pixel(x, y);
                }
            }
        }
        Content::BrushStroke { .. } => {
            let brush = prepared.brush(sample_index, key)?;
            // Preserve ordered pigment deposition as floats before the ordinary whole-layer paint.
            for y in 0..visual.height {
                for x in 0..visual.width {
                    target[y as usize * visual.width as usize + x as usize] = brush.pixel(x, y);
                }
            }
        }
        Content::LiquidField { .. } => {
            let normalized = prepared.liquid(sample_index, key)?;
            for y in 0..visual.height {
                for x in 0..visual.width {
                    target[y as usize * visual.width as usize + x as usize] =
                        [crate::fx::liquid_coverage(&normalized.field, normalized.inverse, x, y);
                            4];
                }
            }
        }
        Content::Composition { .. } => {
            if let Some((source, pixels)) = child {
                // One plan lookup per layer; it hashed the layer key for every pixel before.
                let raster = prepared
                    .raster(sample_index, key)
                    .ok_or_else(|| RenderError::Graph("missing child raster plan".into()))?;
                let extent = [f64::from(source.width), f64::from(source.height)];
                bounds = raster_bounds(
                    raster,
                    affine,
                    extent,
                    footprint,
                    visual.width,
                    visual.height,
                );
                for y in bounds[2]..bounds[3] {
                    for x in bounds[0]..bounds[1] {
                        let (local_x, local_y) =
                            affine.inverse_point(f64::from(x) + 0.5, f64::from(y) + 0.5);
                        target[y as usize * visual.width as usize + x as usize] =
                            crate::paint::sample_raster(
                                raster,
                                pixels,
                                [x, y],
                                [local_x, local_y],
                                extent,
                                footprint,
                            );
                    }
                }
            }
        }
        Content::Vector { .. } => {
            let vector = prepared.vector(sample_index, key)?;
            bounds = crate::vector::raster(
                &vector,
                coverage,
                text_alpha,
                &mut renderer.frame_work.vector_raster,
            )?;
            // Rasterization already established exact nonzero coverage bounds.
            coverage_region(coverage.data(), target, visual.width, bounds);
        }
        Content::Rect {
            width,
            height,
            radius,
        } => {
            coverage.data_mut().fill(0);
            let source = rounded_rectangle(*width, *height, *radius)?;
            crate::geometry::fill_coverage(&source, affine, coverage)?;
            bounds = coverage_to_target(coverage.data(), target, visual.width, visual.height);
        }
        Content::Circle { radius } => {
            coverage.data_mut().fill(0);
            let source = PathBuilder::from_circle(0.0, 0.0, *radius as f32)
                .ok_or(RenderError::InvalidGeometry)?;
            crate::geometry::fill_coverage(&source, affine, coverage)?;
            bounds = coverage_to_target(coverage.data(), target, visual.width, visual.height);
        }
        Content::Particles { .. } => {
            let contours = prepared.particle_contours(sample_index, key)?;
            crate::geometry::fill_union_coverage_budgeted(
                &contours,
                coverage,
                &mut renderer.frame_work,
            )?;
            bounds = coverage_to_target(coverage.data(), target, visual.width, visual.height);
        }
        Content::Text { .. } => {
            text_alpha.fill(0.0);
            if let Some(canvas) = prepared.canvas_text(sample_index, key) {
                let matrix = crate::text_plan::compose_affines(affine, canvas.affine);
                // Anchor and condensation affect glyphs only; the final paint loop samples the
                // layer affine so gradients stay in their authored Canvas coordinate space.
                for glyph in &canvas.layout.glyphs {
                    if let Some(bitmap) = &glyph.bitmap {
                        composite_glyph_coverage(
                            text_alpha,
                            visual.width,
                            visual.height,
                            bitmap,
                            matrix,
                        );
                    }
                }
            } else {
                let glyphs = prepared.legacy_text(sample_index, key)?;
                for glyph in glyphs.iter() {
                    composite_glyph_coverage(
                        text_alpha,
                        visual.width,
                        visual.height,
                        glyph,
                        affine,
                    );
                }
            }
            // Any nonzero bit pattern counts, so a skipped element is exactly +0.0 either way.
            bounds = set_bounds(text_alpha, visual.width, visual.height, |alpha| {
                alpha.to_bits() != 0
            });
            for y in bounds[2] as usize..bounds[3] as usize {
                let span = y * row_width + bounds[0] as usize..y * row_width + bounds[1] as usize;
                for (pixel, alpha) in target[span.clone()].iter_mut().zip(&text_alpha[span]) {
                    // Strict owners consume completed neutral glyph coverage on the same A8
                    // domain as the GPU coverage surface, before tint, effects or mask use.
                    let alpha = if visual.pixel_canvas.is_some() {
                        f32::from(quantize(*alpha)) / 255.0
                    } else {
                        *alpha
                    };
                    *pixel = [alpha; 4];
                }
            }
        }
        Content::VideoClip {
            asset,
            width,
            height,
            ..
        } => {
            let snapshot = prepared.clip_frame(sample_index, key).ok_or_else(|| {
                RenderError::Clip("missing snapshot for visible clip layer".into())
            })?;
            // The prepared raster peak admits this temporary linear surface beside live targets.
            let linear = crate::paint::linear_image_from_clip_snapshot(
                asset,
                snapshot,
                crate::paint::MAX_DECODED_ASSET_BYTES,
            )?;
            bounds = coverage_bounds(
                affine,
                [0.0; 2],
                [*width, *height],
                footprint,
                visual.width,
                visual.height,
            );
            for y in bounds[2]..bounds[3] {
                for x in bounds[0]..bounds[1] {
                    let (local_x, local_y) =
                        affine.inverse_point(f64::from(x) + 0.5, f64::from(y) + 0.5);
                    target[y as usize * visual.width as usize + x as usize] =
                        crate::paint::sample_pixels(
                            &linear.pixels,
                            linear.width,
                            linear.height,
                            local_x,
                            local_y,
                            *width,
                            *height,
                            footprint,
                        );
                }
            }
        }
        Content::Svg { width, height, .. }
        | Content::Image { width, height, .. }
        | Content::ImageRegion { width, height, .. } => {
            let image = renderer.asset_cache.get(scene, content, &renderer.inputs)?;
            let raster = prepared
                .raster(sample_index, key)
                .ok_or_else(|| RenderError::Graph("missing image raster plan".into()))?;
            bounds = raster_bounds(
                raster,
                affine,
                [*width, *height],
                footprint,
                visual.width,
                visual.height,
            );
            for y in bounds[2]..bounds[3] {
                for x in bounds[0]..bounds[1] {
                    let (local_x, local_y) =
                        affine.inverse_point(f64::from(x) + 0.5, f64::from(y) + 0.5);
                    target[y as usize * visual.width as usize + x as usize] =
                        crate::paint::sample_raster(
                            raster,
                            &image.pixels,
                            [x, y],
                            [local_x, local_y],
                            [*width, *height],
                            footprint,
                        );
                }
            }
        }
        Content::IndexedImage { width, height, .. } => {
            let raster = prepared
                .raster(sample_index, key)
                .ok_or_else(|| RenderError::Graph("missing indexed raster plan".into()))?;
            bounds = raster_bounds(
                raster,
                affine,
                [*width, *height],
                footprint,
                visual.width,
                visual.height,
            );
            for y in bounds[2]..bounds[3] {
                for x in bounds[0]..bounds[1] {
                    let (local_x, local_y) =
                        affine.inverse_point(f64::from(x) + 0.5, f64::from(y) + 0.5);
                    target[y as usize * visual.width as usize + x as usize] =
                        crate::paint::sample_raster(
                            raster,
                            &[],
                            [x, y],
                            [local_x, local_y],
                            [*width, *height],
                            footprint,
                        );
                }
            }
        }
    }
    let tint = premultiply_srgb(color);
    let Some(plan) = plan else {
        // gradient(None) is exactly [1.0; 4] and tint * 1.0 is tint, so the inverse point is unused.
        for y in bounds[2] as usize..bounds[3] as usize {
            let span = y * row_width + bounds[0] as usize..y * row_width + bounds[1] as usize;
            for pixel in &mut target[span] {
                if pixel[3] > 0.0 {
                    for channel in 0..4 {
                        pixel[channel] *= tint[channel];
                    }
                }
            }
        }
        return Ok(bounds);
    };
    let repeats_horizontally = plan.repeats_horizontally(affine);
    let mut cached = None;
    for y in bounds[2]..bounds[3] {
        for x in bounds[0]..bounds[1] {
            let pixel = &mut target[y as usize * visual.width as usize + x as usize];
            if pixel[3] > 0.0 {
                let (local_x, local_y) =
                    affine.inverse_point(f64::from(x) + 0.5, f64::from(y) + 0.5);
                let paint = if repeats_horizontally {
                    plan.at_repeated_position(local_x, local_y, &mut cached)
                } else {
                    plan.at(local_x, local_y)
                };
                for channel in 0..4 {
                    pixel[channel] *= tint[channel] * paint[channel];
                }
            }
        }
    }
    Ok(bounds)
}

// Coverage bytes outside the nonzero box convert to exactly the +0.0 the target already holds.
fn coverage_to_target(
    coverage: &[u8],
    target: &mut [[f32; 4]],
    width: u32,
    height: u32,
) -> [u32; 4] {
    let bounds = set_bounds(coverage, width, height, |alpha| *alpha != 0);
    coverage_region(coverage, target, width, bounds);
    bounds
}

fn coverage_region(coverage: &[u8], target: &mut [[f32; 4]], width: u32, bounds: [u32; 4]) {
    // The same division once per distinct byte instead of once per pixel.
    let table: [f32; 256] = std::array::from_fn(|alpha| f32::from(alpha as u8) / 255.0);
    for y in bounds[2] as usize..bounds[3] as usize {
        let span = y * width as usize + bounds[0] as usize..y * width as usize + bounds[1] as usize;
        for (pixel, alpha) in target[span.clone()].iter_mut().zip(&coverage[span]) {
            *pixel = [table[usize::from(*alpha)]; 4];
        }
    }
}

fn effect_active(effect: &Effect) -> bool {
    match effect {
        // Legacy sigma-zero glow remains an identity, unlike hard shadows and zero-sigma bloom.
        Effect::Blur { sigma } | Effect::Glow { sigma, .. } => *sigma > 0.0,
        Effect::DropShadow { color, .. } => color[3] > 0.0,
        Effect::Bloom { intensity, .. } => *intensity > 0.0,
        Effect::Grain { amount, .. } => *amount > 0.0,
        Effect::Displacement { amplitude_px, .. } => *amplitude_px != [0.0, 0.0],
        Effect::Kernel { .. } => true,
        Effect::PixelGrid { cell_px, .. } => *cell_px != [1, 1],
        Effect::PaletteQuantize { .. } => true,
        Effect::AlphaOutline {
            radius_px, color, ..
        } => *radius_px != 0 && color[3] != 0.0,
    }
}

pub(super) fn apply_pixel_effect(
    effect: &Effect,
    palette: Option<&crate::pixel::PreparedPalette>,
    width: u32,
    height: u32,
    layer: &mut [[f32; 4]],
    snapshot: &mut [[f32; 4]],
) -> Result<bool, RenderError> {
    match effect {
        Effect::PixelGrid {
            cell_px,
            origin_px,
            edge,
        } => {
            if *cell_px == [1, 1] {
                return Ok(true);
            }
            snapshot.copy_from_slice(layer);
            for y in 0..height {
                for x in 0..width {
                    let [mut sx, mut sy] = crate::pixel::grid_source([x, y], *cell_px, *origin_px);
                    if *edge == SampleEdge::Clamp {
                        sx = sx.clamp(0, i64::from(width) - 1);
                        sy = sy.clamp(0, i64::from(height) - 1);
                    }
                    layer[y as usize * width as usize + x as usize] =
                        if sx >= 0 && sy >= 0 && sx < i64::from(width) && sy < i64::from(height) {
                            snapshot[sy as usize * width as usize + sx as usize]
                        } else {
                            [0.0; 4]
                        };
                }
            }
        }
        Effect::PaletteQuantize { alpha, .. } => {
            let palette =
                palette.ok_or_else(|| RenderError::Graph("missing quantizer palette".into()))?;
            let threshold = match alpha {
                rve_scene::PaletteAlpha::Preserve => None,
                rve_scene::PaletteAlpha::Binary { threshold } => Some(*threshold),
            };
            for pixel in layer {
                *pixel = palette.quantize(*pixel, threshold)?;
            }
        }
        Effect::AlphaOutline {
            radius_px,
            threshold,
            color,
            placement,
        } => {
            if *radius_px == 0 || color[3] == 0.0 {
                return Ok(true);
            }
            snapshot.copy_from_slice(layer);
            let radius = i64::from(*radius_px);
            let tint = premultiply_srgb(*color);
            let straight: [f32; 3] =
                std::array::from_fn(|channel| crate::srgb_to_linear(color[channel]));
            for y in 0..height {
                for x in 0..width {
                    let index = y as usize * width as usize + x as usize;
                    let source = snapshot[index];
                    let foreground = source[3] >= *threshold;
                    let (mut dilation, mut erosion) = (false, true);
                    // Exact discrete Euclidean disk, including framebuffer exterior as background.
                    for dy in -radius..=radius {
                        for dx in -radius..=radius {
                            if dx * dx + dy * dy > radius * radius {
                                continue;
                            }
                            let sx = i64::from(x) + dx;
                            let sy = i64::from(y) + dy;
                            let value = sx >= 0
                                && sy >= 0
                                && sx < i64::from(width)
                                && sy < i64::from(height)
                                && snapshot[sy as usize * width as usize + sx as usize][3]
                                    >= *threshold;
                            dilation |= value;
                            erosion &= value;
                        }
                    }
                    let inside = foreground
                        && !erosion
                        && *placement != rve_scene::OutlinePlacement::Outside;
                    let outside = !foreground
                        && dilation
                        && *placement != rve_scene::OutlinePlacement::Inside;
                    let mut result = source;
                    if inside {
                        // Inside tint preserves the source alpha, including fractional glyph coverage.
                        for channel in 0..3 {
                            result[channel] = source[channel] * (1.0 - color[3])
                                + straight[channel] * source[3] * color[3];
                        }
                    }
                    if outside {
                        for channel in 0..4 {
                            result[channel] += tint[channel] * (1.0 - source[3]);
                        }
                    }
                    layer[index] = result;
                }
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
fn apply_effect(
    effect: &Effect,
    hdr_downstream: bool,
    renderer: &Renderer,
    width: u32,
    height: u32,
    visual_seed: u64,
    owner_frame: FrameSample,
    local_frame: FrameSample,
    layer: &mut Vec<[f32; 4]>,
    scratch_a: &mut [[f32; 4]],
    scratch_b: &mut Vec<[f32; 4]>,
) -> Result<(), RenderError> {
    match effect {
        Effect::Blur { sigma } | Effect::Glow { sigma, .. } => {
            let weights = gaussian_kernel(*sigma)?;
            blur_pass(layer, scratch_a, width, height, &weights, true);
            blur_pass(scratch_a, scratch_b, width, height, &weights, false);
            match effect {
                Effect::Blur { .. } => std::mem::swap(layer, scratch_b),
                Effect::Glow {
                    color, intensity, ..
                } => {
                    let glow = premultiply_srgb(*color);
                    for (source, blurred) in layer.iter_mut().zip(scratch_b.iter()) {
                        let alpha = (blurred[3] * glow[3] * *intensity as f32).clamp(0.0, 1.0);
                        let mut behind = if glow[3] > 0.0 {
                            [
                                glow[0] / glow[3] * alpha,
                                glow[1] / glow[3] * alpha,
                                glow[2] / glow[3] * alpha,
                                alpha,
                            ]
                        } else {
                            [0.0; 4]
                        };
                        over(&mut behind, *source);
                        *source = behind;
                    }
                }
                _ => unreachable!(),
            }
        }
        Effect::DropShadow {
            sigma,
            offset,
            color,
        } => {
            if *sigma > 0.0 {
                let weights = gaussian_kernel(*sigma)?;
                blur_pass(layer, scratch_a, width, height, &weights, true);
                blur_pass(scratch_a, scratch_b, width, height, &weights, false);
            } else {
                // Even a hard shadow samples immutable neighbors rather than its own growing output.
                scratch_b.copy_from_slice(layer);
            }
            let color = premultiply_srgb(*color);
            for y in 0..height {
                for x in 0..width {
                    let index = y as usize * width as usize + x as usize;
                    let alpha = crate::fx::bilinear(
                        scratch_b,
                        width,
                        height,
                        [
                            x as f32 + 0.5 - offset[0] as f32,
                            y as f32 + 0.5 - offset[1] as f32,
                        ],
                        SampleEdge::Transparent,
                    )[3];
                    let mut shadow = color.map(|channel| channel * alpha);
                    over(&mut shadow, layer[index]);
                    layer[index] = shadow;
                }
            }
        }
        Effect::Bloom {
            threshold,
            knee,
            sigma,
            intensity,
        } => {
            let threshold = crate::fx::bloom_scalar(*threshold);
            let knee = crate::fx::bloom_scalar(*knee);
            for (source, extracted) in layer.iter().zip(scratch_a.iter_mut()) {
                let alpha = source[3];
                let luminance = if alpha > 0.0 {
                    (source[0] * 0.2126 + source[1] * 0.7152 + source[2] * 0.0722) / alpha
                } else {
                    0.0
                };
                let amount = if alpha <= 0.0 {
                    0.0
                } else if knee == 0.0 {
                    if luminance >= threshold { 1.0 } else { 0.0 }
                } else {
                    let t = ((luminance - threshold + knee) / (2.0 * knee)).clamp(0.0, 1.0);
                    t * t * (3.0 - 2.0 * t)
                };
                *extracted = source.map(|channel| channel * amount);
            }
            if *sigma > 0.0 {
                let weights = gaussian_kernel(*sigma)?;
                blur_pass(scratch_a, scratch_b, width, height, &weights, true);
                blur_pass(scratch_b, scratch_a, width, height, &weights, false);
            }
            for (source, highlight) in layer.iter_mut().zip(scratch_a.iter()) {
                let highlight = highlight.map(|channel| channel * *intensity as f32);
                let h = highlight[3].clamp(0.0, 1.0);
                let alpha = source[3] + h * (1.0 - source[3]);
                let cap = if hdr_downstream { 64.0 * alpha } else { alpha };
                for channel in 0..3 {
                    source[channel] = (source[channel] + highlight[channel]).min(cap);
                }
                source[3] = alpha;
            }
        }
        Effect::Grain {
            amount,
            seed,
            chromatic,
            ..
        } => {
            let tick = effect.tick_sample(owner_frame, local_frame).unwrap();
            for y in 0..height {
                for x in 0..width {
                    let pixel = &mut layer[y as usize * width as usize + x as usize];
                    let alpha = pixel[3];
                    if alpha <= 0.0 {
                        *pixel = [0.0; 4];
                        continue;
                    }
                    // Chromatic mode spends exactly its three declared channel hashes.
                    let mono = if *chromatic {
                        0.0
                    } else {
                        crate::fx::noise(visual_seed ^ seed, tick, x, y, 0)
                    };
                    for (channel, value) in pixel[..3].iter_mut().enumerate() {
                        let noise = if *chromatic {
                            crate::fx::noise(visual_seed ^ seed, tick, x, y, channel as u32)
                        } else {
                            mono
                        };
                        *value = (*value / alpha + *amount as f32 * noise).clamp(0.0, 1.0) * alpha;
                    }
                }
            }
        }
        Effect::Displacement {
            amplitude_px,
            cell_size_px,
            seed,
            edge,
            ..
        } => {
            scratch_a.copy_from_slice(layer);
            let tick = effect.tick_sample(owner_frame, local_frame).unwrap();
            let mut field =
                crate::fx::DisplacementField::new(visual_seed ^ seed, tick, *cell_size_px as f32);
            for y in 0..height {
                for x in 0..width {
                    let point = [x as f32 + 0.5, y as f32 + 0.5];
                    let offset = field.at(point);
                    layer[y as usize * width as usize + x as usize] = crate::fx::bilinear(
                        scratch_a,
                        width,
                        height,
                        [
                            point[0] + offset[0] * amplitude_px[0] as f32,
                            point[1] + offset[1] * amplitude_px[1] as f32,
                        ],
                        *edge,
                    );
                }
            }
        }
        Effect::Kernel {
            kernel,
            parameters,
            seed,
            ..
        } => {
            scratch_a.copy_from_slice(layer);
            let context = crate::kernels::KernelContext {
                width,
                height,
                seed: visual_seed ^ seed,
                tick: effect.tick_sample(owner_frame, local_frame).unwrap(),
            };
            renderer
                .inputs
                .kernels
                .apply(kernel, &context, scratch_a, layer, parameters)?;
        }
        Effect::PixelGrid { .. } | Effect::PaletteQuantize { .. } | Effect::AlphaOutline { .. } => {
            return Err(RenderError::Graph(
                "pixel effect bypassed its prepared CPU pass".into(),
            ));
        }
    }
    Ok(())
}

fn blur_pass(
    source: &[[f32; 4]],
    target: &mut [[f32; 4]],
    width: u32,
    height: u32,
    weights: &[f32],
    horizontal: bool,
) {
    let (width, height) = (width as usize, height as usize);
    if width == 0 || height == 0 {
        return;
    }
    let radius = weights.len() - 1;
    let target = &mut target[..width * height];
    target.fill([0.0; 4]);
    // Every pixel still adds its in-bounds taps in ascending offset order, one tap sweep at a
    // time. A sum that starts at +0.0 is never -0.0, so a finite weight times an all-zero sample
    // adds a signed zero and changes no bit; only such taps are skipped.
    let skip = weights.iter().all(|weight| weight.is_finite());
    let extent = |y: usize| {
        let row = &source[y * width..(y + 1) * width];
        if !skip {
            return (0, width);
        }
        match row.iter().position(|pixel| *pixel != [0.0; 4]) {
            Some(first) => (
                first,
                row.iter().rposition(|pixel| *pixel != [0.0; 4]).unwrap() + 1,
            ),
            None => (0, 0),
        }
    };
    let accumulate = |sums: &mut [[f32; 4]], samples: &[[f32; 4]], weight: f32| {
        for (sum, sample) in sums.iter_mut().zip(samples) {
            for channel in 0..4 {
                sum[channel] += sample[channel] * weight;
            }
        }
    };
    if horizontal {
        for (y, sums) in target.chunks_exact_mut(width).enumerate() {
            let (first, last) = extent(y);
            let row = &source[y * width..(y + 1) * width];
            // Target x reads source x + offset; offsets run from -radius to +radius.
            for tap in 0..=2 * radius {
                // start + tap - radius >= first and end + tap - radius <= last.
                let start = (first + radius).saturating_sub(tap);
                let end = (last + radius).saturating_sub(tap).min(width);
                if start < end {
                    accumulate(
                        &mut sums[start..end],
                        &row[start + tap - radius..end + tap - radius],
                        weights[tap.abs_diff(radius)],
                    );
                }
            }
        }
    } else {
        let extents: Vec<_> = (0..height).map(extent).collect();
        for (y, sums) in target.chunks_exact_mut(width).enumerate() {
            for sy in y.saturating_sub(radius)..=(y + radius).min(height - 1) {
                let (first, last) = extents[sy];
                accumulate(
                    &mut sums[first..last],
                    &source[sy * width + first..sy * width + last],
                    weights[sy.abs_diff(y)],
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn encode_original(pixels: &[[f32; 4]], rgba: &mut Vec<u8>) {
        for pixel in pixels {
            let alpha = pixel[3].clamp(0.0, 1.0);
            for channel in &pixel[..3] {
                rgba.push(quantize(linear_to_srgb(if alpha > 0.0 {
                    *channel / alpha
                } else {
                    0.0
                })));
            }
            rgba.push(quantize(alpha));
        }
    }

    #[test]
    fn nondithered_repeated_encoding_preserves_float_edges_and_unprobed_pixels() {
        let values = [
            0.0,
            -0.0,
            f32::from_bits(1),
            -1.0,
            0.2,
            0.5,
            1.0,
            2.0,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NAN,
        ];
        for alpha in values {
            for color in values {
                let pixel = [color, 0.4, -0.0, alpha];
                let mut pixels = vec![pixel; 257];
                // This change lies outside the sixteen distributed adjacent probes.
                pixels[13] = [0.7, 0.1, 0.3, 0.8];
                let mut expected = Vec::new();
                encode_original(&pixels, &mut expected);
                let mut actual = Vec::new();
                encode_nondithered(&pixels, &mut actual);
                assert_eq!(actual, expected);
            }
        }
        let mut state = 19u32;
        let pixels: Vec<_> = (0..8192)
            .map(|_| {
                std::array::from_fn(|_| {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    f32::from_bits(state)
                })
            })
            .collect();
        for selected in [&pixels[..0], &pixels[..1], &pixels[..2], &pixels[..]] {
            let mut expected = Vec::new();
            encode_original(selected, &mut expected);
            let mut actual = Vec::new();
            encode_nondithered(selected, &mut actual);
            assert_eq!(actual, expected);
        }
    }

    #[test]
    #[ignore = "manual CPU conversion benchmark; no video output"]
    fn benchmark_nondithered_cpu_encoding() {
        let mut scene = scene(
            (0..12)
                .map(|i| {
                    json!({
            "id":format!("panel{i}"),"content":{"type":"rect","width":400,"height":180},
            "transform":{"x":(i%4)*460+30,"y":(i/4)*300+40},
            "color":[0.1+(i as f32)*0.04,0.3,0.8,0.7]})
                })
                .collect(),
        );
        scene.width = 1920;
        scene.height = 1080;
        scene.background = [0.05, 0.07, 0.1, 1.0];
        let mut renderer = Renderer::new_with_inputs(
            &scene,
            crate::RendererInputs::default(),
            crate::Backend::Cpu,
        )
        .unwrap();
        renderer.render(&scene, 0).unwrap();
        let graphics = renderer.cpu.as_ref().unwrap().pixels.clone();
        let mut state = 91u32;
        let noisy: Vec<_> = (0..graphics.len())
            .map(|_| {
                let mut pixel = [0.0; 4];
                for channel in &mut pixel[..3] {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    *channel = (state & 65535) as f32 / 65535.0;
                }
                pixel[3] = 1.0;
                pixel
            })
            .collect();
        for (name, pixels) in [("rendered_graphics", graphics), ("noisy_control", noisy)] {
            let mut expected = Vec::with_capacity(pixels.len() * 4);
            encode_original(&pixels, &mut expected);
            let mut actual = Vec::with_capacity(expected.len());
            encode_nondithered(&pixels, &mut actual);
            assert_eq!(actual, expected);
            let mut old = Vec::new();
            let mut new = Vec::new();
            for round in 0..8 {
                for optimized in if round % 2 == 0 {
                    [false, true]
                } else {
                    [true, false]
                } {
                    actual.clear();
                    let start = std::time::Instant::now();
                    if optimized {
                        encode_nondithered(
                            std::hint::black_box(&pixels),
                            std::hint::black_box(&mut actual),
                        );
                    } else {
                        encode_original(
                            std::hint::black_box(&pixels),
                            std::hint::black_box(&mut actual),
                        );
                    }
                    std::hint::black_box(&actual);
                    let seconds = start.elapsed().as_secs_f64();
                    if optimized {
                        new.push(seconds)
                    } else {
                        old.push(seconds)
                    }
                }
            }
            println!("CPU_ENCODING {name} old={old:?} new={new:?}");
        }
    }

    fn scene(layers: Vec<Value>) -> Scene {
        serde_json::from_value(json!({"schema_version":9,"name":"CPU effects oracles","width":32,"height":24,"fps":{"numerator":30,"denominator":1},"duration_frames":20,"background":[0.0,0.0,0.0,0.0],"fonts":[],"assets":[],"layers":layers})).unwrap()
    }
    fn render(scene: &Scene, frame: u64) -> Frame {
        Renderer::new_with_inputs(scene, crate::RendererInputs::default(), crate::Backend::Cpu)
            .unwrap()
            .render(scene, frame)
            .unwrap()
    }
    fn pixel(frame: &Frame, x: u32, y: u32) -> [u8; 4] {
        frame.rgba[((y * frame.width + x) * 4) as usize..((y * frame.width + x) * 4 + 4) as usize]
            .try_into()
            .unwrap()
    }

    #[test]
    fn scratch_free_tree_guard_rejects_child_compositions_and_pixel_canvases() {
        let is_simple = |value: &Scene| {
            let exposure = value.exposure_plan(0).unwrap();
            let trees = value.evaluate_exposure(&exposure).unwrap();
            trees.iter().all(tree_needs_no_optional_scratch)
        };
        let plain = scene(vec![
            json!({"id":"square","content":{"type":"rect","width":8,"height":8},"color":[1,1,1,1]}),
        ]);
        assert!(is_simple(&plain));
        // Even an empty nested surface is excluded so its later allocations stay conservative.
        let mut wire = serde_json::to_value(&plain).unwrap();
        wire["compositions"] = json!([{"id":"child","width":8,"height":8,"duration_frames":4,"background":[0,0,0,0],"layers":[]}]);
        wire["layers"] = json!([{"id":"group","content":{"type":"composition","composition":"child"},"color":[1,1,1,1]}]);
        let nested: Scene = serde_json::from_value(wire).unwrap();
        nested.validate().unwrap();
        assert!(!is_simple(&nested));
        // A strict pixel canvas is conservative even though the root path currently needs no scratch.
        let mut wire = serde_json::to_value(&plain).unwrap();
        wire["schema_version"] = json!(12);
        wire["output"] = json!({"pixel_canvas":{"cell_px":[1,1],"palette":{"colors":[[0,0,0,255],[255,255,255,255]]}}});
        let canvas: Scene = serde_json::from_value(wire).unwrap();
        canvas.validate().unwrap();
        assert!(!is_simple(&canvas));
    }

    #[test]
    fn hard_shadow_offset_and_translucent_source_follow_linear_over() {
        let scene = scene(vec![
            json!({"id":"shadow","content":{"type":"rect","width":8.0,"height":8.0},"transform":{"x":4.0,"y":4.0},"color":[0.0,0.0,1.0,0.5],"effects":[{"type":"drop_shadow","offset":[4.0,0.0],"sigma":0.0,"color":[1.0,0.0,0.0,1.0]}]}),
        ]);
        let frame = render(&scene, 0);
        assert_eq!(pixel(&frame, 5, 7), [0, 0, 255, 128]);
        assert_eq!(pixel(&frame, 13, 7), [255, 0, 0, 128]);
        let overlap = pixel(&frame, 9, 7);
        assert_eq!(overlap[3], 191);
        assert!(overlap[0].abs_diff(156) <= 1 && overlap[2].abs_diff(213) <= 1);
        assert_eq!(pixel(&frame, 3, 7), [0; 4]);
    }

    #[test]
    fn bloom_extracts_straight_linear_highlights_and_sigma_zero_still_emits() {
        let scene = scene(vec![
            json!({"id":"dark","content":{"type":"rect","width":8.0,"height":8.0},"color":[0.2,0.2,0.2,0.5],"effects":[{"type":"bloom","threshold":0.5,"knee":0.0,"sigma":0.0,"intensity":1.0}]}),
            json!({"id":"bright","content":{"type":"rect","width":8.0,"height":8.0},"transform":{"x":12.0},"color":[0.8,0.8,0.8,0.5],"effects":[{"type":"bloom","threshold":0.5,"knee":0.0,"sigma":0.0,"intensity":1.0}]}),
        ]);
        let frame = render(&scene, 0);
        assert_eq!(pixel(&frame, 4, 4), [51, 51, 51, 128]);
        let bright = pixel(&frame, 16, 4);
        assert_eq!(bright[3], 191);
        assert!(bright[0] > 204 && bright[0] == bright[1] && bright[1] == bright[2]);
    }

    #[test]
    fn seeded_grain_holds_alpha_and_is_seek_order_independent() {
        let scene = scene(vec![
            json!({"id":"grain","content":{"type":"rect","width":32.0,"height":24.0},"color":[0.5,0.5,0.5,0.5],"effects":[{"type":"grain","amount":0.5,"seed":1099511627793_u64,"hold_frames":3,"chromatic":false}]}),
        ]);
        let mut renderer = Renderer::new_with_inputs(
            &scene,
            crate::RendererInputs::default(),
            crate::Backend::Cpu,
        )
        .unwrap();
        let first = renderer.render(&scene, 3).unwrap();
        assert_eq!(first, renderer.render(&scene, 5).unwrap());
        assert_ne!(first, renderer.render(&scene, 6).unwrap());
        assert_eq!(first, renderer.render(&scene, 3).unwrap());
        for p in first.rgba.chunks_exact(4) {
            assert_eq!(p[3], 128);
            assert_eq!(p[0], p[1]);
            assert_eq!(p[1], p[2]);
        }
    }

    #[test]
    fn new_effect_zero_intensities_preserve_legacy_bytes() {
        let original = scene(vec![
            json!({"id":"identity","content":{"type":"circle","radius":6.0},"transform":{"x":8.0,"y":8.0},"color":[0.3,0.5,0.7,0.4]}),
        ]);
        let mut identity = original.clone();
        identity.layers[0].effects = serde_json::from_value(json!([
            {"type":"drop_shadow","offset":[4.0,-3.0],"sigma":2.0,"color":[1.0,0.0,0.0,0.0]},
            {"type":"bloom","threshold":0.0,"knee":0.5,"sigma":3.0,"intensity":0.0},
            {"type":"grain","amount":0.0},
            {"type":"displacement","amplitude_px":[0.0,0.0],"cell_size_px":4.0}
        ]))
        .unwrap();
        assert_eq!(render(&original, 0), render(&identity, 17));
    }

    #[test]
    fn bloom_canonicalizes_underflow_and_subnormals_before_selecting_threshold_branch() {
        for (threshold, knee, expected_alpha) in [
            (0.0, 1e-300, 191),
            (1e-40, 0.0, 191),
            (1e-40, 1e-40, 191),
            (f64::from(f32::MIN_POSITIVE), 0.0, 128),
            (0.0, f64::from(f32::MIN_POSITIVE), 159),
        ] {
            let scene = scene(vec![
                json!({"id":"black","content":{"type":"rect","width":8,"height":8},
                "color":[0,0,0,0.5],"effects":[{"type":"bloom","threshold":threshold,"knee":knee,"sigma":0,"intensity":1}]}),
            ]);
            // Independently: hard extraction of alpha .5 gives .75; a half knee gives .625.
            assert_eq!(pixel(&render(&scene, 0), 4, 4), [0, 0, 0, expected_alpha]);
        }
    }

    #[test]
    fn backdrop_replaces_lower_siblings_once_and_ignores_region_rgb() {
        let mut scene = scene(vec![
            json!({"id":"lower","content":{"type":"rect","width":32.0,"height":24.0},"color":[0.0,0.0,1.0,0.5]}),
            json!({"id":"glass","content":{"type":"rect","width":8.0,"height":8.0},"color":[1.0,0.0,0.0,0.5],"transform":{"x":4.0,"y":4.0,"opacity":0.5},"backdrop":{"sigma":0.0,"tint":[1.0,1.0,1.0,0.5]}}),
        ]);
        let frame = render(&scene, 0);
        let actual = pixel(&frame, 6, 6);
        // D=(0,0,.5,.5), F=(.5,.5,.75,.75), m=.25 gives alpha .5625.
        assert_eq!(actual[3], 143);
        assert!(actual[0].abs_diff(130) <= 1 && actual[1].abs_diff(130) <= 1 && actual[2] == 255);
        assert_eq!(pixel(&frame, 20, 12), [0, 0, 255, 128]);
        scene.layers[1].color = [0.0, 1.0, 0.0, 0.5];
        assert_eq!(frame, render(&scene, 0));
    }

    #[test]
    fn liquid_source_and_independent_mask_use_evaluated_fields() {
        let mut scene = scene(vec![
            json!({"id":"liquid","content":{"type":"liquid_field","field":{"blobs":[{"center":[0.0,0.0],"radius":4.0,"animations":[{"property":"x","keyframes":[{"frame":0,"value":0.0},{"frame":10,"value":8.0}]}]}],"smoothness":2.0,"soft_edge":0.0}},"transform":{"x":8.0,"y":10.0},"color":[0.0,1.0,0.0,1.0]}),
        ]);
        let first = render(&scene, 0);
        assert_eq!(pixel(&first, 8, 10), [0, 255, 0, 255]);
        assert_eq!(pixel(&first, 16, 10), [0; 4]);
        let moved = render(&scene, 10);
        assert_eq!(pixel(&moved, 16, 10), [0, 255, 0, 255]);
        scene.layers[0].mask = Some(serde_json::from_value(json!({"content":{"type":"liquid_field","field":{"blobs":[{"center":[16.0,10.0],"radius":2.0}],"smoothness":0.0,"soft_edge":0.0}}})).unwrap());
        let masked = render(&scene, 10);
        assert_eq!(pixel(&masked, 16, 10), [0, 255, 0, 255]);
        assert_eq!(pixel(&masked, 13, 10), [0; 4]);
    }

    #[test]
    fn tiny_liquid_placement_is_transparent_without_distance_overflow() {
        let scene = scene(vec![
            json!({"id":"tiny","content":{"type":"liquid_field","field":{"blobs":[{"center":[0.0,0.0],"radius":4.0},{"center":[1.0,0.0],"radius":3.0}],"smoothness":2.0,"soft_edge":1.0}},"transform":{"scale_x":1e-30,"scale_y":1e-30},"color":[1.0,1.0,1.0,1.0]}),
        ]);
        assert!(render(&scene, 0).rgba.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn huge_rig_and_tiny_liquid_retain_a_measured_ten_pixel_radius() {
        let mut scene = scene(vec![
            json!({"id":"tiny-local","content":{"type":"liquid_field","field":{"blobs":[{"center":[0.0,0.0],"radius":1e-37}],"smoothness":0.0,"soft_edge":0.0}},"transform":{"scale_x":100.0,"scale_y":100.0},"rig_attachment":{"bone":"d"},"color":[1.0,1.0,1.0,1.0]}),
        ]);
        scene.rig = Some(
            serde_json::from_value(json!({"bones":[
                {"id":"a","rest":{"scale_x":1e9,"scale_y":1e9}},
                {"id":"b","parent":"a","rest":{"scale_x":1e9,"scale_y":1e9}},
                {"id":"c","parent":"b","rest":{"scale_x":1e9,"scale_y":1e9}},
                {"id":"d","parent":"c","rest":{"scale_x":1e9,"scale_y":1e9}}
            ]}))
            .unwrap(),
        );
        let image = render(&scene, 0);
        assert_eq!(pixel(&image, 8, 0), [255; 4]);
        assert_eq!(pixel(&image, 11, 0), [0; 4]);
        let area = image
            .rgba
            .chunks_exact(4)
            .map(|pixel| f32::from(pixel[3]) / 255.0)
            .sum::<f32>();
        assert!(
            (area - std::f32::consts::PI * 25.0).abs() < 2.0,
            "quarter-circle alpha area {area}"
        );
        // A long gradient must not overflow merely because this local field needs normalization.
        scene.layers[0].gradient=Some(serde_json::from_value(json!({"type":"linear","start":[0.0,0.0],"end":[1e9,0.0],"stops":[{"offset":0.0,"color":[1.0,0.0,0.0,1.0]},{"offset":1.0,"color":[0.0,0.0,1.0,1.0]}]})).unwrap());
        assert_eq!(pixel(&render(&scene, 0), 8, 0), [255, 0, 0, 255]);
        scene.layers[0].gradient=Some(serde_json::from_value(json!({"type":"radial","center":[0.0,0.0],"radius":1e-300,"stops":[{"offset":0.0,"color":[1.0,1.0,1.0,1.0]},{"offset":1.0,"color":[0.0,0.0,0.0,1.0]}]})).unwrap());
        let mut renderer = Renderer::new_with_inputs(
            &scene,
            crate::RendererInputs::default(),
            crate::Backend::Cpu,
        )
        .unwrap();
        assert!(matches!(
            renderer.render(&scene, 0),
            Err(RenderError::LiquidDynamicRange)
        ));
    }

    #[test]
    fn displacement_warps_premultiplied_rgba_together_and_repeats_held_clock() {
        let scene = scene(vec![
            json!({"id":"warp","content":{"type":"rect","width":8.0,"height":8.0},"transform":{"x":8.0,"y":8.0},"color":[1.0,0.0,0.0,0.5],"effects":[{"type":"displacement","amplitude_px":[4.0,3.0],"cell_size_px":5.0,"seed":29,"hold_frames":2}]}),
        ]);
        let first = render(&scene, 2);
        assert_eq!(first, render(&scene, 3));
        assert_ne!(first, render(&scene, 4));
        assert!(first.rgba.chunks_exact(4).any(|p| p[3] > 0 && p[3] < 128));
        for p in first.rgba.chunks_exact(4) {
            assert_eq!(p[1], 0);
            assert_eq!(p[2], 0);
            if p[3] > 0 {
                assert_eq!(p[0], 255);
            }
        }
    }

    #[test]
    fn root_dither_preserves_neutrals_and_zeroes_encoded_transparent_rgb() {
        let mut scene = scene(vec![
            json!({"id":"faint","content":{"type":"rect","width":32.0,"height":24.0},"color":[0.5,0.5,0.5,0.001]}),
        ]);
        assert_eq!(pixel(&render(&scene, 0), 4, 4), [128, 128, 128, 0]);
        scene.output =
            Some(serde_json::from_value(json!({"dither":{"type":"ordered_bayer8"}})).unwrap());
        assert_eq!(pixel(&render(&scene, 0), 4, 4), [0; 4]);
        scene.layers[0].color = [0.5, 0.5, 0.5, 1.0];
        let frame = render(&scene, 0);
        let mut codes = std::collections::BTreeSet::new();
        for p in frame.rgba.chunks_exact(4) {
            assert_eq!(p[0], p[1]);
            assert_eq!(p[1], p[2]);
            assert_eq!(p[3], 255);
            codes.insert(p[0]);
        }
        assert_eq!(codes, std::collections::BTreeSet::from([127, 128]));
    }

    fn temporal_rectangle(samples: u8, velocity: f64) -> Scene {
        serde_json::from_value(json!({"schema_version":10,"name":"analytic CPU exposure","width":32,"height":8,
            "fps":{"numerator":60,"denominator":1},"duration_frames":8,"seed":0,"fonts":[],"background":[0,0,0,0],
            "output":{"temporal":{"type":"motion_blur","samples":samples,"shutter":{"numerator":1,"denominator":1}}},
            "layers":[{"id":"moving","content":{"type":"rect","width":4,"height":4},"color":[1,0,0,0.5],"transform":{"y":1},
                "animations":[{"property":"x","keyframes":[{"frame":0,"value":0},{"frame":8,"value":velocity*8.}]}]}]})).unwrap()
    }

    fn rectangle_exposure_coverage(x: u32, y: u32, velocity: f64) -> f64 {
        if !(1..5).contains(&y) {
            return 0.;
        }
        // The primitive integrates clamp(z,0,width); its difference integrates spatial overlap.
        let primitive = |z: f64| {
            if z <= 0. {
                0.
            } else if z < 4. {
                z * z * 0.5
            } else {
                4. * z - 8.
            }
        };
        let lo = 1.5 * velocity;
        let hi = 2.5 * velocity;
        let x = f64::from(x);
        (primitive(x + 1. - lo) - primitive(x + 1. - hi) - primitive(x - lo) + primitive(x - hi))
            / (hi - lo)
    }

    #[test]
    fn cpu_temporal_rectangle_matches_independent_piecewise_exposure_and_conserves_area() {
        for samples in [8, 16] {
            let scene = temporal_rectangle(samples, 8.);
            let frame = render(&scene, 2);
            let mut area = 0.;
            for y in 0..8 {
                for x in 0..32 {
                    let expected = rectangle_exposure_coverage(x, y, 8.) * 0.5;
                    let actual = pixel(&frame, x, y);
                    assert!(
                        actual[3].abs_diff((expected * 255.).round() as u8) <= 1,
                        "N={samples} ({x},{y}) {actual:?}"
                    );
                    if actual[3] > 0 {
                        assert_eq!(&actual[..3], &[255, 0, 0]);
                    } else {
                        assert_eq!(actual, [0; 4]);
                    }
                    area += f64::from(actual[3]) / 255.;
                }
            }
            // Area 4*4 times source alpha .5; this is not a rendered-screenshot averaging oracle.
            assert!((area - 8.).abs() < 0.1);
        }
    }

    #[test]
    fn cpu_non_aligned_shutter_knots_obey_a_finite_midpoint_error_bound() {
        let velocity = 3.25;
        for samples in [8, 16] {
            let scene = temporal_rectangle(samples, velocity);
            let frame = render(&scene, 2);
            // Four derivative jumps of magnitude v give at most v/(2*N^2) midpoint error.
            // Include source alpha .5 and spatial-coverage/final-alpha byte quantization.
            let bound = velocity / (2. * f64::from(samples).powi(2)) * 0.5 + 1. / 255.;
            for y in 0..8 {
                for x in 0..32 {
                    let expected = rectangle_exposure_coverage(x, y, velocity) * 0.5;
                    let actual = f64::from(pixel(&frame, x, y)[3]) / 255.;
                    assert!(
                        (actual - expected).abs() <= bound,
                        "N={samples} ({x},{y}) actual={actual} expected={expected} bound={bound}"
                    );
                }
            }
        }
    }

    #[test]
    fn cpu_zero_shutter_is_byte_exact_and_releases_the_single_exposure_plane() {
        let mut scene = temporal_rectangle(8, 8.);
        let mut renderer = Renderer::new_with_inputs(
            &scene,
            crate::RendererInputs::default(),
            crate::Backend::Cpu,
        )
        .unwrap();
        renderer.render(&scene, 2).unwrap();
        assert_eq!(renderer.cpu.as_ref().unwrap().temporal_sum.len(), 32 * 8);
        assert_eq!(renderer.cpu.as_ref().unwrap().temporal_bytes(), 32 * 8 * 16);
        assert_eq!(renderer.cpu.as_ref().unwrap().temporal_sample_count(), 8);
        scene.output.as_mut().unwrap().temporal=Some(serde_json::from_value(json!({"type":"motion_blur","samples":16,"shutter":{"numerator":0,"denominator":1}})).unwrap());
        let zero = renderer.render(&scene, 2).unwrap();
        assert_eq!(renderer.cpu.as_ref().unwrap().temporal_sum.capacity(), 0);
        assert_eq!(renderer.cpu.as_ref().unwrap().temporal_sample_count(), 1);
        scene.output.as_mut().unwrap().temporal = None;
        assert_eq!(zero, renderer.render(&scene, 2).unwrap());
        scene.output.as_mut().unwrap().temporal = Some(
            serde_json::from_value(
                json!({"type":"motion_blur","samples":8,"shutter":{"numerator":1,"denominator":1}}),
            )
            .unwrap(),
        );
        scene.width = 40;
        renderer.render(&scene, 2).unwrap();
        assert_eq!(renderer.cpu.as_ref().unwrap().temporal_sum.len(), 40 * 8);
        assert_eq!(renderer.cpu.as_ref().unwrap().temporal_sample_count(), 8);
    }

    #[test]
    fn preparation_releases_same_resolution_filter_planes_before_asset_failure() {
        let wire = json!({"schema_version":2,"name":"filter lifetime","width":32,"height":16,
            "fps":{"numerator":30,"denominator":1},"duration_frames":2,"background":[0,0,0,0],"fonts":[],
            "assets":[{"id":"broken","path":"broken.svg","kind":"svg"}],
            "layers":[{"id":"shape","content":{"type":"rect","width":12,"height":8},"color":[1,0,0,1],
            "effects":[{"type":"blur","sigma":1.0}]}]});
        let original: Scene = serde_json::from_value(wire.clone()).unwrap();
        let mut inputs = crate::RendererInputs::default();
        inputs
            .asset_bytes
            .insert("broken".into(), std::sync::Arc::from(&b"invalid SVG"[..]));
        let mut renderer =
            Renderer::new_with_inputs(&original, inputs, crate::Backend::Cpu).unwrap();
        let reference = renderer.render(&original, 0).unwrap();
        assert_eq!(
            renderer.cpu.as_ref().unwrap().allocated_filter_pixels(),
            32 * 16 * 2
        );
        let mut broken_wire = wire.clone();
        broken_wire["layers"][0]["effects"] = json!([]);
        broken_wire["layers"][0]["content"] =
            json!({"type":"svg","asset":"broken","width":12,"height":8});
        let broken: Scene = serde_json::from_value(broken_wire).unwrap();
        assert!(matches!(
            renderer.prepare_frame(&broken, 0),
            Err(RenderError::Asset(_))
        ));
        // The reusable root stays, but both obsolete scratch allocations end before the failing decoder.
        let resources = renderer.cpu.as_ref().unwrap();
        assert_eq!(resources.allocated_pixels(), 32 * 16);
        assert_eq!(resources.scratch_a.capacity(), 0);
        assert_eq!(resources.scratch_b.capacity(), 0);
        assert_eq!(renderer.render(&original, 0).unwrap(), reference);
        // Retain scratch when the next scene still declares an effect, even during preparation alone.
        renderer.prepare_frame(&original, 0).unwrap();
        assert_eq!(
            renderer.cpu.as_ref().unwrap().allocated_filter_pixels(),
            32 * 16 * 2
        );
    }

    #[test]
    fn preparation_releases_obsolete_cpu_planes_even_when_asset_decode_fails() {
        let mut wire = serde_json::to_value(temporal_rectangle(8, 8.)).unwrap();
        wire["assets"] = json!([{"id":"broken","path":"broken.svg","kind":"svg"}]);
        let scene: Scene = serde_json::from_value(wire.clone()).unwrap();
        let mut inputs = crate::RendererInputs::default();
        inputs
            .asset_bytes
            .insert("broken".into(), std::sync::Arc::from(&b"invalid SVG"[..]));
        let mut renderer = Renderer::new_with_inputs(&scene, inputs, crate::Backend::Cpu).unwrap();
        let reference = renderer.render(&scene, 2).unwrap();
        assert_ne!(renderer.cpu.as_ref().unwrap().temporal_bytes(), 0);
        // A preparation-only request releases the now-disabled exposure plane, retaining its root.
        wire["output"].as_object_mut().unwrap().remove("temporal");
        let still: Scene = serde_json::from_value(wire.clone()).unwrap();
        renderer.prepare_frame(&still, 2).unwrap();
        assert_eq!(renderer.cpu.as_ref().unwrap().temporal_bytes(), 0);
        assert_eq!(renderer.cpu.as_ref().unwrap().allocated_pixels(), 32 * 8);
        wire["width"] = json!(40);
        wire["layers"] = json!([{"id":"broken","color":[1,1,1,1],"content":{"type":"svg","asset":"broken","width":8,"height":8}}]);
        let broken: Scene = serde_json::from_value(wire).unwrap();
        assert!(matches!(
            renderer.prepare_frame(&broken, 2),
            Err(RenderError::Asset(_))
        ));
        assert_eq!(renderer.cpu.as_ref().unwrap().allocated_pixels(), 0);
        assert_eq!(renderer.cpu.as_ref().unwrap().allocated_filter_pixels(), 0);
        // Releasing storage does not invalidate previously renderable scenes.
        assert_eq!(renderer.render(&scene, 2).unwrap(), reference);
    }

    #[test]
    fn simple_native_uhd_respects_retained_scratch_headroom() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/native3d-uhd-assets-v1");
        let scene: Scene =
            serde_json::from_slice(&std::fs::read(root.join("scene.json")).unwrap()).unwrap();
        let inputs = crate::RendererInputs::load(&scene, &root).unwrap();
        let mut renderer = Renderer::new_with_inputs(&scene, inputs, crate::Backend::Cpu).unwrap();
        let prepared = renderer.prepare_frame(&scene, 0).unwrap();
        let mut resources = CpuResources::default();
        assert!(
            resources
                .preflight_prepared(&renderer, &scene, &prepared)
                .is_ok()
        );
        // Even a retained scratch allocation disables the narrowly optimized path.
        resources.scratch_a.reserve_exact(1);
        assert!(
            resources
                .preflight_prepared(&renderer, &scene, &prepared)
                .is_err()
        );
        resources.scratch_a = Vec::new();
        resources.temporal_sum.reserve_exact(1);
        assert!(
            resources
                .preflight_prepared(&renderer, &scene, &prepared)
                .is_err()
        );

        // Masks, effects and temporal exposures retain the previous conservative admission.
        let mut wire = serde_json::to_value(&scene).unwrap();
        for (field, value) in [
            ("effects", json!([{"type":"blur","sigma":1.0}])),
            (
                "mask",
                json!({"content":{"type":"rect","width":190,"height":190}}),
            ),
        ] {
            wire["layers"][1][field] = value;
            let variant: Scene = serde_json::from_value(wire.clone()).unwrap();
            variant.validate().unwrap();
            let inputs = crate::RendererInputs::load(&variant, &root).unwrap();
            let mut renderer =
                Renderer::new_with_inputs(&variant, inputs, crate::Backend::Cpu).unwrap();
            assert!(renderer.prepare_frame(&variant, 0).is_err());
            wire["layers"][1].as_object_mut().unwrap().remove(field);
        }
        wire["output"] = json!({"temporal":{"type":"motion_blur","samples":2,"shutter":{"numerator":1,"denominator":1}}});
        let temporal: Scene = serde_json::from_value(wire).unwrap();
        temporal.validate().unwrap();
        let inputs = crate::RendererInputs::load(&temporal, &root).unwrap();
        let mut renderer =
            Renderer::new_with_inputs(&temporal, inputs, crate::Backend::Cpu).unwrap();
        assert!(renderer.prepare_frame(&temporal, 0).is_err());
    }

    #[test]
    #[ignore = "renders UHD native 3D frames and allocates large CPU targets"]
    fn simple_native_uhd_with_image_reuses_scratch_free_targets() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/native3d-uhd-assets-v1");
        let scene: Scene =
            serde_json::from_slice(&std::fs::read(root.join("scene.json")).unwrap()).unwrap();
        let inputs = crate::RendererInputs::load(&scene, &root).unwrap();
        let mut renderer = Renderer::new_with_inputs(&scene, inputs, crate::Backend::Cpu).unwrap();
        let first = renderer.render(&scene, 0).unwrap();
        let first_hash = blake3::hash(&first.rgba);
        drop(first);
        let second = renderer.render(&scene, 1).unwrap();
        assert_ne!(first_hash, blake3::hash(&second.rgba));
        drop(second);
        // Keep the captured asset declaration, but remove its image layer as a control.
        let mut no_image = scene.clone();
        no_image.layers.pop();
        let control = renderer.render(&no_image, 0).unwrap();
        assert_ne!(first_hash, blake3::hash(&control.rgba));
        let resources = renderer.cpu.as_ref().unwrap();
        // The fast preflight is valid only while these planes remain unallocated.
        assert_eq!(resources.scratch_a.capacity(), 0);
        assert_eq!(resources.scratch_b.capacity(), 0);
        assert_eq!(resources.temporal_sum.capacity(), 0);
        assert_eq!(resources.text_alpha.capacity(), 0);
        assert_eq!(resources.coverage.as_ref().unwrap().data().len(), 1);
    }

    #[test]
    fn cpu_exposure_plane_joins_metadata_and_targets_before_any_pixel_allocation() {
        let mut scene = temporal_rectangle(2, 8.);
        scene.layers.clear();
        // The empty-asset reservation saves 256 MiB; this size still crosses the exposure limit.
        scene.width = 3840;
        scene.height = 2880;
        scene.validate().unwrap();
        let mut renderer = Renderer::new_with_inputs(
            &scene,
            crate::RendererInputs::default(),
            crate::Backend::Cpu,
        )
        .unwrap();
        let prepared = renderer.prepare_frame(&scene, 2).unwrap();
        // Single-sample planes plus actual metadata/input reservations fit; the exposure plane does not.
        let single_sample = scene.width as usize * scene.height as usize * 73
            + renderer.retained_memory_allowance()
            + prepared.metadata_bytes();
        assert!(single_sample < MAX_CPU_FRAME_BYTES);
        assert!(matches!(
            renderer.render_prepared(&scene, &prepared),
            Err(RenderError::ResourceLimit(
                "CPU live targets and caches (1 GiB)"
            ))
        ));
        let cpu = renderer.cpu.as_ref().unwrap();
        assert_eq!(cpu.allocated_pixels(), 0);
        assert_eq!(cpu.temporal_bytes(), 0);
        assert_eq!(cpu.temporal_sample_count(), 0);
    }

    #[test]
    fn centered_blur_impulse_preserves_energy_and_mirror_symmetry() {
        let mut source = vec![[0.0; 4]; 31 * 31];
        source[15 * 31 + 15] = [1.0; 4];
        let mut horizontal = vec![[0.0; 4]; source.len()];
        let mut result = horizontal.clone();
        let weights = gaussian_kernel(2.0).unwrap();
        blur_pass(&source, &mut horizontal, 31, 31, &weights, true);
        blur_pass(&horizontal, &mut result, 31, 31, &weights, false);
        assert!((result.iter().map(|pixel| pixel[3]).sum::<f32>() - 1.0).abs() < 1e-5);
        for distance in 0..=6 {
            assert_eq!(
                result[15 * 31 + 15 + distance],
                result[15 * 31 + 15 - distance]
            );
            assert_eq!(
                result[(15 + distance) * 31 + 15],
                result[(15 - distance) * 31 + 15]
            );
        }
    }
    fn blur_pass_original(
        source: &[[f32; 4]],
        target: &mut [[f32; 4]],
        width: u32,
        height: u32,
        weights: &[f32],
        horizontal: bool,
    ) {
        let radius = weights.len() as i64 - 1;
        for y in 0..height {
            for x in 0..width {
                let mut sum = [0.0; 4];
                for offset in -radius..=radius {
                    let (px, py) = if horizontal {
                        (i64::from(x) + offset, i64::from(y))
                    } else {
                        (i64::from(x), i64::from(y) + offset)
                    };
                    if px >= 0 && py >= 0 && px < i64::from(width) && py < i64::from(height) {
                        let sample = source[py as usize * width as usize + px as usize];
                        let weight = weights[offset.unsigned_abs() as usize];
                        for channel in 0..4 {
                            sum[channel] += sample[channel] * weight;
                        }
                    }
                }
                target[y as usize * width as usize + x as usize] = sum;
            }
        }
    }

    #[test]
    fn boxed_coverage_conversion_is_bit_identical_to_the_full_frame_loop() {
        let (width, height) = (37_u32, 23_u32);
        let count = (width * height) as usize;
        let mut cases = vec![
            vec![0_u8; count],
            (0..count).map(|index| index as u8).collect(),
        ];
        let mut sparse = vec![0_u8; count];
        for index in [5 * 37 + 9, 5 * 37 + 30, 17 * 37 + 12] {
            sparse[index] = (index % 255) as u8 + 1;
        }
        cases.push(sparse);
        for coverage in cases {
            let mut old = vec![[0.0_f32; 4]; count];
            for (pixel, alpha) in old.iter_mut().zip(&coverage) {
                *pixel = [f32::from(*alpha) / 255.0; 4];
            }
            // raster_content always zero-fills the target first.
            let mut new = vec![[0.0_f32; 4]; count];
            let bounds = coverage_to_target(&coverage, &mut new, width, height);
            assert!(bounds[0] <= bounds[1] && bounds[1] <= width && bounds[3] <= height);
            for (new, old) in new.iter().zip(&old) {
                assert_eq!(new.map(f32::to_bits), old.map(f32::to_bits));
            }
        }
    }

    #[test]
    fn swept_blur_pass_is_bit_identical_to_the_per_pixel_tap_loop() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 33) as u32
        };
        let specials = [
            -0.0,
            f32::NAN,
            f32::INFINITY,
            -1.5,
            1e-40,
            f32::MIN_POSITIVE,
        ];
        for (width, height) in [(1, 1), (1, 9), (9, 1), (7, 5), (37, 23)] {
            for density in [0, 1, 12, 100] {
                let source: Vec<[f32; 4]> = (0..width * height)
                    .map(|_| {
                        if next() % 100 >= density {
                            return if next() % 4 == 0 { [-0.0; 4] } else { [0.0; 4] };
                        }
                        std::array::from_fn(|_| match next() % 16 {
                            0 => specials[next() as usize % specials.len()],
                            1 => 0.0,
                            _ => next() as f32 / 2_147_483_648.0 - 0.25,
                        })
                    })
                    .collect();
                let mut kernels: Vec<Vec<f32>> = [0.0, 0.01, 0.4, 1.0, 3.3, 20.0]
                    .map(|sigma| gaussian_kernel(sigma).unwrap())
                    .into();
                kernels.push(vec![0.5, f32::INFINITY, 0.25]);
                kernels.push(vec![0.5, -0.25, 0.0, f32::NAN]);
                for weights in &kernels {
                    for horizontal in [true, false] {
                        // Stale target contents must not survive either implementation.
                        let mut expected = vec![[7.0; 4]; source.len()];
                        let mut actual = vec![[-3.0; 4]; source.len()];
                        let (w, h) = (width as u32, height as u32);
                        blur_pass_original(&source, &mut expected, w, h, weights, horizontal);
                        blur_pass(&source, &mut actual, w, h, weights, horizontal);
                        let bits = |pixels: &[[f32; 4]]| -> Vec<[u32; 4]> {
                            pixels.iter().map(|pixel| pixel.map(f32::to_bits)).collect()
                        };
                        assert_eq!(
                            bits(&actual),
                            bits(&expected),
                            "{width}x{height} density {density} taps {} horizontal {horizontal}",
                            weights.len()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn image_only_paint_releases_and_restores_coverage_at_the_same_resolution() {
        let wire = json!({"schema_version":2,"name":"paint buffers","width":16,"height":12,
            "fps":{"numerator":30,"denominator":1},"duration_frames":1,"background":[0,0,0,0],"fonts":[],
            "assets":[{"id":"image","path":"image.png","kind":"png"}],
            "layers":[{"id":"shape","content":{"type":"rect","width":8,"height":8},"color":[1,0,0,1]}]});
        let full: Scene = serde_json::from_value(wire.clone()).unwrap();
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 2, 2);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&[255, 0, 0, 255].repeat(4))
                .unwrap();
        }
        let mut inputs = crate::RendererInputs::default();
        inputs
            .asset_bytes
            .insert("image".into(), std::sync::Arc::from(bytes));
        let mut renderer = Renderer::new_with_inputs(&full, inputs, crate::Backend::Cpu).unwrap();
        let expected = renderer.render(&full, 0).unwrap();
        assert_eq!(
            renderer
                .cpu
                .as_ref()
                .unwrap()
                .coverage
                .as_ref()
                .unwrap()
                .data()
                .len(),
            16 * 12
        );
        let mut image_wire = wire;
        image_wire["layers"][0]["content"] =
            json!({"type":"image","asset":"image","width":8,"height":8});
        let image: Scene = serde_json::from_value(image_wire).unwrap();
        renderer.prepare_frame(&image, 0).unwrap();
        let cpu = renderer.cpu.as_ref().unwrap();
        assert!(cpu.coverage.is_none());
        assert_eq!(cpu.text_alpha.capacity(), 0);
        assert_eq!(cpu.allocated_pixels(), 16 * 12);
        let actual = renderer.render(&image, 0).unwrap();
        assert_eq!(&actual.rgba[..4], &[255, 0, 0, 255]);
        let cpu = renderer.cpu.as_ref().unwrap();
        assert_eq!(cpu.coverage.as_ref().unwrap().data().len(), 1);
        assert_eq!(cpu.text_alpha.capacity(), 0);
        // Same-size full paint restores both buffers and the original image exactly.
        assert_eq!(renderer.render(&full, 0).unwrap(), expected);
        let cpu = renderer.cpu.as_ref().unwrap();
        assert_eq!(cpu.coverage.as_ref().unwrap().data().len(), 16 * 12);
        assert_eq!(cpu.text_alpha.len(), 16 * 12);
    }
}
