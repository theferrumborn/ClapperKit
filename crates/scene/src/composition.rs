//! Version-five visual definitions share root inputs and use bounded, isolated clocks.

use crate::sample::SceneTime;
use crate::{Content, Layer, ResourceLimits, Scene, ValidationError, valid_color, valid_id};
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Composition {
    /// Composition identifier referenced by a layer.
    pub id: String,
    #[schemars(range(min = 1))]
    /// Child canvas width in pixels.
    pub width: u32,
    #[schemars(range(min = 1))]
    /// Child canvas height in pixels.
    pub height: u32,
    #[schemars(range(min = 1))]
    /// Length of the child clock in frames.
    pub duration_frames: u64,
    #[serde(default)]
    /// Procedural seed mixed with the root seed.
    pub seed: u64,
    /// Child canvas background in straight-alpha encoded-sRGB RGBA.
    pub background: [f32; 4],
    // None inherits the root effective font scope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 64))]
    /// Ordered font IDs for child fallback, or inherited root scope when omitted.
    pub font_scope: Option<Vec<String>>,
    /// Child layers in painter order.
    pub layers: Vec<Layer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional 2D camera for the child canvas.
    pub camera: Option<crate::Camera>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional child rig.
    pub rig: Option<crate::Rig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// Optional strict-palette child canvas settings.
    pub pixel_canvas: Option<crate::PixelCanvas>,
}

#[derive(Debug, Clone, Copy)]
pub struct VisualView<'a> {
    pub width: u32,
    pub height: u32,
    pub duration_frames: u64,
    pub seed: u64,
    pub background: [f32; 4],
    pub layers: &'a [Layer],
    pub camera: Option<&'a crate::Camera>,
    pub rig: Option<&'a crate::Rig>,
    pub pixel_canvas: Option<&'a crate::PixelCanvas>,
}

#[derive(Debug)]
pub struct EvaluatedVisual<'a, T = u64> {
    pub scope: Option<&'a str>,
    pub visual: VisualView<'a>,
    pub frame: T,
    pub layers: Vec<EvaluatedLayer<'a, T>>,
}

#[derive(Debug)]
pub struct EvaluatedLayer<'a, T = u64> {
    pub index: usize,
    pub layer: &'a Layer,
    pub projection: Option<crate::EvaluatedProjection>,
    pub depth: f64,
    /// Rig placement is fully evaluated and projected; rendering never decomposes its shear.
    pub rig: Option<crate::EvaluatedRigLayer>,
    pub liquid: Option<crate::EvaluatedLiquidField>,
    pub mask_liquid: Option<crate::EvaluatedLiquidField>,
    pub glyph_field: Option<crate::EvaluatedGlyphField>,
    pub mask_glyph_field: Option<crate::EvaluatedGlyphField>,
    /// A composition with no child is transparent because its mapped frame is outside the child.
    pub child: Option<Box<EvaluatedVisual<'a, T>>>,
}

impl Composition {
    pub fn visual(&self, root_seed: u64) -> VisualView<'_> {
        VisualView {
            width: self.width,
            height: self.height,
            duration_frames: self.duration_frames,
            seed: root_seed ^ self.seed,
            background: self.background,
            layers: &self.layers,
            camera: self.camera.as_ref(),
            rig: self.rig.as_ref(),
            pixel_canvas: self.pixel_canvas.as_ref(),
        }
    }
}

// Checked arithmetic rejects exponential DAG work without ever expanding its instance tree.
#[derive(Clone, Copy, Default)]
struct Cost {
    rig: u128,
    layers: u128,
    pixels: u128,
    filter: u128,
    liquid: u128,
    vector: u128,
    boil: u128,
    particles: u128,
    surface: u128,
    depth: usize,
}
impl Cost {
    fn temporal(mut self, multiplier: u128) -> Self {
        // Sample work multiplies; depth and the reused peak target storage do not.
        self.rig = self.rig.saturating_mul(multiplier);
        self.layers = self.layers.saturating_mul(multiplier);
        self.pixels = self.pixels.saturating_mul(multiplier);
        self.filter = self.filter.saturating_mul(multiplier);
        self.liquid = self.liquid.saturating_mul(multiplier);
        self.vector = self.vector.saturating_mul(multiplier);
        self.boil = self.boil.saturating_mul(multiplier);
        self.particles = self.particles.saturating_mul(multiplier);
        self
    }
}

impl Scene {
    pub fn visual(&self) -> VisualView<'_> {
        VisualView {
            width: self.width,
            height: self.height,
            duration_frames: self.duration_frames,
            seed: self.seed,
            background: self.background,
            layers: &self.layers,
            camera: self.camera.as_ref(),
            rig: self.rig.as_ref(),
            pixel_canvas: self
                .output
                .as_ref()
                .and_then(|output| output.pixel_canvas.as_ref()),
        }
    }

    pub fn composition(&self, id: &str) -> Option<VisualView<'_>> {
        self.compositions
            .iter()
            .find(|definition| definition.id == id)
            .map(|definition| definition.visual(self.seed))
    }

    /// Rendering and frame-cache dependencies consume the same evaluated clocks and stable indices.
    pub fn evaluate_tree(&self, frame: u64) -> Result<EvaluatedVisual<'_>, Vec<ValidationError>> {
        self.validate()?;
        if frame >= self.duration_frames {
            return Err(vec![ValidationError {
                path: "frame".into(),
                message: "frame is outside scene duration".into(),
            }]);
        }
        self.evaluate_visual(
            None,
            self.visual(),
            frame,
            None,
            &mut crate::rig::RigEvaluationContext::default(),
        )
    }

    pub fn evaluate_tree_sample(
        &self,
        frame: crate::FrameSample,
    ) -> Result<EvaluatedVisual<'_, crate::FrameSample>, Vec<ValidationError>> {
        self.validate()?;
        if frame >= crate::FrameSample::integer(self.duration_frames) {
            return Err(vec![ValidationError {
                path: "frame".into(),
                message: "sample is outside scene duration".into(),
            }]);
        }
        self.evaluate_visual(
            None,
            self.visual(),
            frame,
            None,
            &mut crate::rig::RigEvaluationContext::default(),
        )
    }

    pub fn evaluate_exposure(
        &self,
        plan: &crate::ExposurePlan,
    ) -> Result<Vec<EvaluatedVisual<'_, crate::FrameSample>>, Vec<ValidationError>> {
        self.validate()?;
        if *plan != self.exposure_plan_validated(plan.frame)? {
            return Err(vec![ValidationError {
                path: "output.temporal".into(),
                message: "exposure plan does not match this scene/frame".into(),
            }]);
        }
        // A single context charges every shutter sample and shares bounded compiled motion paths.
        let mut context = crate::rig::RigEvaluationContext::default();
        plan.samples
            .iter()
            .map(|&frame| self.evaluate_visual(None, self.visual(), frame, None, &mut context))
            .collect()
    }

    /// Exposure trees for a scene the caller has already validated once.
    /// Whole-scene preflights use this to avoid revalidating on every frame.
    pub fn evaluate_exposure_prevalidated(
        &self,
        frame: u64,
    ) -> Result<
        (
            crate::ExposurePlan,
            Vec<EvaluatedVisual<'_, crate::FrameSample>>,
        ),
        Vec<ValidationError>,
    > {
        let plan = self.exposure_plan_validated(frame)?;
        let mut context = crate::rig::RigEvaluationContext::default();
        let trees = plan
            .samples
            .iter()
            .map(|&frame| self.evaluate_visual(None, self.visual(), frame, None, &mut context))
            .collect::<Result<_, _>>()?;
        Ok((plan, trees))
    }

    fn evaluate_visual<'a, T: SceneTime>(
        &'a self,
        scope: Option<&'a str>,
        visual: VisualView<'a>,
        frame: T,
        playback: Option<&'a crate::RigPlayback>,
        context: &mut crate::rig::RigEvaluationContext,
    ) -> Result<EvaluatedVisual<'a, T>, Vec<ValidationError>> {
        let path = scope.map_or_else(
            || "camera".into(),
            |scope| format!("compositions[{scope}].camera"),
        );
        let camera = visual
            .camera
            .map(|camera| camera.evaluate(frame, &path))
            .transpose()
            .map_err(|error| vec![error])?;
        let rig_path = scope.map_or_else(
            || "rig".into(),
            |scope| format!("compositions[{scope}].rig"),
        );
        context.work = context.work.saturating_add(crate::rig::visual_work(visual));
        if context.work > 65536 {
            return Err(vec![ValidationError {
                path: rig_path,
                message: "root-frame rig work exceeds resource budget".into(),
            }]);
        }
        let rig = visual
            .rig
            .map(|rig| rig.evaluate(playback, frame, &rig_path))
            .transpose()
            .map_err(|error| vec![error])?;
        let mut layers = Vec::new();
        for (index, layer) in visual.layers.iter().enumerate() {
            if !frame.active(layer, visual.duration_frames) {
                continue;
            }
            let screen_space = layer.depth.as_ref().is_some_and(|d| d.screen_space);
            let depth = layer.depth.as_ref().map_or(0.0, |depth| {
                depth.evaluate_at(frame.local(layer).unwrap_or_else(|| T::integer(0)))
            });
            let projection = if screen_space {
                None
            } else if let Some(camera) = camera {
                // Clip before division or child expansion: clipped groups perform no descendant work.
                match camera
                    .projection(
                        depth,
                        visual.width,
                        visual.height,
                        &format!("{path}.layers[{index}]"),
                        frame,
                    )
                    .map_err(|error| vec![error])?
                {
                    Some(projection) => Some(projection),
                    None => continue,
                }
            } else {
                None
            };
            let expired_child = rig.is_some()
                && match &layer.content {
                    Content::Composition { composition } => {
                        frame.origin_local(layer).is_none_or(|child_frame| {
                            self.compositions
                                .iter()
                                .find(|definition| definition.id == *composition)
                                .is_none_or(|definition| {
                                    child_frame >= T::integer(definition.duration_frames)
                                })
                        })
                    }
                    _ => false,
                };
            layers.push(EvaluatedLayer {
                index,
                layer,
                projection,
                depth,
                rig: rig
                    .as_ref()
                    // Expired isolated children have no pixels; their placement/path/mask is lazy as before v8.
                    .filter(|_| !expired_child)
                    .map(|rig| {
                        rig.layer(
                            layer,
                            frame,
                            projection,
                            &format!("{rig_path}.layers[{index}]"),
                            context,
                        )
                    })
                    .transpose()
                    .map_err(|error| vec![error])?,
                liquid: None,
                mask_liquid: None,
                glyph_field: None,
                mask_glyph_field: None,
                child: None,
            });
        }
        if visual
            .camera
            .is_some_and(|camera| camera.order == crate::CameraOrder::Depth)
        {
            // Screen-space HUD/overlay layers stay on top in declaration order;
            // world-space layers sort far-to-near with stable declaration ties.
            layers.sort_by(|a, b| {
                let a_ss = a.layer.depth.as_ref().is_some_and(|d| d.screen_space);
                let b_ss = b.layer.depth.as_ref().is_some_and(|d| d.screen_space);
                match (a_ss, b_ss) {
                    (true, true) => a.index.cmp(&b.index),
                    (true, false) => std::cmp::Ordering::Greater,
                    (false, true) => std::cmp::Ordering::Less,
                    (false, false) => {
                        if a.depth == b.depth {
                            a.index.cmp(&b.index)
                        } else {
                            b.depth.total_cmp(&a.depth)
                        }
                    }
                }
            });
        }
        // Resolve descendants only after clipping and stable painter order are established.
        for evaluated in &mut layers {
            if evaluated
                .rig
                .is_some_and(|rig| rig.source.intentional_singular)
            {
                // A zero-area group cannot expose descendant geometry or perform child work.
                continue;
            }
            let layer = evaluated.layer;
            let local = frame.local(layer).unwrap_or_else(|| T::integer(0));
            // Scale products alone establish legacy emptiness without evaluating unrelated motion paths.
            let transform = local.transform(layer.transform, &layer.animations);
            let source_empty = if let Some(rig) = evaluated.rig {
                rig.source.intentional_singular
            } else {
                transform.scale_x * transform.scale_y == 0.0
            };
            let layer_path = scope.map_or_else(
                || format!("layers[{}]", evaluated.index),
                |scope| format!("compositions[{scope}].layers[{}]", evaluated.index),
            );
            if !source_empty {
                if let Content::LiquidField { field } = &layer.content {
                    evaluated.liquid = Some(
                        field
                            .evaluate_at(local, &format!("{layer_path}.content.field"))
                            .map_err(|error| vec![error])?,
                    );
                }
                if let Content::GlyphField { field } = &layer.content {
                    // Glyph circles follow the existing liquid source clock and retain f64 detail.
                    evaluated.glyph_field = Some(
                        field
                            .evaluate_at(local, &format!("{layer_path}.content.field"))
                            .map_err(|error| vec![error])?,
                    );
                }
                let expired = match &layer.content {
                    Content::Composition { composition } => {
                        frame.origin_local(layer).is_none_or(|child_frame| {
                            self.compositions
                                .iter()
                                .find(|definition| definition.id == *composition)
                                .is_none_or(|definition| {
                                    child_frame >= T::integer(definition.duration_frames)
                                })
                        })
                    }
                    _ => false,
                };
                if !expired && let Some(mask) = &layer.mask {
                    let mask_transform = frame.transform(mask.transform, &mask.animations);
                    let mask_empty = evaluated.rig.and_then(|rig| rig.mask).map_or(
                        mask_transform.scale_x * mask_transform.scale_y == 0.0,
                        |affine| affine.intentional_singular,
                    );
                    if !mask_empty && let Content::LiquidField { field } = &mask.content {
                        evaluated.mask_liquid = Some(
                            field
                                .evaluate_at(frame, &format!("{layer_path}.mask.content.field"))
                                .map_err(|error| vec![error])?,
                        );
                    }
                    if !mask_empty && let Content::GlyphField { field } = &mask.content {
                        // A mask remains in its owning visual clock, independently of source remapping.
                        evaluated.mask_glyph_field = Some(
                            field
                                .evaluate_at(frame, &format!("{layer_path}.mask.content.field"))
                                .map_err(|error| vec![error])?,
                        );
                    }
                }
            }

            evaluated.child = if let Content::Composition { composition } = &evaluated.layer.content
            {
                if let Some(child_frame) = frame.origin_local(evaluated.layer) {
                    if let Some(definition) = self
                        .compositions
                        .iter()
                        .find(|definition| definition.id == *composition)
                    {
                        let view = definition.visual(self.seed);
                        if child_frame < T::integer(view.duration_frames) {
                            Some(Box::new(self.evaluate_visual(
                                Some(&definition.id),
                                view,
                                child_frame,
                                evaluated.layer.rig_playback.as_ref(),
                                context,
                            )?))
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };
        }
        Ok(EvaluatedVisual {
            scope,
            visual,
            frame,
            layers,
        })
    }

    pub(crate) fn composition_validation_errors(
        &self,
        limits: &ResourceLimits,
    ) -> Vec<ValidationError> {
        let mut errors = Vec::new();
        let mut fail = |path: String, message: &str| {
            errors.push(ValidationError {
                path,
                message: message.into(),
            })
        };
        if self.schema_version < 5 && !self.compositions.is_empty() {
            fail(
                "compositions".into(),
                "composition definitions require schema v5",
            );
        }
        let mut definitions = BTreeMap::new();
        for (index, definition) in self.compositions.iter().enumerate() {
            let path = format!("compositions[{index}]");
            if !valid_id(&definition.id) {
                fail(format!("{path}.id"), "invalid stable composition ID");
            }
            if definitions.insert(definition.id.as_str(), index).is_some() {
                fail(format!("{path}.id"), "duplicate composition ID");
            }
            if definition.width == 0
                || definition.height == 0
                || u64::from(definition.width) * u64::from(definition.height) > limits.max_pixels
            {
                fail(
                    format!("{path}.resolution"),
                    "positive dimensions within pixel budget required",
                );
            }
            if definition.duration_frames == 0 {
                fail(
                    format!("{path}.duration_frames"),
                    "duration_frames must be positive",
                );
            }
            if !valid_color(&definition.background) {
                fail(
                    format!("{path}.background"),
                    "RGBA channels must be finite and in [0,1]",
                );
            }
        }
        let mut memo = BTreeMap::new();
        let mut visiting = BTreeSet::new();
        // Validate unused definitions too; invalid or cyclic libraries never depend on frame activity.
        for index in 0..self.compositions.len() {
            if let Err(error) = self.visual_cost(
                self.compositions[index].visual(self.seed),
                Some(index),
                &definitions,
                &mut memo,
                &mut visiting,
                0,
                limits,
            ) {
                errors.push(error);
            }
        }
        match self.visual_cost(
            self.visual(),
            None,
            &definitions,
            &mut memo,
            &mut visiting,
            0,
            limits,
        ) {
            Ok(cost) => {
                let cost = cost.temporal(self.temporal_multiplier());
                // Root-only legacy scenes retain their existing peak-active filter admission contract.
                if self.schema_version >= 5 || !self.compositions.is_empty() {
                    for (count, maximum, message) in [
                        (
                            cost.rig,
                            u128::from(limits.max_rig_work.min(65536)),
                            "expanded rig work exceeds resource budget",
                        ),
                        (
                            cost.layers,
                            limits.max_expanded_layers.min(4096) as u128,
                            "expanded composition layers exceed resource budget",
                        ),
                        (
                            cost.pixels,
                            u128::from(limits.max_composition_pixels),
                            "expanded composition pixel work exceeds resource budget",
                        ),
                        (
                            cost.liquid,
                            u128::from(limits.max_liquid_work),
                            "expanded liquid work exceeds resource budget",
                        ),
                        (
                            cost.filter,
                            u128::from(limits.max_filter_work),
                            "expanded composition filter work exceeds resource budget",
                        ),
                        (
                            cost.vector,
                            limits.max_total_vector_commands as u128,
                            "expanded vector commands exceed resource budget",
                        ),
                        (
                            cost.boil,
                            u128::from(
                                limits
                                    .max_boil_control_visits
                                    .min(crate::MAX_BOIL_CONTROL_VISITS),
                            ),
                            "expanded line-boil control visits exceed resource budget",
                        ),
                        (
                            cost.particles,
                            8192,
                            "expanded active particle work exceeds resource budget",
                        ),
                        (
                            cost.surface,
                            u128::from(limits.max_nested_surface_bytes),
                            "nested float surfaces exceed memory budget",
                        ),
                    ] {
                        if count > maximum {
                            errors.push(ValidationError {
                                path: "compositions".into(),
                                message: format!("{message}: requested {count}, allowed {maximum}; includes expanded instances and effective exposure samples"),
                            });
                        }
                    }
                }
            }
            Err(error) => errors.push(error),
        }
        // Memoized costs also enforce bounded unused subtrees, independently of root reachability.
        for cost in memo.values() {
            let cost = cost.temporal(self.temporal_multiplier());
            if cost.layers > limits.max_expanded_layers.min(4096) as u128
                || cost.rig > u128::from(limits.max_rig_work.min(65536))
                || cost.pixels > u128::from(limits.max_composition_pixels)
                || cost.liquid > u128::from(limits.max_liquid_work)
                || cost.filter > u128::from(limits.max_filter_work)
                || cost.surface > u128::from(limits.max_nested_surface_bytes)
                || cost.vector > limits.max_total_vector_commands as u128
                || cost.boil
                    > u128::from(
                        limits
                            .max_boil_control_visits
                            .min(crate::MAX_BOIL_CONTROL_VISITS),
                    )
                || cost.particles > 8192
            {
                errors.push(ValidationError {
                    path: "compositions".into(),
                    message: "definition subtree exceeds aggregate work or memory budget".into(),
                });
                break;
            }
        }
        errors
    }

    #[allow(clippy::too_many_arguments)]
    fn visual_cost(
        &self,
        visual: VisualView<'_>,
        scope: Option<usize>,
        definitions: &BTreeMap<&str, usize>,
        memo: &mut BTreeMap<usize, Cost>,
        visiting: &mut BTreeSet<usize>,
        depth: usize,
        limits: &ResourceLimits,
    ) -> Result<Cost, ValidationError> {
        let error = |message: &str| ValidationError {
            path: scope.map_or_else(|| "layers".into(), |index| format!("compositions[{index}]")),
            message: message.into(),
        };
        if depth > limits.max_composition_depth.min(16) {
            return Err(error("composition reference depth exceeds resource budget"));
        }
        if let Some(index) = scope {
            if visiting.contains(&index) {
                return Err(error("cyclic composition reference"));
            }
            if let Some(cost) = memo.get(&index) {
                if depth + cost.depth > limits.max_composition_depth.min(16) {
                    return Err(error("composition reference depth exceeds resource budget"));
                }
                return Ok(*cost);
            }
            visiting.insert(index);
        }
        let result = (|| {
            let pixels = u128::from(visual.width) * u128::from(visual.height);
            // One ancestor accumulator plus reusable layer/filter/coverage scratch per current target.
            let mut cost = Cost {
                rig: crate::rig::visual_work(visual),
                pixels,
                surface: pixels * 80,
                ..Cost::default()
            };
            // Final quantization belongs to every instantiated owner, not each reusable definition once.
            if let Some(canvas) = visual.pixel_canvas {
                cost.filter = u128::from(canvas.work(visual.width, visual.height)?);
            }
            // Track per-layer pixel work across half-open `[start_frame, end_frame)` intervals
            // so sequential scenes, timed captions, and step counters are charged for their
            // peak active frame rather than summing non-overlapping frames.
            let mut pixel_events: Vec<(u64, bool, u128)> =
                Vec::with_capacity(visual.layers.len().saturating_mul(2));
            for layer in visual.layers {
                cost.layers = cost.layers.saturating_add(1);
                let mut layer_pixels = pixels;
                cost.filter = cost.filter.saturating_add(crate::pixel::indexed_paint_work(
                    layer,
                    visual.width,
                    visual.height,
                ));
                // Boil work follows instantiated multiplicity and every shutter sample, even for unused DAGs.
                cost.boil = cost.boil.saturating_add(
                    layer
                        .geometry
                        .as_ref()
                        .map_or(0, |geometry| geometry.active_control_visits() as u128),
                );
                for content in std::iter::once(&layer.content)
                    .chain(layer.mask.iter().map(|mask| &mask.content))
                {
                    match content {
                        Content::LiquidField { field } => {
                            cost.liquid = cost.liquid.saturating_add(
                                field
                                    .work(visual.width, visual.height)
                                    .map_or(u128::MAX, u128::from),
                            );
                        }
                        Content::BrushStroke { stroke } => {
                            // Charge authored path work here; resolved dab/tile work belongs to renderer admission.
                            cost.vector = cost
                                .vector
                                .saturating_add(stroke.path_geometry().command_count() as u128)
                        }
                        Content::Vector { shape } => {
                            cost.vector = cost.vector.saturating_add(shape.command_count() as u128)
                        }
                        Content::Particles { emitter, .. }
                            if emitter.interval_frames > 0 && emitter.lifetime_frames > 0 =>
                        {
                            let overlap = u128::from(emitter.lifetime_frames - 1)
                                / u128::from(emitter.interval_frames)
                                + 1;
                            let reachable = u128::from(u64::MAX - emitter.start_frame)
                                / u128::from(emitter.interval_frames)
                                + 1;
                            cost.particles = cost.particles.saturating_add(
                                overlap
                                    .min(reachable)
                                    .min(emitter.emissions.map_or(u128::MAX, u128::from))
                                    .saturating_mul(u128::from(emitter.burst_count)),
                            );
                        }
                        _ => {}
                    }
                }
                for effect in &layer.effects {
                    cost.filter = cost.filter.saturating_add(
                        effect
                            .work(visual.width, visual.height)
                            .map_or(u128::MAX, u128::from),
                    );
                }
                if let Some(backdrop) = &layer.backdrop {
                    cost.filter = cost.filter.saturating_add(
                        backdrop
                            .work(visual.width, visual.height)
                            .map_or(u128::MAX, u128::from),
                    );
                }

                if let Content::Composition { composition } = &layer.content {
                    let index = *definitions
                        .get(composition.as_str())
                        .ok_or_else(|| error("unknown composition ID"))?;
                    let child = self.visual_cost(
                        self.compositions[index].visual(self.seed),
                        Some(index),
                        definitions,
                        memo,
                        visiting,
                        depth + 1,
                        limits,
                    )?;
                    cost.layers = cost.layers.saturating_add(child.layers);
                    cost.rig = cost.rig.saturating_add(child.rig);
                    layer_pixels = layer_pixels.saturating_add(child.pixels);
                    cost.filter = cost.filter.saturating_add(child.filter);
                    cost.liquid = cost.liquid.saturating_add(child.liquid);
                    cost.vector = cost.vector.saturating_add(child.vector);
                    cost.boil = cost.boil.saturating_add(child.boil);
                    cost.particles = cost.particles.saturating_add(child.particles);
                    cost.surface = cost
                        .surface
                        .max(pixels.saturating_mul(80).saturating_add(child.surface));
                    cost.depth = cost.depth.max(child.depth + 1);
                }
                let end_frame = layer.end_frame.unwrap_or(u64::MAX);
                if end_frame > layer.start_frame {
                    pixel_events.push((layer.start_frame, true, layer_pixels));
                    if end_frame < u64::MAX {
                        pixel_events.push((end_frame, false, layer_pixels));
                    }
                }
            }
            // Process half-open interval exits (`false`) before entries (`true`) at equal frames.
            pixel_events.sort_unstable_by_key(|&(frame, is_start, _)| (frame, is_start));
            let mut active_pixels = 0_u128;
            let mut peak_pixels = 0_u128;
            for &(_, is_start, delta) in &pixel_events {
                if is_start {
                    active_pixels = active_pixels.saturating_add(delta);
                    peak_pixels = peak_pixels.max(active_pixels);
                } else {
                    active_pixels = active_pixels.saturating_sub(delta);
                }
            }
            cost.pixels = cost.pixels.saturating_add(peak_pixels);
            Ok(cost)
        })();
        if let Some(index) = scope {
            visiting.remove(&index);
            if let Ok(cost) = result {
                memo.insert(index, cost);
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Asset, AssetKind, Effect, FontAsset, Mask, gaussian_filter_work, migrate_to_v4,
        migrate_to_v5, schema_json_for_version,
    };
    use serde_json::{Value, json};

    fn fixture() -> Scene {
        serde_json::from_value(json!({"schema_version":5,"name":"nested","width":16,"height":16,
            "fps":{"numerator":30000,"denominator":1001},"duration_frames":20,"seed":7,
            "background":[0,0,0,0],"fonts":[],
            "layers":[{"id":"instance","content":{"type":"composition","composition":"child"},"start_frame":3,"color":[1,1,1,1]}],
            "compositions":[{"id":"child","width":8,"height":8,"duration_frames":4,"seed":11,"background":[0,0,0,0],
                "layers":[{"id":"instance","content":{"type":"circle","radius":2},"color":[1,1,1,1]}]}]
        })).unwrap()
    }

    fn rejects(scene: &Scene, message: &str) {
        let errors = scene.validate().unwrap_err();
        assert!(
            errors.iter().any(|error| error.message.contains(message)),
            "{errors:?}"
        );
    }

    #[test]
    fn scene19_scope_presence_migration_and_dormant_validation() {
        // Earlier wire formats reject scope even when its value carries no fonts.
        let base = serde_json::to_value(fixture()).unwrap();
        for version in 1..=18 {
            for value in [json!(null), json!([])] {
                let mut wire = base.clone();
                wire["schema_version"] = json!(version);
                if version < 5 {
                    wire.as_object_mut().unwrap().remove("compositions");
                    wire["layers"][0]["content"] = json!({"type":"circle","radius":1});
                }
                wire["font_scope"] = value.clone();
                assert!(serde_json::from_value::<Scene>(wire).is_err());
                if version >= 5 {
                    let mut wire = base.clone();
                    wire["schema_version"] = json!(version);
                    wire["compositions"][0]["font_scope"] = value;
                    assert!(serde_json::from_value::<Scene>(wire).is_err());
                }
            }
        }
        let migrated = crate::migrate_to_v19(&fixture()).unwrap();
        assert!(migrated.font_scope.is_none());
        assert!(migrated.compositions[0].font_scope.is_none());
        assert_eq!(
            crate::migrate_to_v5(&migrated).unwrap_err()[0].path,
            "schema_version"
        );
        let mut wire = serde_json::to_value(migrated).unwrap();
        wire["fonts"] = json!([{ "id":"a", "family":"A", "path":"a.ttf" }, { "id":"b", "family":"B", "path":"b.ttf" }]);
        wire["font_scope"] = json!(["a"]);
        wire["compositions"][0]["font_scope"] = json!(["b"]);
        wire["compositions"][0]["layers"][0]["content"] =
            json!({"type":"text","text":"x","font":"b","size":10,"max_width":10});
        let scene: Scene = serde_json::from_value(wire.clone()).unwrap();
        scene.validate().unwrap();
        wire["compositions"][0]["font_scope"] = json!(["a", "a"]);
        assert!(
            serde_json::from_value::<Scene>(wire.clone())
                .unwrap()
                .validate()
                .is_err()
        );
        wire["compositions"][0]["font_scope"] = json!([]);
        assert!(
            serde_json::from_value::<Scene>(wire.clone())
                .unwrap()
                .validate()
                .is_err()
        );
        wire["compositions"][0]["font_scope"] = json!(["missing"]);
        assert!(
            serde_json::from_value::<Scene>(wire)
                .unwrap()
                .validate()
                .is_err()
        );
    }

    #[test]
    fn strict_v5_wire_freezes_legacy_presence_and_disallows_definition_scene_fields() {
        let original = serde_json::to_value(fixture()).unwrap();
        for version in 1..=4 {
            for compositions in [json!([]), Value::Null, original["compositions"].clone()] {
                let mut wire = original.clone();
                wire["schema_version"] = version.into();
                wire["compositions"] = compositions;
                assert!(serde_json::from_value::<Scene>(wire).is_err());
            }
            for target in ["content", "mask"] {
                let mut wire = original.clone();
                wire["schema_version"] = version.into();
                wire.as_object_mut().unwrap().remove("compositions");
                if target == "mask" {
                    wire["layers"][0]["mask"] = json!({"content":wire["layers"][0]["content"]});
                    wire["layers"][0]["content"] = json!({"type":"circle","radius":1});
                }
                assert!(serde_json::from_value::<Scene>(wire).is_err());
            }
        }
        for field in [
            "fps",
            "audio",
            "fonts",
            "assets",
            "schema_version",
            "compositions",
            "unknown",
        ] {
            let mut wire = original.clone();
            wire["compositions"][0][field] = Value::Null;
            assert!(serde_json::from_value::<Scene>(wire).is_err(), "{field}");
        }
        let old = schema_json_for_version(4).unwrap();
        assert!(old["properties"].get("compositions").is_none());
        assert_eq!(
            old,
            serde_json::from_str::<Value>(include_str!("../../../schema/scene-v4.schema.json"))
                .unwrap()
        );
        assert!(
            old["$defs"]["Content"]["oneOf"]
                .as_array()
                .unwrap()
                .iter()
                .all(|variant| variant["properties"]["type"]["const"] != "composition")
        );
        let schema = schema_json_for_version(5).unwrap();
        assert_eq!(
            schema,
            serde_json::from_str::<Value>(include_str!("../../../schema/scene-v5.schema.json"))
                .unwrap()
        );
        assert!(
            schema["$defs"]["MaskContent"]["oneOf"]
                .as_array()
                .unwrap()
                .iter()
                .all(|variant| variant["properties"]["type"]["const"] != "composition")
        );
        assert!(migrate_to_v4(&fixture()).is_err());
        let mut legacy = fixture();
        legacy.layers.clear();
        legacy.compositions.clear();
        legacy.schema_version = 4;
        assert_eq!(migrate_to_v5(&legacy).unwrap().schema_version, 5);
    }

    #[test]
    fn mapped_tree_has_child_clock_native_view_seed_and_stable_instance_identity() {
        let scene = fixture();
        scene.validate().unwrap();
        assert!(scene.evaluate_tree(2).unwrap().layers.is_empty());
        for frame in [6, 3, 5, 4, 3] {
            let tree = scene.evaluate_tree(frame).unwrap();
            assert_eq!(tree.layers[0].index, 0);
            let child = tree.layers[0].child.as_ref().unwrap();
            assert_eq!(child.frame, frame - 3);
            assert_eq!(child.visual.seed, 7 ^ 11);
            assert_eq!((child.visual.width, child.visual.height), (8, 8));
            assert_eq!(child.scope, Some("child"));
            assert_eq!(child.layers[0].layer.id, "instance");
        }
        assert!(scene.evaluate_tree(7).unwrap().layers[0].child.is_none());
        assert!(scene.evaluate_tree(20).is_err());
        let mut huge = scene;
        huge.duration_frames = u64::MAX;
        huge.layers[0].start_frame = u64::MAX - 4;
        assert_eq!(huge.layers[0].composition_frame(u64::MAX - 1), Some(3));
        assert!(
            huge.evaluate_tree(u64::MAX - 1).unwrap().layers[0]
                .child
                .is_some()
        );
    }

    #[test]
    fn explicit_timeline_supplies_composition_clock_without_subtracting_start_twice() {
        let mut scene = fixture();
        // Delay and finite reverse repeats remain exact integer-frame clocks.
        scene.layers[0].timeline = Some(
            serde_json::from_value(json!({"stages":[{"mapping":{
            "start_frame":3,"duration_frames":4,"delay_frames":1,"stagger_frames":0,
            "iterations":2,"direction":"reverse"},"stagger_index":0}]}))
            .unwrap(),
        );
        scene.validate().unwrap();
        assert!(scene.evaluate_tree(3).unwrap().layers.is_empty());
        for (frame, expected) in [(4, 3), (5, 2), (7, 0), (8, 3), (11, 0)] {
            assert_eq!(scene.layers[0].composition_frame(frame), Some(expected));
            assert_eq!(
                scene.evaluate_tree(frame).unwrap().layers[0]
                    .child
                    .as_ref()
                    .unwrap()
                    .frame,
                expected
            );
        }
        assert!(scene.evaluate_tree(12).unwrap().layers.is_empty());
    }

    #[test]
    fn all_definitions_validate_global_references_masks_and_aggregate_counts() {
        let mut scene = fixture();
        scene.compositions[0].layers[0].content = Content::Text {
            text: "ok".into(),
            font: "global".into(),
            size: 4.,
            max_width: 8.,
        };
        rejects(&scene, "unknown font ID");
        scene.fonts.push(FontAsset {
            id: "global".into(),
            path: "font.ttf".into(),
            family: "Example".into(),
        });
        scene.validate().unwrap();
        scene.compositions[0].layers[0].content = Content::Image {
            asset: "image".into(),
            width: 4.,
            height: 4.,
        };
        rejects(&scene, "unknown asset ID");
        scene.assets.push(Asset {
            id: "image".into(),
            path: "image.png".into(),
            kind: AssetKind::Png,
        });
        scene.validate().unwrap();
        scene.compositions[0].layers[0].mask = Some(Mask {
            content: Content::Composition {
                composition: "child".into(),
            },
            transform: Default::default(),
            animations: vec![],
            invert: false,
        });
        rejects(&scene, "not supported in masks");
        scene.compositions[0].layers[0].mask = None;
        scene.layers.clear();
        scene.compositions[0].width = 0;
        rejects(&scene, "positive dimensions");
        let limits = ResourceLimits {
            max_layers: 1,
            ..Default::default()
        };
        assert!(fixture().validate_with_limits(&limits).is_err());
    }

    #[test]
    fn v5_root_only_visuals_obey_new_budgets_without_changing_legacy_admission() {
        let mut scene = fixture();
        scene.layers[0].content = Content::Circle { radius: 2.0 };
        scene.compositions.clear();
        for limits in [
            ResourceLimits {
                max_expanded_layers: 0,
                ..Default::default()
            },
            ResourceLimits {
                max_composition_pixels: 1,
                ..Default::default()
            },
            ResourceLimits {
                max_nested_surface_bytes: 1,
                ..Default::default()
            },
        ] {
            assert!(scene.validate_with_limits(&limits).is_err());
            // Frozen versions keep their original root-only resource admission semantics.
            let mut legacy = scene.clone();
            legacy.schema_version = 4;
            legacy.validate_with_limits(&limits).unwrap();
        }
    }

    #[test]
    fn expanded_effect_work_uses_child_pixels_and_counts_each_instance() {
        let mut scene = fixture();
        scene.compositions[0].layers[0]
            .effects
            .push(Effect::Blur { sigma: 1.0 });
        let work = gaussian_filter_work(8, 8, 1.0).unwrap();
        let limits = ResourceLimits {
            max_filter_work: work,
            ..Default::default()
        };
        scene.validate_with_limits(&limits).unwrap();
        let mut second = scene.layers[0].clone();
        second.id = "second".into();
        // Nonoverlapping parent windows still use conservative DAG work admission.
        second.start_frame = 10;
        scene.layers.push(second);
        assert!(
            scene
                .validate_with_limits(&limits)
                .unwrap_err()
                .iter()
                .any(|error| error.message.contains("expanded composition filter"))
        );
        scene.layers.pop();
        scene.compositions[0].layers[0].effects.clear();
        let mut unused = scene.compositions[0].clone();
        unused.id = "unused".into();
        unused.layers[0].content = Content::Text {
            text: "abc".into(),
            font: "font".into(),
            size: 4.,
            max_width: 8.,
        };
        scene.fonts.push(FontAsset {
            id: "font".into(),
            path: "font.ttf".into(),
            family: "Example".into(),
        });
        scene.compositions.push(unused.clone());
        unused.id = "unused2".into();
        scene.compositions.push(unused);
        let limits = ResourceLimits {
            max_text_bytes: 5,
            ..Default::default()
        };
        assert!(
            scene
                .validate_with_limits(&limits)
                .unwrap_err()
                .iter()
                .any(|error| error.message.contains("total layer/mask text bytes"))
        );
    }

    #[test]
    fn bounded_dag_rejects_missing_duplicate_cycles_depth_and_exponential_expansion() {
        let mut scene = fixture();
        scene.layers[0].content = Content::Composition {
            composition: "missing".into(),
        };
        rejects(&scene, "unknown composition ID");
        scene = fixture();
        scene.compositions.push(scene.compositions[0].clone());
        rejects(&scene, "duplicate composition ID");
        scene = fixture();
        scene.compositions[0].layers[0].content = Content::Composition {
            composition: "child".into(),
        };
        rejects(&scene, "cyclic composition");
        scene = fixture();
        for index in 0..17 {
            let mut next = scene.compositions[0].clone();
            next.id = format!("c{index}");
            next.layers[0].content = Content::Composition {
                composition: if index == 16 {
                    "child".into()
                } else {
                    format!("c{}", index + 1)
                },
            };
            scene.compositions.push(next);
        }
        scene.layers[0].content = Content::Composition {
            composition: "c0".into(),
        };
        rejects(&scene, "depth");
        scene = fixture();
        for index in 0..12 {
            let mut next = scene.compositions[0].clone();
            next.id = format!("c{index}");
            next.layers[0].content = Content::Composition {
                composition: if index == 0 {
                    "child".into()
                } else {
                    format!("c{}", index - 1)
                },
            };
            let mut other = next.layers[0].clone();
            other.id = "other".into();
            next.layers.push(other);
            scene.compositions.push(next);
        }
        scene.layers[0].content = Content::Composition {
            composition: "c11".into(),
        };
        rejects(&scene, "expanded composition layers");
        let limits = ResourceLimits {
            max_nested_surface_bytes: 1,
            ..Default::default()
        };
        assert!(fixture().validate_with_limits(&limits).is_err());
    }

    #[test]
    fn non_overlapping_layers_charge_peak_active_pixels_not_cumulative_sum() {
        let mut scene = fixture();
        scene.compositions.clear();
        scene.width = 100;
        scene.height = 100;
        scene.duration_frames = 40;
        let mut base = scene.layers[0].clone();
        base.start_frame = 0;
        base.end_frame = None;
        scene.layers.clear();
        for i in 0..4_u64 {
            let mut layer = base.clone();
            layer.id = format!("seq-{i}");
            layer.content = Content::Circle { radius: 8.0 };
            layer.start_frame = i * 10;
            layer.end_frame = Some((i + 1) * 10);
            scene.layers.push(layer);
        }
        // Root accumulator (10_000) + 1 peak active layer (10_000) = 20_000 <= 25_000;
        // a cumulative sum would be 50_000 and fail.
        let limits = ResourceLimits {
            max_composition_pixels: 25_000,
            ..Default::default()
        };
        scene.validate_with_limits(&limits).unwrap();
    }

    #[test]
    fn screen_space_layer_is_exempt_from_camera_and_sorts_on_top() {
        let mut scene = fixture();
        scene.schema_version = 6;
        scene.compositions.clear();
        scene.camera = Some(crate::Camera {
            projection: crate::CameraProjection::Perspective {
                focal_length_px: 600.0,
            },
            order: crate::CameraOrder::Depth,
            position: [120.0, -40.0, 600.0],
            zoom: 1.5,
            roll_degrees: 15.0,
            near: 1.0,
            far: 4000.0,
            animations: Default::default(),
        });
        let mut base = scene.layers[0].clone();
        base.start_frame = 0;
        base.end_frame = None;
        scene.layers.clear();
        let mut hud = base.clone();
        hud.id = "hud".into();
        hud.content = Content::Circle { radius: 8.0 };
        hud.depth = Some(crate::LayerDepth {
            z: -500.0,
            screen_space: true,
            keyframes: vec![],
        });
        let mut world = base;
        world.id = "world".into();
        world.content = Content::Circle { radius: 8.0 };
        world.depth = Some(crate::LayerDepth {
            z: 800.0,
            screen_space: false,
            keyframes: vec![],
        });
        scene.layers.push(hud);
        scene.layers.push(world);
        scene.validate().unwrap();
        let evaluated = &scene.evaluate_exposure_prevalidated(0).unwrap().1[0];
        assert_eq!(evaluated.layers.len(), 2);
        // World layer renders first with active camera projection; screen-space HUD renders on top unprojected.
        assert_eq!(evaluated.layers[0].layer.id, "world");
        assert!(evaluated.layers[0].projection.is_some());
        assert_eq!(evaluated.layers[1].layer.id, "hud");
        assert!(evaluated.layers[1].projection.is_none());
    }
}
