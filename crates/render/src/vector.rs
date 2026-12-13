//! Bounded shared vector preparation, with independent CPU scan conversion and GPU rasterization.

use crate::vector_boil::{BoilContext, BoilPlan, BoilState};
use crate::{Affine, RenderError, RendererInputs};
use rve_scene::vector::{FillRule, PathCommand, Polyline, VectorLimits, VectorPath};
use rve_scene::{FrameSample, PathGeometryRef, VectorShape, VectorSource};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const MAX_CACHE_BYTES: usize = 32 * 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 256;
const MAX_DEVICE_VERTICES: usize = 65_536;
const MAX_RASTER_WORK: u64 = 67_108_864;
const MAX_BOIL_CONTROL_VISITS: usize = 1_048_576;
const MAX_NORMALIZATION_EVENTS: usize = 262_144;
const MAX_NORMALIZED_VERTICES: usize = 65_536;
// Pre-admit retained auxiliary output, sweep buffers, and old+new event/header growth allocations.
const MAX_NORMALIZATION_BYTES: usize = MAX_DEVICE_VERTICES * std::mem::size_of::<Edge>()
    + MAX_NORMALIZATION_EVENTS * std::mem::size_of::<f64>()
    + MAX_NORMALIZATION_EVENTS / 2 * std::mem::size_of::<f64>()
    + MAX_DEVICE_VERTICES * std::mem::size_of::<(f64, usize)>()
    + MAX_NORMALIZED_VERTICES * std::mem::size_of::<Point>()
    + MAX_NORMALIZED_VERTICES / 2 * std::mem::size_of::<Vec<Point>>()
    + MAX_NORMALIZED_VERTICES / 8 * std::mem::size_of::<Vec<Point>>()
    + 2 * std::mem::size_of::<PreparedFill>()
    + 256;
// This covers retained device contours and Vec growth; core curve/stroke work keeps its own limits.
const MAX_PREPARED_VECTOR_BYTES: usize = 6 * 1024 * 1024;

pub(super) struct PreparedFill {
    // Keep contours separate: joining Move boundaries destroys both holes and concave fill semantics.
    pub contours: Vec<Vec<(f64, f64)>>,
    pub rule: FillRule,
}
pub(super) struct PreparedVector {
    pub fills: Vec<PreparedFill>,
    // GPU Area AA needs pointwise winding/parity resolved before integrating signed edge areas.
    pub gpu_fills: Option<Vec<PreparedFill>>,
    normalization_work: u64,
    normalized_vertices: usize,
    pub(super) bytes: usize,
    pub(super) boil_plan: Option<Arc<BoilPlan>>,
}
impl PreparedVector {
    pub fn capacity_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + 2 * std::mem::size_of::<usize>()
            + [&self.fills]
                .into_iter()
                .chain(self.gpu_fills.iter())
                .map(|fills| fills.capacity() * std::mem::size_of::<PreparedFill>())
                .sum::<usize>()
            + self
                .fills
                .iter()
                .chain(self.gpu_fills.iter().flatten())
                .map(|fill| {
                    fill.contours.capacity() * std::mem::size_of::<Vec<(f64, f64)>>()
                        + fill
                            .contours
                            .iter()
                            .map(|points| points.capacity() * std::mem::size_of::<(f64, f64)>())
                            .sum::<usize>()
                })
                .sum::<usize>()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct VectorState {
    geometry: [u64; 3],
    boil: Option<BoilState>,
}

pub(super) struct VectorBudget<'a> {
    pub normalize_for_gpu: bool,
    pub remaining: usize,
    pub retained_vectors: &'a HashSet<usize>,
    pub retained_boil_plans: &'a HashSet<usize>,
}
impl VectorBudget<'_> {
    fn peak(&self, bytes: usize) -> Result<(), RenderError> {
        if bytes > self.remaining {
            return Err(RenderError::ResourceLimit(
                "prepared boil metadata/temporary storage (128 MiB)",
            ));
        }
        Ok(())
    }
    fn plan_bytes(&self, plan: Option<&Arc<BoilPlan>>) -> usize {
        plan.filter(|plan| {
            !self
                .retained_boil_plans
                .contains(&(Arc::as_ptr(plan) as usize))
        })
        .map_or(0, |plan| plan.capacity_bytes())
    }
    fn cached(&self, vector: &Arc<PreparedVector>) -> Result<(), RenderError> {
        let bytes = if self
            .retained_vectors
            .contains(&(Arc::as_ptr(vector) as usize))
        {
            0
        } else {
            vector.capacity_bytes()
        };
        self.peak(
            bytes
                .checked_add(self.plan_bytes(vector.boil_plan.as_ref()))
                .ok_or(RenderError::ResourceLimit(
                    "prepared boil storage arithmetic",
                ))?,
        )
    }
}
struct CachedVector {
    shape: VectorShape,
    source: VectorPath,
    target: Option<VectorPath>,
    prepared: Option<(VectorState, [u64; 6], Arc<PreparedVector>)>,
    boil_admission: Option<blake3::Hash>,
    boil_domain: Option<blake3::Hash>,
    boil_plan: Option<Arc<BoilPlan>>,
    bytes: usize,
}
#[derive(Default)]
pub(super) struct VectorCache {
    entries: HashMap<String, CachedVector>,
    bytes: usize,
    admitted_sources: Option<blake3::Hash>,
    frame_vertices: usize,
    frame_controls: usize,
    frame_normalization_work: u64,
    frame_normalized_vertices: usize,
}

pub(super) fn error(error: impl std::fmt::Display) -> RenderError {
    RenderError::Vector(error.to_string())
}
fn source_bytes(source: &VectorSource) -> usize {
    std::mem::size_of::<VectorSource>()
        + match source {
            VectorSource::Inline { path } => {
                path.commands.len() * std::mem::size_of::<PathCommand>()
            }
            VectorSource::SvgPath { asset, path_id } => asset.len() + path_id.len(),
        }
}
fn path_bytes(path: &VectorPath) -> usize {
    std::mem::size_of::<VectorPath>()
        + path.commands.capacity() * std::mem::size_of::<PathCommand>()
}

fn checked_sum(values: &[usize]) -> Result<usize, RenderError> {
    values
        .iter()
        .try_fold(0usize, |sum, value| sum.checked_add(*value))
        .ok_or(RenderError::ResourceLimit("vector boil storage arithmetic"))
}

fn path_reservation(commands: usize) -> Result<usize, RenderError> {
    commands
        .checked_mul(2 * std::mem::size_of::<PathCommand>())
        .and_then(|bytes| bytes.checked_add(std::mem::size_of::<VectorPath>()))
        .ok_or(RenderError::ResourceLimit(
            "vector boil path storage arithmetic",
        ))
}

fn source_reservation(shape: &VectorShape, key: &str) -> Result<usize, RenderError> {
    let mut bytes = checked_sum(&[std::mem::size_of::<CachedVector>(), key.len(), 512])?;
    for source in
        std::iter::once(&shape.source).chain(shape.morph.iter().map(|morph| &morph.target))
    {
        // Inline data is copied into both the cached authoring shape and resolved path.
        // SVG parser internals retain their existing SvgLimits; this bounds its returned path.
        let commands = match source {
            VectorSource::Inline { path } => path.commands.len(),
            VectorSource::SvgPath { .. } => VectorLimits::default().max_commands,
        };
        if commands > VectorLimits::default().max_commands {
            return Err(RenderError::ResourceLimit("vector boil source commands"));
        }
        bytes = checked_sum(&[
            bytes,
            path_reservation(commands)?,
            path_reservation(commands)?,
        ])?;
    }
    bytes = checked_sum(&[
        bytes,
        shape.morph.as_ref().map_or(0, |morph| {
            morph.keyframes.len() * std::mem::size_of::<rve_scene::VectorMorphKeyframe>()
        }),
        shape.reveal.as_ref().map_or(0, |reveal| {
            reveal.keyframes.len() * std::mem::size_of::<rve_scene::VectorRevealKeyframe>()
        }),
        shape.stroke.as_ref().map_or(0, |stroke| {
            stroke.dash_array.len() * std::mem::size_of::<f64>()
        }),
    ])?;
    Ok(bytes)
}
fn resolve(
    source: &VectorSource,
    inputs: &RendererInputs,
    limits: &VectorLimits,
) -> Result<VectorPath, RenderError> {
    match source {
        VectorSource::Inline { path } => Ok(path.clone()),
        VectorSource::SvgPath { asset, path_id } => {
            let bytes = inputs.asset_bytes.get(asset).ok_or_else(|| {
                RenderError::InputSnapshot(format!("missing vector SVG asset {asset}"))
            })?;
            rve_graphics::vector::import_svg_path(
                bytes,
                path_id,
                &rve_graphics::SvgLimits::default(),
                limits,
            )
            .map_err(error)
        }
    }
}

/// Resolve a bounded vector source from the captured renderer inputs for analysis.
/// This performs the same named-SVG admission and coordinate checks as rendering.
pub fn resolve_vector_analysis_path(
    source: &VectorSource,
    inputs: &RendererInputs,
) -> Result<VectorPath, RenderError> {
    let limits = VectorLimits::default();
    // Inline inputs can be supplied directly by a host, so admit before cloning them.
    if let VectorSource::Inline { path } = source {
        path.validate(&limits).map_err(error)?;
    }
    let path = resolve(source, inputs, &limits)?;
    validate_resolved_coordinates(&path, &rve_scene::ResourceLimits::default())?;
    Ok(path)
}

/// Return the renderer's vector flattening limits for an unprojected static transform.
pub fn static_vector_flatten_limits(
    transform: &rve_scene::Transform,
) -> Result<VectorLimits, RenderError> {
    centerline_limits(Affine::new(transform)?, false)
}
fn hash_source(hash: &mut blake3::Hasher, source: &VectorSource) {
    match source {
        VectorSource::SvgPath { asset, path_id } => {
            hash.update(&[0]);
            for text in [asset, path_id] {
                hash.update(&(text.len() as u64).to_le_bytes());
                hash.update(text.as_bytes());
            }
        }
        VectorSource::Inline { path } => {
            hash.update(&[
                1,
                match path.fill_rule {
                    FillRule::NonZero => 0,
                    FillRule::EvenOdd => 1,
                },
            ]);
            hash.update(&(path.commands.len() as u64).to_le_bytes());
            for command in &path.commands {
                let (tag, points): (u8, &[[f64; 2]]) = match command {
                    PathCommand::Move { to } => (0, std::slice::from_ref(to)),
                    PathCommand::Line { to } => (1, std::slice::from_ref(to)),
                    PathCommand::Cubic { .. } => (2, &[]),
                    PathCommand::Close {} => (3, &[]),
                };
                hash.update(&[tag]);
                for point in points {
                    for value in point {
                        hash.update(&value.to_bits().to_le_bytes());
                    }
                }
                if let PathCommand::Cubic {
                    control1,
                    control2,
                    to,
                } = command
                {
                    for point in [control1, control2, to] {
                        for value in point {
                            hash.update(&value.to_bits().to_le_bytes());
                        }
                    }
                }
            }
        }
    }
}

// A brush owns this resolver inside its own bounded cache; vectors share the same source and
// centerline compiler without borrowing a second, independently growing path cache.
pub(super) struct ResolvedPathGeometry {
    source: VectorPath,
    target: Option<VectorPath>,
    boil_admission: Option<blake3::Hash>,
    boil_domain: Option<blake3::Hash>,
    boil_plan: Option<Arc<BoilPlan>>,
}

pub(super) struct CenterlineBudget<'a> {
    // Existing resolver storage is already charged by the owning brush cache.
    pub remaining_cache: usize,
    pub remaining_prepared: usize,
    pub retained_boil_plans: &'a HashSet<usize>,
}

pub(super) struct PreparedCenterline {
    pub polylines: Vec<Polyline>,
    pub reveal: rve_scene::vector::RevealRange,
    pub boil_plan: Option<Arc<BoilPlan>>,
    pub control_visits: usize,
    pub flatten_work: usize,
}
impl PreparedCenterline {
    pub fn capacity_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.polylines.capacity() * std::mem::size_of::<Polyline>()
            + self
                .polylines
                .iter()
                .map(|line| line.points.capacity() * std::mem::size_of::<[f64; 2]>())
                .sum::<usize>()
    }
}

impl ResolvedPathGeometry {
    pub fn reservation(geometry: PathGeometryRef<'_>) -> Result<usize, RenderError> {
        let mut bytes = std::mem::size_of::<Self>();
        for source in
            std::iter::once(geometry.source).chain(geometry.morph.iter().map(|morph| &morph.target))
        {
            let commands = match source {
                VectorSource::Inline { path } => path.commands.len(),
                VectorSource::SvgPath { .. } => VectorLimits::default().max_commands,
            };
            if commands > VectorLimits::default().max_commands {
                return Err(RenderError::ResourceLimit("brush source commands"));
            }
            bytes = checked_sum(&[bytes, path_reservation(commands)?])?;
        }
        // Topology validation creates one temporary path while both resolved paths remain live.
        checked_sum(&[
            bytes,
            path_reservation(VectorLimits::default().max_commands)?,
        ])
    }

    pub fn new(
        inputs: &RendererInputs,
        geometry: PathGeometryRef<'_>,
        remaining_cache: usize,
    ) -> Result<Self, RenderError> {
        if Self::reservation(geometry)? > remaining_cache {
            return Err(RenderError::ResourceLimit(
                "brush resolved path working storage (32 MiB)",
            ));
        }
        let limits = VectorLimits::default();
        let source = resolve(geometry.source, inputs, &limits)?;
        let target = geometry
            .morph
            .map(|morph| resolve(&morph.target, inputs, &limits))
            .transpose()?;
        for path in std::iter::once(&source).chain(target.iter()) {
            validate_resolved_coordinates(path, &rve_scene::ResourceLimits::default())?;
        }
        if let Some(target) = &target {
            source.morph(target, 0.0, &limits).map_err(error)?;
        }
        let resolved = Self {
            source,
            target,
            boil_admission: None,
            boil_domain: None,
            boil_plan: None,
        };
        if resolved.capacity_bytes() > remaining_cache {
            return Err(RenderError::ResourceLimit(
                "brush resolved path storage (32 MiB)",
            ));
        }
        Ok(resolved)
    }

    pub fn capacity_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + path_bytes(&self.source)
            + self.target.as_ref().map_or(0, path_bytes)
            + self
                .boil_plan
                .as_ref()
                .map_or(0, |plan| plan.capacity_bytes())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prepare_centerline(
        &mut self,
        key: &str,
        geometry: PathGeometryRef<'_>,
        affine: Affine,
        sample: FrameSample,
        context: Option<BoilContext<'_>>,
        budget: CenterlineBudget<'_>,
    ) -> Result<PreparedCenterline, RenderError> {
        let limits = centerline_limits(affine, true)?;
        let admission =
            context.map(|context| crate::vector_boil::admission_signature(context, key));
        let domain = context
            .filter(|context| context.modifier.is_active())
            .map(|context| crate::vector_boil::domain_signature(context, key));
        let changed = self.boil_admission != admission;
        let replace_plan = self.boil_domain != domain;
        let reservation = crate::vector_boil::plan_reservation(
            context.map_or(0, |context| context.modifier.point_ids.len()),
        )?;
        // Core keeps private measured edges as well as growing point/header/range arrays.
        // Reserve old+new growth for those arrays and copied polylines while they coexist.
        // 80 bytes is a conservative bound for one private measured edge (including alignment).
        let vertices = limits.max_output_vertices;
        let compile_bytes = checked_sum(&[
            vertices
                .checked_mul(3 * (16 + 80) + 16)
                .ok_or(RenderError::ResourceLimit(
                    "brush centerline storage arithmetic",
                ))?,
            self.source
                .commands
                .len()
                .checked_mul(
                    3 * (std::mem::size_of::<Polyline>() + 16) + std::mem::size_of::<Polyline>(),
                )
                .ok_or(RenderError::ResourceLimit(
                    "brush centerline storage arithmetic",
                ))?,
            8192,
        ])?;
        let new_plan = if replace_plan && domain.is_some() {
            reservation.retained
        } else {
            0
        };
        let validation = if changed && context.is_some() {
            reservation.transient
        } else {
            0
        };
        let transient = checked_sum(&[
            compile_bytes,
            path_reservation(self.source.commands.len())?,
            context
                .filter(|context| context.modifier.is_active())
                .map_or(0, |context| {
                    context.modifier.point_ids.len() * std::mem::size_of::<[f64; 2]>()
                }),
            new_plan,
            validation,
        ])?;
        let existing_plan = self
            .boil_plan
            .as_ref()
            .filter(|plan| {
                !budget
                    .retained_boil_plans
                    .contains(&(Arc::as_ptr(plan) as usize))
            })
            .map_or(0, |plan| plan.capacity_bytes());
        if transient > budget.remaining_cache
            || checked_sum(&[transient, existing_plan])? > budget.remaining_prepared
        {
            return Err(RenderError::ResourceLimit(
                "brush centerline temporary storage",
            ));
        }
        if let Some(context) = context {
            context
                .modifier
                .validate_parameters(&rve_scene::ResourceLimits::default())
                .map_err(error)?;
            if changed {
                // Validate dormant/zero-amplitude bindings too, before reusing an existing domain.
                context
                    .modifier
                    .validate_resolved(
                        &self.source,
                        self.target.as_ref(),
                        &rve_scene::ResourceLimits::default(),
                    )
                    .map_err(error)?;
            }
        }
        if replace_plan {
            // The old plan remains charged until the newly allocated replacement is installed.
            self.boil_plan = context
                .filter(|_| domain.is_some())
                .map(|context| Arc::new(BoilPlan::compile(context, key)));
            self.boil_domain = domain;
        }
        self.boil_admission = admission;
        let state = match (context, self.boil_plan.as_ref()) {
            (Some(context), Some(plan)) if context.modifier.is_active() => {
                Some(plan.state(context, sample)?)
            }
            _ => None,
        };
        let reveal = if sample.is_integral() {
            geometry.reveal_at(sample.whole())
        } else {
            geometry.reveal_at_sample(sample)
        };
        let morph = if sample.is_integral() {
            geometry.morph_at(sample.whole())
        } else {
            geometry.morph_at_sample(sample)
        };
        let (_, compiled) = compile_centerline(
            &self.source,
            self.target.as_ref(),
            morph,
            self.boil_plan.as_ref(),
            state,
            &limits,
        )?;
        // Copy only after the full path is compiled: reveal never hides flattening or dab work.
        let mut polylines = Vec::with_capacity(compiled.polylines().len());
        let mut vertices = 0usize;
        for line in compiled.polylines() {
            vertices = vertices
                .checked_add(line.points.len())
                .ok_or(RenderError::ResourceLimit("brush centerline vertices"))?;
            polylines.push(Polyline {
                points: line.points.clone(),
                closed: line.closed,
            });
        }
        let result = PreparedCenterline {
            polylines,
            reveal,
            boil_plan: self.boil_plan.clone(),
            control_visits: context
                .filter(|context| context.modifier.is_active())
                .map_or(0, |context| context.modifier.point_ids.len()),
            // A cubic's binary subdivision visits at most twice its accepted leaf count;
            // include command validation and measured-edge passes in the exposure charge.
            flatten_work: checked_sum(&[
                self.source.commands.len().saturating_mul(4),
                vertices.saturating_mul(4),
            ])?,
        };
        if result.capacity_bytes() > compile_bytes {
            return Err(RenderError::ResourceLimit(
                "brush centerline retained storage",
            ));
        }
        Ok(result)
    }
}

fn validate_resolved_coordinates(
    path: &VectorPath,
    limits: &rve_scene::ResourceLimits,
) -> Result<(), RenderError> {
    if path
        .control_bounds(&limits.vector)
        .map_err(error)?
        .is_some_and(|bounds| {
            bounds
                .min
                .into_iter()
                .chain(bounds.max)
                .any(|value| value.abs() > limits.max_abs_coordinate)
        })
    {
        return Err(error(
            "resolved vector coordinates exceed coordinate budget",
        ));
    }
    Ok(())
}

fn centerline_limits(affine: Affine, brush: bool) -> Result<VectorLimits, RenderError> {
    // The same Frobenius norm/tolerance is used by vector outlines and brush centerlines.
    let scale = affine.a.hypot(affine.b).hypot(affine.c.hypot(affine.d));
    if !scale.is_finite() {
        return Err(RenderError::InvalidGeometry);
    }
    let mut limits = VectorLimits {
        tolerance: 0.01 / scale.max(1.0),
        ..VectorLimits::default()
    };
    if brush {
        limits.max_flattened_segments = 65_536;
        limits.max_output_vertices = 65_536;
    }
    Ok(limits)
}

fn compile_centerline(
    source: &VectorPath,
    target: Option<&VectorPath>,
    morph: f64,
    boil_plan: Option<&Arc<BoilPlan>>,
    boil_state: Option<BoilState>,
    limits: &VectorLimits,
) -> Result<(VectorPath, rve_core::vector::CompiledVectorPath), RenderError> {
    let mut path = match target {
        Some(target) => source.morph(target, morph, limits).map_err(error)?,
        None => source.clone(),
    };
    if let (Some(plan), Some(state)) = (boil_plan, boil_state) {
        // Both primitives morph first, then vary real controls before bounded flattening.
        plan.apply(
            &mut path,
            state,
            rve_scene::ResourceLimits::default().max_abs_coordinate,
        )?;
    }
    let compiled = path.compile(limits).map_err(error)?;
    Ok((path, compiled))
}

fn preflight_boil_bindings(
    scene: &rve_scene::Scene,
    limits: &rve_scene::ResourceLimits,
) -> Result<(), RenderError> {
    let layers = || {
        scene
            .layers
            .iter()
            .chain(scene.compositions.iter().flat_map(|item| &item.layers))
    };
    let mut slots = 0usize;
    for layer in layers() {
        if let Some(geometry) = &layer.geometry {
            for (content, boil) in [
                (Some(&layer.content), geometry.source_boil.as_ref()),
                (
                    layer.mask.as_ref().map(|mask| &mask.content),
                    geometry.mask_boil.as_ref(),
                ),
            ] {
                if let Some(boil) = boil {
                    // Both vector and brush bindings use the same borrowed path eligibility.
                    if content
                        .and_then(|content| content.path_geometry())
                        .is_none()
                    {
                        return Err(error("line boil requires vector or brush path geometry"));
                    }
                    boil.validate_parameters(limits).map_err(error)?;
                }
            }
            for boil in [geometry.source_boil.as_ref(), geometry.mask_boil.as_ref()]
                .into_iter()
                .flatten()
            {
                slots = slots
                    .checked_add(boil.point_ids.len())
                    .filter(|count| {
                        *count <= limits.max_declared_boil_control_slots.min(1_048_576) as usize
                    })
                    .ok_or(RenderError::ResourceLimit(
                        "aggregate declared vector boil control slots",
                    ))?;
            }
        }
    }
    let mut bytes = 0u64;
    for layer in layers() {
        if let Some(geometry) = &layer.geometry {
            for boil in [geometry.source_boil.as_ref(), geometry.mask_boil.as_ref()]
                .into_iter()
                .flatten()
            {
                for id in &boil.point_ids {
                    bytes = bytes
                        .checked_add(id.len() as u64)
                        .filter(|count| *count <= limits.max_scene_bytes.min(16 * 1_048_576))
                        .ok_or(RenderError::ResourceLimit("aggregate vector boil ID bytes"))?;
                }
            }
        }
    }
    Ok(())
}

fn hash_boil(hash: &mut blake3::Hasher, boil: Option<&rve_scene::LineBoil>) {
    hash.update(&[u8::from(boil.is_some())]);
    let Some(boil) = boil else {
        return;
    };
    for value in [&boil.path_id].into_iter().chain(&boil.point_ids) {
        hash.update(&(value.len() as u64).to_le_bytes());
        hash.update(value.as_bytes());
    }
    hash.update(&(boil.point_ids.len() as u64).to_le_bytes());
    hash.update(&boil.seed.to_le_bytes());
    hash.update(&boil.drawing_rate_hz.numerator.to_le_bytes());
    hash.update(&boil.drawing_rate_hz.denominator.to_le_bytes());
    for value in boil.amplitude {
        hash.update(&value.to_bits().to_le_bytes());
    }
}

impl VectorCache {
    pub fn begin_frame(&mut self) {
        self.frame_vertices = 0;
        self.frame_controls = 0;
        self.frame_normalization_work = 0;
        self.frame_normalized_vertices = 0;
    }

    fn charge_controls(&mut self, count: usize) -> Result<(), RenderError> {
        self.frame_controls = self
            .frame_controls
            .checked_add(count)
            .filter(|count| *count <= MAX_BOIL_CONTROL_VISITS)
            .ok_or(RenderError::ResourceLimit(
                "expanded vector boil controls (1048576 per exposure)",
            ))?;
        Ok(())
    }

    fn make_room(&mut self, candidate: usize, extra: usize) -> Result<(), RenderError> {
        // The cache's bucket allocation can remain after clear; reserve growth/control separately.
        let control = 2 * MAX_CACHE_ENTRIES * (std::mem::size_of::<(String, CachedVector)>() + 16);
        let peak = checked_sum(&[candidate, extra, control])?;
        if peak > MAX_CACHE_BYTES {
            return Err(RenderError::ResourceLimit(
                "vector boil cache/working storage (32 MiB)",
            ));
        }
        if self
            .bytes
            .checked_add(peak)
            .is_none_or(|bytes| bytes > MAX_CACHE_BYTES)
        {
            // Evict before constructing a replacement plan or temporary morphed path.
            self.entries.clear();
            self.bytes = 0;
        }
        Ok(())
    }

    fn charge_geometry(&mut self, prepared: &PreparedVector) -> Result<(), RenderError> {
        // Cached auxiliary geometry still spends the entire exposure's topology work/vertex budget.
        self.frame_normalization_work = self
            .frame_normalization_work
            .checked_add(prepared.normalization_work)
            .filter(|work| *work <= MAX_RASTER_WORK)
            .ok_or(RenderError::ResourceLimit(
                "vector GPU normalization work (67108864 per exposure)",
            ))?;
        self.frame_normalized_vertices = self
            .frame_normalized_vertices
            .checked_add(prepared.normalized_vertices)
            .filter(|vertices| *vertices <= 1_048_576)
            .ok_or(RenderError::ResourceLimit(
                "normalized vector vertices (1048576 per exposure)",
            ))?;
        let vertices: usize = prepared
            .fills
            .iter()
            .flat_map(|fill| &fill.contours)
            .map(Vec::len)
            .sum();
        self.frame_vertices = self.frame_vertices.saturating_add(vertices);
        if self.frame_vertices > 1_048_576 {
            return Err(RenderError::ResourceLimit(
                "expanded vector vertices (1048576 per frame)",
            ));
        }
        Ok(())
    }

    pub fn admit_scene_inputs(
        &mut self,
        scene: &rve_scene::Scene,
        inputs: &RendererInputs,
    ) -> Result<(), RenderError> {
        preflight_boil_bindings(scene, &rve_scene::ResourceLimits::default())?;
        let mut hash = blake3::Hasher::new();
        hash.update(b"rve-vector-admission-v4-boil-exposure");
        // Resolved SVG DAG work is multiplied by the effective exposure, including reused renderers.
        let samples = scene
            .output
            .as_ref()
            .and_then(|output| output.temporal.as_ref())
            .map_or(1, |temporal| temporal.effective_samples());
        hash.update(&(samples as u64).to_le_bytes());
        let scopes = std::iter::once(("", scene.layers.as_slice())).chain(
            scene
                .compositions
                .iter()
                .map(|definition| (definition.id.as_str(), definition.layers.as_slice())),
        );
        for (scope, layers) in scopes {
            // Boundaries, links and multiplicity affect expanded source work even when no SVG bytes change.
            hash.update(&(scope.len() as u64).to_le_bytes());
            hash.update(scope.as_bytes());
            hash.update(&(layers.len() as u64).to_le_bytes());
            for layer in layers {
                hash_boil(
                    &mut hash,
                    layer
                        .geometry
                        .as_ref()
                        .and_then(|geometry| geometry.source_boil.as_ref()),
                );
                hash_boil(
                    &mut hash,
                    layer
                        .geometry
                        .as_ref()
                        .and_then(|geometry| geometry.mask_boil.as_ref()),
                );
                hash.update(&[u8::from(layer.mask.is_some())]);
                for content in std::iter::once(&layer.content)
                    .chain(layer.mask.iter().map(|mask| &mask.content))
                {
                    match content {
                        rve_scene::Content::Composition { composition } => {
                            hash.update(&[0]);
                            hash.update(&(composition.len() as u64).to_le_bytes());
                            hash.update(composition.as_bytes());
                        }
                        _ if content.path_geometry().is_some() => {
                            let geometry = content.path_geometry().unwrap();
                            hash.update(&[1]);
                            hash_source(&mut hash, geometry.source);
                            if let Some(morph) = geometry.morph {
                                hash.update(&[1]);
                                hash_source(&mut hash, &morph.target);
                            } else {
                                hash.update(&[0]);
                            }
                        }
                        _ => {
                            hash.update(&[2]);
                        }
                    }
                }
            }
        }
        let signature = hash.finalize();
        if self.admitted_sources == Some(signature) {
            return Ok(());
        }
        // Source edits on a reused renderer must obey the same aggregate/topology admission as construction.
        // Hash borrowed geometry and DAG structure: paint/timing edits do not cause repeated SVG parsing.
        validate_inputs(scene, inputs, &rve_scene::ResourceLimits::default())?;
        self.admitted_sources = Some(signature);
        Ok(())
    }
    pub fn get(
        &mut self,
        inputs: &RendererInputs,
        key: &str,
        shape: &VectorShape,
        affine: Affine,
        frame: u64,
    ) -> Result<Arc<PreparedVector>, RenderError> {
        let reveal = shape.reveal_at(frame);
        self.get_state(
            inputs,
            key,
            shape,
            affine,
            reveal,
            shape.morph_at(frame),
            None,
            None,
        )
    }

    pub fn get_sample(
        &mut self,
        inputs: &RendererInputs,
        key: &str,
        shape: &VectorShape,
        affine: Affine,
        sample: FrameSample,
    ) -> Result<Arc<PreparedVector>, RenderError> {
        if sample.is_integral() {
            return self.get(inputs, key, shape, affine, sample.whole());
        }
        // Cache the effective interval/morph, not a floored frame or the authoring curves alone.
        self.get_state(
            inputs,
            key,
            shape,
            affine,
            shape.reveal_at_sample(sample),
            shape.morph_at_sample(sample),
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn get_sample_boil(
        &mut self,
        inputs: &RendererInputs,
        key: &str,
        shape: &VectorShape,
        affine: Affine,
        sample: FrameSample,
        context: Option<BoilContext<'_>>,
        budget: VectorBudget<'_>,
    ) -> Result<Arc<PreparedVector>, RenderError> {
        if context.is_none() && !budget.normalize_for_gpu {
            return self.get_sample(inputs, key, shape, affine, sample);
        }
        if let Some(context) = context {
            context
                .modifier
                .validate_parameters(&rve_scene::ResourceLimits::default())
                .map_err(error)?;
            if context.modifier.is_active() {
                // Cached geometry still consumes whole-exposure control work.
                self.charge_controls(context.modifier.point_ids.len())?;
            }
        }
        // Preserve the integer fast-path arithmetic for legacy GPU vectors as well as CPU vectors.
        let reveal = if sample.is_integral() {
            shape.reveal_at(sample.whole())
        } else {
            shape.reveal_at_sample(sample)
        };
        let morph = if sample.is_integral() {
            shape.morph_at(sample.whole())
        } else {
            shape.morph_at_sample(sample)
        };
        self.get_state(
            inputs,
            key,
            shape,
            affine,
            reveal,
            morph,
            context.map(|context| (context, sample)),
            Some(budget),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn get_state(
        &mut self,
        inputs: &RendererInputs,
        key: &str,
        shape: &VectorShape,
        affine: Affine,
        reveal: rve_scene::vector::RevealRange,
        morph: f64,
        boil: Option<(BoilContext<'_>, FrameSample)>,
        budget: Option<VectorBudget<'_>>,
    ) -> Result<Arc<PreparedVector>, RenderError> {
        let matrix = [affine.a, affine.b, affine.c, affine.d, affine.x, affine.y].map(f64::to_bits);
        let normalize_for_gpu = budget
            .as_ref()
            .is_some_and(|budget| budget.normalize_for_gpu);
        let normalization_bytes = if normalize_for_gpu {
            MAX_NORMALIZATION_BYTES
        } else {
            0
        };
        let geometry = [reveal.start, reveal.end, morph].map(f64::to_bits);
        let admission =
            boil.map(|(context, _)| crate::vector_boil::admission_signature(context, key));
        if let Some(cached) = self.entries.get(key).filter(|entry| &entry.shape == shape)
            && (boil.is_none() || cached.boil_admission == admission)
            && let Some((cached_state, cached_matrix, prepared)) = &cached.prepared
            && cached_state.geometry == geometry
            && *cached_matrix == matrix
            && prepared.gpu_fills.is_some() == normalize_for_gpu
        {
            let active = match boil {
                Some((context, sample)) if context.modifier.is_active() => Some(
                    cached
                        .boil_plan
                        .as_ref()
                        .ok_or_else(|| error("missing admitted boil plan"))?
                        .state(context, sample)?,
                ),
                _ => None,
            };
            if cached_state.boil == active {
                if let Some(budget) = &budget {
                    budget.cached(prepared)?;
                }
                let prepared = Arc::clone(prepared);
                self.charge_geometry(&prepared)?;
                return Ok(prepared);
            }
        }
        let limits = VectorLimits::default();
        let mut cached = if self
            .entries
            .get(key)
            .is_some_and(|entry| &entry.shape == shape)
        {
            let cached = self.entries.remove(key).unwrap();
            self.bytes -= cached.bytes;
            cached
        } else {
            if let Some(old) = self.entries.remove(key) {
                self.bytes -= old.bytes;
            }
            if boil.is_some() || normalize_for_gpu {
                let plan = crate::vector_boil::plan_reservation(
                    boil.map_or(0, |(context, _)| context.modifier.point_ids.len()),
                )?;
                let source = source_reservation(shape, key)?;
                let peak = checked_sum(&[
                    source,
                    plan.retained,
                    plan.transient,
                    MAX_PREPARED_VECTOR_BYTES,
                    normalization_bytes,
                ])?;
                self.make_room(0, peak)?;
                if let Some(budget) = &budget {
                    budget.peak(peak)?;
                }
            }
            let source = resolve(&shape.source, inputs, &limits)?;
            let target = shape
                .morph
                .as_ref()
                .map(|m| resolve(&m.target, inputs, &limits))
                .transpose()?;
            if let Some(target) = &target
                && boil.is_none()
            {
                // Named SVG correspondence is admitted after immutable bytes resolve, even at progress zero.
                source.morph(target, 0.0, &limits).map_err(error)?;
            }
            let bytes = std::mem::size_of::<CachedVector>()
                + key.len()
                + source_bytes(&shape.source)
                + path_bytes(&source)
                + shape.morph.as_ref().map_or(0, |m| {
                    source_bytes(&m.target)
                        + m.keyframes.len() * std::mem::size_of::<rve_scene::VectorMorphKeyframe>()
                })
                + shape.reveal.as_ref().map_or(0, |r| {
                    r.keyframes.len() * std::mem::size_of::<rve_scene::VectorRevealKeyframe>()
                })
                + shape
                    .stroke
                    .as_ref()
                    .map_or(0, |s| s.dash_array.len() * std::mem::size_of::<f64>())
                + target.as_ref().map_or(0, path_bytes);
            if bytes > MAX_CACHE_BYTES {
                return Err(RenderError::ResourceLimit("vector source cache (32 MiB)"));
            }
            CachedVector {
                shape: shape.clone(),
                source,
                target,
                prepared: None,
                boil_admission: None,
                boil_domain: None,
                boil_plan: None,
                bytes,
            }
        };
        if let Some((context, _)) = boil {
            if cached.boil_admission != admission {
                let reservation =
                    crate::vector_boil::plan_reservation(context.modifier.point_ids.len())?;
                let transient_path = path_reservation(cached.source.commands.len())?;
                let extra = checked_sum(&[
                    reservation.retained,
                    reservation.transient,
                    transient_path,
                    MAX_PREPARED_VECTOR_BYTES,
                    normalization_bytes,
                ])?;
                self.make_room(cached.bytes, extra)?;
                if let Some(budget) = &budget {
                    budget.peak(extra)?;
                }
                // Alias maps and copied point plans are allocated only after both budgets admit them.
                context
                    .modifier
                    .validate_resolved(
                        &cached.source,
                        cached.target.as_ref(),
                        &rve_scene::ResourceLimits::default(),
                    )
                    .map_err(error)?;
                let domain = context
                    .modifier
                    .is_active()
                    .then(|| crate::vector_boil::domain_signature(context, key));
                if cached.boil_domain != domain {
                    if let Some((_, _, old)) = cached.prepared.take() {
                        cached.bytes -= old.bytes;
                    }
                    if let Some(old) = cached.boil_plan.take() {
                        cached.bytes -= old.capacity_bytes();
                    }
                    cached.boil_plan = domain.map(|_| Arc::new(BoilPlan::compile(context, key)));
                    if let Some(plan) = &cached.boil_plan {
                        cached.bytes = checked_sum(&[cached.bytes, plan.capacity_bytes()])?;
                    }
                    cached.boil_domain = domain;
                }
                cached.boil_admission = admission;
            }
        } else {
            // Legacy/no-modifier state carries no latent dynamic geometry identity.
            if let Some(old) = cached.boil_plan.take() {
                cached.bytes -= old.capacity_bytes();
            }
            cached.boil_domain = None;
            cached.boil_admission = None;
        }
        let boil_state = match (boil, cached.boil_plan.as_ref()) {
            (Some((context, sample)), Some(plan)) if context.modifier.is_active() => {
                Some(plan.state(context, sample)?)
            }
            _ => None,
        };
        let state = VectorState {
            geometry,
            boil: boil_state,
        };
        // A rate edit can preserve the same held drawing, and zero amplitude preserves legacy Arcs.
        if let Some((cached_state, cached_matrix, prepared)) = &cached.prepared
            && *cached_state == state
            && *cached_matrix == matrix
            && prepared.gpu_fills.is_some() == normalize_for_gpu
        {
            if let Some(budget) = &budget {
                budget.cached(prepared)?;
            }
            let prepared = Arc::clone(prepared);
            self.charge_geometry(&prepared)?;
            self.bytes = checked_sum(&[self.bytes, cached.bytes])?;
            self.entries.insert(key.into(), cached);
            return Ok(prepared);
        }
        if let Some((_, _, old)) = cached.prepared.take() {
            cached.bytes -= old.bytes;
        }
        if boil.is_some() || normalize_for_gpu {
            let transient = checked_sum(&[
                path_reservation(cached.source.commands.len())?,
                cached
                    .boil_plan
                    .as_ref()
                    .map_or(0, |plan| plan.slots() * std::mem::size_of::<[f64; 2]>()),
            ])?;
            self.make_room(
                cached.bytes,
                checked_sum(&[transient, MAX_PREPARED_VECTOR_BYTES, normalization_bytes])?,
            )?;
            if let Some(budget) = &budget {
                budget.peak(checked_sum(&[
                    transient,
                    MAX_PREPARED_VECTOR_BYTES,
                    normalization_bytes,
                    budget.plan_bytes(cached.boil_plan.as_ref()),
                ])?)?;
            }
        }
        let prepared = Arc::new(prepare(
            &cached.source,
            cached.target.as_ref(),
            shape,
            affine,
            reveal,
            morph,
            cached.boil_plan.as_ref(),
            boil_state,
            normalize_for_gpu,
            MAX_RASTER_WORK.saturating_sub(self.frame_normalization_work),
            1_048_576usize.saturating_sub(self.frame_normalized_vertices),
        )?);
        if let Some(budget) = &budget {
            budget.cached(&prepared)?;
        }
        self.charge_geometry(&prepared)?;
        cached.bytes += prepared.bytes;
        if cached.bytes > MAX_CACHE_BYTES {
            return Err(RenderError::ResourceLimit("vector geometry cache (32 MiB)"));
        }
        // One prepared instant per key prevents long timelines and random seeks from growing memory.
        if self.entries.len() >= MAX_CACHE_ENTRIES || self.bytes + cached.bytes > MAX_CACHE_BYTES {
            self.entries.clear();
            self.bytes = 0;
        }
        cached.prepared = Some((state, matrix, Arc::clone(&prepared)));
        self.bytes += cached.bytes;
        self.entries.insert(key.into(), cached);
        Ok(prepared)
    }
}

#[allow(clippy::too_many_arguments)]
fn prepare(
    source: &VectorPath,
    target: Option<&VectorPath>,
    shape: &VectorShape,
    affine: Affine,
    reveal: rve_scene::vector::RevealRange,
    morph: f64,
    boil_plan: Option<&Arc<BoilPlan>>,
    boil_state: Option<BoilState>,
    normalize_for_gpu: bool,
    normalization_work_limit: u64,
    normalized_vertex_limit: usize,
) -> Result<PreparedVector, RenderError> {
    let limits = centerline_limits(affine, false)?;
    let (path, compiled) =
        compile_centerline(source, target, morph, boil_plan, boil_state, &limits)?;
    let mut result = PreparedVector {
        fills: Vec::new(),
        gpu_fills: None,
        normalization_work: 0,
        normalized_vertices: 0,
        bytes: std::mem::size_of::<PreparedVector>(),
        boil_plan: boil_plan.cloned(),
    };
    let mut vertices = 0;
    if shape.fill {
        result.fills.push(device_fill(
            compiled.polylines(),
            path.fill_rule,
            affine,
            &mut vertices,
        )?);
    }
    if let Some(style) = &shape.stroke
        && let Some(outline) =
            rve_graphics::vector::stroke_outline(&compiled, style, reveal, &limits)
                .map_err(error)?
    {
        let expanded_limits = VectorLimits {
            max_commands: limits.max_output_vertices,
            ..limits
        };
        let expanded = outline.compile(&expanded_limits).map_err(error)?;
        result.fills.push(device_fill(
            expanded.polylines(),
            outline.fill_rule,
            affine,
            &mut vertices,
        )?);
    }
    if normalize_for_gpu {
        let mut fills = Vec::with_capacity(result.fills.len());
        for fill in &result.fills {
            fills.push(normalize_fill(
                fill,
                &mut result.normalization_work,
                normalization_work_limit,
                &mut result.normalized_vertices,
                normalized_vertex_limit.min(MAX_NORMALIZED_VERTICES),
            )?);
        }
        result.gpu_fills = Some(fills);
    }
    result.bytes = result.capacity_bytes();
    Ok(result)
}
fn device_fill(
    polylines: &[Polyline],
    rule: FillRule,
    affine: Affine,
    vertices: &mut usize,
) -> Result<PreparedFill, RenderError> {
    let mut contours = Vec::new();
    for poly in polylines {
        if poly.points.len() < 3 {
            continue;
        }
        *vertices += poly.points.len();
        if *vertices > MAX_DEVICE_VERTICES {
            return Err(RenderError::ResourceLimit(
                "vector device vertices (65536 per content)",
            ));
        }
        let mut contour = Vec::with_capacity(poly.points.len());
        for point in &poly.points {
            let p = affine.point(point[0], point[1]);
            // Fail explicitly before backend fixed-point clipping can silently discard unrepresentable paths.
            if !p.0.is_finite()
                || !p.1.is_finite()
                || p.0.abs() > 1_000_000_000.0
                || p.1.abs() > 1_000_000_000.0
            {
                return Err(RenderError::InvalidGeometry);
            }
            contour.push(p);
        }
        contours.push(contour);
    }
    Ok(PreparedFill { contours, rule })
}

// A vertical arrangement partitions arbitrary winding/parity polygons into disjoint trapezoids.
// Integrating clipped trapezoids gives an independent area reference instead of low-sample AA.
type Point = (f64, f64);
#[derive(Clone, Copy)]
struct Edge {
    a: Point,
    b: Point,
}
impl Edge {
    fn y(self, x: f64) -> f64 {
        self.a.1 + (x - self.a.0) / (self.b.0 - self.a.0) * (self.b.1 - self.a.1)
    }
    fn min_x(self) -> f64 {
        self.a.0.min(self.b.0)
    }
    fn max_x(self) -> f64 {
        self.a.0.max(self.b.0)
    }
    fn min_y(self) -> f64 {
        self.a.1.min(self.b.1)
    }
    fn max_y(self) -> f64 {
        self.a.1.max(self.b.1)
    }
}

fn normalization_charge(work: &mut u64, amount: u64, limit: u64) -> Result<(), RenderError> {
    *work = work
        .checked_add(amount)
        .filter(|work| *work <= limit)
        .ok_or(RenderError::ResourceLimit(
            "vector GPU normalization work (67108864 per exposure)",
        ))?;
    Ok(())
}

fn bounded_push<T>(
    values: &mut Vec<T>,
    value: T,
    limit: usize,
    name: &'static str,
) -> Result<(), RenderError> {
    if values.len() >= limit {
        return Err(RenderError::ResourceLimit(name));
    }
    if values.len() == values.capacity() {
        // Reserve exact bounded growth before push, never let an untrusted output double past its cap.
        let capacity = values.capacity().saturating_mul(2).max(4).min(limit);
        values.reserve_exact(capacity - values.len());
    }
    values.push(value);
    Ok(())
}

fn normalize_fill(
    fill: &PreparedFill,
    work: &mut u64,
    work_limit: u64,
    vertices: &mut usize,
    vertex_limit: usize,
) -> Result<PreparedFill, RenderError> {
    let count = fill.contours.iter().map(Vec::len).sum::<usize>();
    if count > MAX_DEVICE_VERTICES {
        return Err(RenderError::ResourceLimit(
            "vector GPU normalization input vertices (65536)",
        ));
    }
    normalization_charge(work, count as u64, work_limit)?;
    // The caller reserves the full bounded edge/event/active/output peak in both metadata budgets.
    let mut edges = Vec::with_capacity(count);
    let mut events = Vec::with_capacity(count.min(MAX_NORMALIZATION_EVENTS));
    for contour in &fill.contours {
        let Some(mut a) = contour.last().copied() else {
            continue;
        };
        for b in contour.iter().copied() {
            if a.0 != b.0 {
                edges.push(Edge { a, b });
            }
            bounded_push(
                &mut events,
                a.0,
                MAX_NORMALIZATION_EVENTS,
                "vector GPU normalization events (262144)",
            )?;
            a = b;
        }
    }
    // Sort edges by min_x so intersection search and slab active-edge tracking only visit
    // overlapping X-intervals (O(E log E + k) instead of O(E^2)) while producing identical results.
    normalization_charge(
        work,
        (edges.len() as u64).saturating_mul(u64::from(edges.len().max(1).ilog2() + 1)),
        work_limit,
    )?;
    edges.sort_unstable_by(|a, b| a.min_x().total_cmp(&b.min_x()));
    for (index, a) in edges.iter().enumerate() {
        let a_max_x = a.max_x();
        let a_min_y = a.min_y();
        let a_max_y = a.max_y();
        let mut checked: u64 = 0;
        for b in &edges[index + 1..] {
            if b.min_x() > a_max_x {
                break;
            }
            checked += 1;
            if b.min_y() > a_max_y || b.max_y() < a_min_y {
                continue;
            }
            let r = (a.b.0 - a.a.0, a.b.1 - a.a.1);
            let s = (b.b.0 - b.a.0, b.b.1 - b.a.1);
            let denominator = r.0 * s.1 - r.1 * s.0;
            if denominator == 0.0 {
                continue;
            }
            let q = (b.a.0 - a.a.0, b.a.1 - a.a.1);
            let t = (q.0 * s.1 - q.1 * s.0) / denominator;
            let u = (q.0 * r.1 - q.1 * r.0) / denominator;
            if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
                bounded_push(
                    &mut events,
                    a.a.0 + t * r.0,
                    MAX_NORMALIZATION_EVENTS,
                    "vector GPU normalization events (262144)",
                )?;
            }
        }
        normalization_charge(work, checked.max(1), work_limit)?;
    }
    normalization_charge(
        work,
        (events.len() as u64).saturating_mul(u64::from(events.len().max(1).ilog2() + 1)),
        work_limit,
    )?;
    events.sort_unstable_by(f64::total_cmp);
    events.dedup();
    let mut active = Vec::with_capacity(edges.len().min(64));
    let mut sweep = Vec::with_capacity(edges.len().min(64));
    let mut next_edge = 0usize;
    let mut contours = Vec::new();
    for slab in events.windows(2) {
        let middle = slab[0] + (slab[1] - slab[0]) * 0.5;
        while next_edge < edges.len() && edges[next_edge].min_x() < middle {
            if edges[next_edge].max_x() > middle {
                sweep.push(next_edge);
            }
            next_edge += 1;
        }
        sweep.retain(|&idx| edges[idx].max_x() > middle);
        active.clear();
        normalization_charge(work, (sweep.len() as u64).max(1), work_limit)?;
        for &index in &sweep {
            let edge = edges[index];
            active.push((edge.y(middle), index));
        }
        normalization_charge(
            work,
            (active.len() as u64).saturating_mul(u64::from(active.len().max(1).ilog2() + 1) + 1),
            work_limit,
        )?;
        active.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let (mut winding, mut parity, mut bottom) = (0_i64, false, None);
        for (_, index) in active.iter().copied() {
            let before = match fill.rule {
                FillRule::NonZero => winding != 0,
                FillRule::EvenOdd => parity,
            };
            winding += if edges[index].b.0 > edges[index].a.0 {
                1
            } else {
                -1
            };
            parity = !parity;
            let after = match fill.rule {
                FillRule::NonZero => winding != 0,
                FillRule::EvenOdd => parity,
            };
            if !before && after {
                bottom = Some(index);
            }
            if before && !after {
                let bottom = edges[bottom.take().ok_or(RenderError::InvalidGeometry)?];
                let top = edges[index];
                if top.y(middle) <= bottom.y(middle) {
                    continue;
                }
                let next = vertices
                    .checked_add(4)
                    .filter(|vertices| *vertices <= vertex_limit)
                    .ok_or(RenderError::ResourceLimit(
                        "normalized vector vertices (65536 per content; 1048576 per exposure)",
                    ))?;
                // Each interior span is disjoint and has consistent orientation: resulting winding is0/1.
                let trapezoid = vec![
                    (slab[0], bottom.y(slab[0])),
                    (slab[1], bottom.y(slab[1])),
                    (slab[1], top.y(slab[1])),
                    (slab[0], top.y(slab[0])),
                ];
                if trapezoid
                    .iter()
                    .any(|point| !point.0.is_finite() || !point.1.is_finite())
                {
                    return Err(RenderError::InvalidGeometry);
                }
                bounded_push(
                    &mut contours,
                    trapezoid,
                    MAX_NORMALIZED_VERTICES / 4,
                    "normalized vector contours (16384 per fill)",
                )?;
                *vertices = next;
            }
        }
    }
    Ok(PreparedFill {
        contours,
        rule: FillRule::NonZero,
    })
}

fn charge(work: &mut u64, amount: u64) -> Result<(), RenderError> {
    *work = work.saturating_add(amount);
    if *work > MAX_RASTER_WORK {
        return Err(RenderError::ResourceLimit(
            "vector CPU area-integration work (67108864 per frame)",
        ));
    }
    Ok(())
}
pub(super) fn raster(
    prepared: &PreparedVector,
    mask: &mut tiny_skia::Mask,
    scratch: &mut [f32],
    work: &mut u64,
) -> Result<[u32; 4], RenderError> {
    mask.data_mut().fill(0);
    let (width, height) = (mask.width(), mask.height());
    let mut bounds = [width, 0, height, 0];
    // Slabs are visited left to right. Initialize only newly covered intervals
    // and the gaps between them. Scratch may hold arbitrary prior text coverage.
    let mut spans = vec![[width, 0u32]; height as usize];
    for fill in &prepared.fills {
        let (mut top_row, mut end_row) = (height, 0u32);
        let mut edges = Vec::new();
        let mut events = vec![0.0, f64::from(mask.width())];
        for contour in &fill.contours {
            let Some(mut a) = contour.last().copied() else {
                continue;
            };
            for b in contour.iter().copied() {
                if a.0 != b.0 {
                    edges.push(Edge { a, b });
                }
                if a.0 > 0.0 && a.0 < f64::from(mask.width()) {
                    events.push(a.0);
                }
                a = b;
            }
        }
        charge(
            work,
            (edges.len() as u64).saturating_mul(u64::from(edges.len().max(1).ilog2() + 1)),
        )?;
        edges.sort_unstable_by(|a, b| a.min_x().total_cmp(&b.min_x()));
        for (i, a) in edges.iter().enumerate() {
            let a_max_x = a.max_x();
            let a_min_y = a.min_y();
            let a_max_y = a.max_y();
            let mut checked: u64 = 0;
            for b in &edges[i + 1..] {
                if b.min_x() > a_max_x {
                    break;
                }
                checked += 1;
                if b.min_y() > a_max_y || b.max_y() < a_min_y {
                    continue;
                }
                let r = (a.b.0 - a.a.0, a.b.1 - a.a.1);
                let s = (b.b.0 - b.a.0, b.b.1 - b.a.1);
                let denominator = r.0 * s.1 - r.1 * s.0;
                if denominator == 0.0 {
                    continue;
                }
                let q = (b.a.0 - a.a.0, b.a.1 - a.a.1);
                let t = (q.0 * s.1 - q.1 * s.0) / denominator;
                let u = (q.0 * r.1 - q.1 * r.0) / denominator;
                let x = a.a.0 + t * r.0;
                if (0.0..=1.0).contains(&t)
                    && (0.0..=1.0).contains(&u)
                    && x > 0.0
                    && x < f64::from(mask.width())
                {
                    if events.len() >= 262_144 {
                        return Err(RenderError::ResourceLimit(
                            "vector CPU intersection events (262144)",
                        ));
                    }
                    events.push(x);
                }
            }
            charge(work, checked.max(1))?;
        }
        charge(
            work,
            (events.len() as u64).saturating_mul(u64::from(events.len().max(1).ilog2() + 1)),
        )?;
        events.sort_by(f64::total_cmp);
        events.dedup();
        let mut active = Vec::new();
        let mut sweep = Vec::new();
        let mut next_edge = 0usize;
        let (mut lower, mut strip, mut left, mut clipped) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for slab in events.windows(2) {
            let middle = slab[0] + (slab[1] - slab[0]) * 0.5;
            while next_edge < edges.len() && edges[next_edge].min_x() < middle {
                if edges[next_edge].max_x() > middle {
                    sweep.push(next_edge);
                }
                next_edge += 1;
            }
            sweep.retain(|&idx| edges[idx].max_x() > middle);
            active.clear();
            charge(work, (sweep.len() as u64).max(1))?;
            for &index in &sweep {
                let edge = edges[index];
                active.push((edge.y(middle), index));
            }
            charge(
                work,
                (active.len() as u64).saturating_mul(u64::from(active.len().max(1).ilog2() + 1)),
            )?;
            active.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (mut winding, mut parity, mut bottom) = (0i64, false, None);
            for (_, index) in active.iter().copied() {
                let before = match fill.rule {
                    FillRule::NonZero => winding != 0,
                    FillRule::EvenOdd => parity,
                };
                winding += if edges[index].b.0 > edges[index].a.0 {
                    1
                } else {
                    -1
                };
                parity = !parity;
                let after = match fill.rule {
                    FillRule::NonZero => winding != 0,
                    FillRule::EvenOdd => parity,
                };
                if !before && after {
                    bottom = Some(index);
                }
                if before && !after {
                    let bottom = edges[bottom.take().ok_or(RenderError::InvalidGeometry)?];
                    let top = edges[index];
                    let polygon = [
                        (slab[0], bottom.y(slab[0])),
                        (slab[1], bottom.y(slab[1])),
                        (slab[1], top.y(slab[1])),
                        (slab[0], top.y(slab[0])),
                    ];
                    let min_y = polygon
                        .iter()
                        .map(|p| p.1)
                        .fold(f64::INFINITY, f64::min)
                        .floor()
                        .clamp(0.0, f64::from(mask.height()))
                        as u32;
                    let max_y = polygon
                        .iter()
                        .map(|p| p.1)
                        .fold(f64::NEG_INFINITY, f64::max)
                        .ceil()
                        .clamp(0.0, f64::from(mask.height()))
                        as u32;
                    for y in min_y..max_y {
                        charge(work, 32)?;
                        crate::geometry::clip(&polygon, &mut lower, 1, f64::from(y), true);
                        crate::geometry::clip(&lower, &mut strip, 1, f64::from(y) + 1.0, false);
                        if strip.len() < 3 {
                            continue;
                        }
                        let min_x = strip
                            .iter()
                            .map(|p| p.0)
                            .fold(f64::INFINITY, f64::min)
                            .floor()
                            .clamp(0.0, f64::from(mask.width()))
                            as u32;
                        let max_x = strip
                            .iter()
                            .map(|p| p.0)
                            .fold(f64::NEG_INFINITY, f64::max)
                            .ceil()
                            .clamp(0.0, f64::from(mask.width()))
                            as u32;
                        charge(work, u64::from(max_x - min_x) * 32)?;
                        if min_x >= max_x {
                            continue;
                        }
                        let base = y as usize * width as usize;
                        let [lo, hi] = &mut spans[y as usize];
                        if *hi == 0 {
                            *lo = min_x;
                            *hi = min_x;
                            top_row = top_row.min(y);
                            end_row = end_row.max(y + 1);
                        }
                        if min_x < *lo {
                            scratch[base + min_x as usize..base + *lo as usize].fill(0.);
                            *lo = min_x;
                        }
                        if max_x > *hi {
                            scratch[base + *hi as usize..base + max_x as usize].fill(0.);
                            *hi = max_x;
                        }
                        for x in min_x..max_x {
                            crate::geometry::clip(&strip, &mut left, 0, f64::from(x), true);
                            crate::geometry::clip(
                                &left,
                                &mut clipped,
                                0,
                                f64::from(x) + 1.0,
                                false,
                            );
                            scratch[(y * mask.width() + x) as usize] +=
                                crate::geometry::area(&clipped) as f32;
                        }
                    }
                }
            }
        }
        for y in top_row..end_row {
            let [lo, hi] = std::mem::replace(&mut spans[y as usize], [width, 0]);
            if hi == 0 {
                continue;
            }
            let base = y as usize * width as usize;
            let span = base + lo as usize..base + hi as usize;
            let row = &mut mask.data_mut()[span.clone()];
            for (alpha, area) in row.iter_mut().zip(&scratch[span]) {
                // Fill and stroke keep the same per-operation source-over rounding.
                let source = area.clamp(0., 1.);
                *alpha = crate::quantize(source + f32::from(*alpha) / 255. * (1. - source));
            }
            if let Some(first) = row.iter().position(|x| *x != 0) {
                let last = row.iter().rposition(|x| *x != 0).unwrap();
                bounds[0] = bounds[0].min(lo + first as u32);
                bounds[1] = bounds[1].max(lo + last as u32 + 1);
                bounds[2] = bounds[2].min(y);
                bounds[3] = bounds[3].max(y + 1);
            }
        }
    }
    Ok(if bounds[3] == 0 { [0; 4] } else { bounds })
}

/// Validate byte-dependent geometry before project validation or edit persistence can succeed.
pub(super) fn validate_inputs(
    scene: &rve_scene::Scene,
    inputs: &RendererInputs,
    limits: &rve_scene::ResourceLimits,
) -> Result<(), RenderError> {
    preflight_boil_bindings(scene, limits)?;
    let mut named = std::collections::BTreeMap::new();
    let mut commands = 0usize;
    let mut retained = 0usize;
    for layer in scene.layers.iter().chain(
        scene
            .compositions
            .iter()
            .flat_map(|composition| &composition.layers),
    ) {
        for (content, boil) in std::iter::once((
            &layer.content,
            layer
                .geometry
                .as_ref()
                .and_then(|geometry| geometry.source_boil.as_ref()),
        ))
        .chain(layer.mask.iter().map(|mask| {
            (
                &mask.content,
                layer
                    .geometry
                    .as_ref()
                    .and_then(|geometry| geometry.mask_boil.as_ref()),
            )
        })) {
            let Some(geometry) = content.path_geometry() else {
                continue;
            };
            let mut admit = |source: &VectorSource| -> Result<Arc<VectorPath>, RenderError> {
                let count = match source {
                    VectorSource::Inline { path } => path.commands.len(),
                    VectorSource::SvgPath { .. } => limits.vector.max_commands.min(16_384),
                };
                if count > limits.vector.max_commands.min(16_384) {
                    return Err(RenderError::ResourceLimit(
                        "resolved vector source commands",
                    ));
                }
                let plan = boil
                    .map(|boil| crate::vector_boil::plan_reservation(boil.point_ids.len()))
                    .transpose()?;
                // Admit resolution, source+target coexistence and temporary topology work
                // before parsing/cloning, including dormant brushes without a boil modifier.
                let peak = checked_sum(&[
                    retained,
                    plan.map_or(0, |plan| plan.transient),
                    path_reservation(count)?,
                    path_reservation(limits.vector.max_commands.min(16_384))?,
                    path_reservation(limits.vector.max_commands.min(16_384))?,
                ])?;
                if peak > MAX_CACHE_BYTES {
                    return Err(RenderError::ResourceLimit(
                        "vector input-validation working storage (32 MiB)",
                    ));
                }
                let path = if let VectorSource::SvgPath { asset, path_id } = source {
                    let key = (asset.clone(), path_id.clone());
                    if let Some(path) = named.get(&key) {
                        Arc::clone(path)
                    } else {
                        let path = Arc::new(resolve(source, inputs, &limits.vector)?);
                        retained = checked_sum(&[
                            retained,
                            path_bytes(&path),
                            asset.len(),
                            path_id.len(),
                            128,
                        ])?;
                        if retained > MAX_CACHE_BYTES {
                            return Err(RenderError::ResourceLimit(
                                "vector input validation cache (32 MiB)",
                            ));
                        }
                        named.insert(key, Arc::clone(&path));
                        path
                    }
                } else {
                    Arc::new(resolve(source, inputs, &limits.vector)?)
                };
                commands = commands.saturating_add(path.commands.len());
                if commands > limits.max_total_vector_commands {
                    return Err(RenderError::ResourceLimit(
                        "aggregate resolved vector commands",
                    ));
                }
                validate_resolved_coordinates(&path, limits)?;
                Ok(path)
            };
            let source = admit(geometry.source)?;
            let target = geometry
                .morph
                .map(|morph| admit(&morph.target))
                .transpose()?;
            if let Some(boil) = boil {
                // Immutable SVG bytes must resolve and validate before edit persistence or cache lookup.
                boil.validate_resolved(&source, target.as_deref(), limits)
                    .map_err(error)?;
            } else if let Some(target) = &target {
                source.morph(target, 0.0, &limits.vector).map_err(error)?;
            }
        }
    }
    // Named SVGs have no inline command count in scene validation. Weight their resolved
    // commands through the bounded DAG too, so repeated instances cannot evade admission.
    fn visual_commands(
        scene: &rve_scene::Scene,
        layers: &[rve_scene::Layer],
        named: &std::collections::BTreeMap<(String, String), Arc<VectorPath>>,
        memo: &mut std::collections::BTreeMap<String, [usize; 2]>,
        maximum: usize,
        maximum_controls: usize,
        multiplier: usize,
    ) -> Result<[usize; 2], RenderError> {
        let mut total = [0usize; 2];
        for layer in layers {
            for content in
                std::iter::once(&layer.content).chain(layer.mask.iter().map(|mask| &mask.content))
            {
                if let Some(geometry) = content.path_geometry() {
                    for source in std::iter::once(geometry.source)
                        .chain(geometry.morph.iter().map(|morph| &morph.target))
                    {
                        let commands = match source {
                            VectorSource::Inline { path } => path.commands.len(),
                            VectorSource::SvgPath { asset, path_id } => named
                                .get(&(asset.clone(), path_id.clone()))
                                .map_or(0, |path| path.commands.len()),
                        };
                        total[0] = total[0].saturating_add(commands);
                    }
                }
            }
            if let Some(geometry) = &layer.geometry {
                total[1] = total[1].saturating_add(geometry.active_control_visits());
            }
            if let rve_scene::Content::Composition { composition } = &layer.content {
                let count = if let Some(count) = memo.get(composition) {
                    *count
                } else {
                    let view = scene
                        .composition(composition)
                        .ok_or_else(|| RenderError::Validation("missing composition".into()))?;
                    let count = visual_commands(
                        scene,
                        view.layers,
                        named,
                        memo,
                        maximum,
                        maximum_controls,
                        multiplier,
                    )?;
                    memo.insert(composition.clone(), count);
                    count
                };
                total[0] = total[0].saturating_add(count[0]);
                total[1] = total[1].saturating_add(count[1]);
            }
            if total[0].saturating_mul(multiplier) > maximum {
                return Err(RenderError::ResourceLimit(
                    "expanded resolved vector commands",
                ));
            }
            if total[1].saturating_mul(multiplier) > maximum_controls {
                return Err(RenderError::ResourceLimit(
                    "expanded resolved vector boil controls",
                ));
            }
        }
        Ok(total)
    }
    let mut memo = std::collections::BTreeMap::new();
    let multiplier = scene
        .output
        .as_ref()
        .and_then(|output| output.temporal.as_ref())
        .map_or(1, |temporal| temporal.effective_samples());
    let maximum_controls = limits
        .max_boil_control_visits
        .min(rve_scene::MAX_BOIL_CONTROL_VISITS) as usize;
    visual_commands(
        scene,
        &scene.layers,
        &named,
        &mut memo,
        limits.max_total_vector_commands,
        maximum_controls,
        multiplier,
    )?;
    for definition in &scene.compositions {
        if !memo.contains_key(&definition.id) {
            let count = visual_commands(
                scene,
                &definition.layers,
                &named,
                &mut memo,
                limits.max_total_vector_commands,
                maximum_controls,
                multiplier,
            )?;
            memo.insert(definition.id.clone(), count);
        }
    }
    Ok(())
}

#[cfg(test)]
mod centerline_tests {
    use super::*;

    fn source() -> VectorSource {
        VectorSource::Inline {
            path: VectorPath {
                fill_rule: FillRule::NonZero,
                commands: vec![
                    PathCommand::Move { to: [0.0, 0.0] },
                    PathCommand::Line { to: [10.0, 0.0] },
                    PathCommand::Move { to: [20.0, 5.0] },
                    PathCommand::Line { to: [20.0, 15.0] },
                ],
            },
        }
    }

    fn identity() -> Affine {
        Affine {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            x: 0.0,
            y: 0.0,
        }
    }

    fn budget(retained: &HashSet<usize>) -> CenterlineBudget<'_> {
        CenterlineBudget {
            remaining_cache: MAX_CACHE_BYTES,
            remaining_prepared: 128 * 1024 * 1024,
            retained_boil_plans: retained,
        }
    }

    #[test]
    fn reveal_returns_full_disconnected_centerline_and_borrowed_clock() {
        let source = source();
        let reveal = rve_scene::VectorReveal {
            keyframes: vec![rve_scene::VectorRevealKeyframe {
                frame: 0,
                range: rve_scene::vector::RevealRange {
                    start: 0.25,
                    end: 0.75,
                },
                easing: rve_scene::Easing::Linear,
            }],
        };
        let geometry = PathGeometryRef {
            source: &source,
            reveal: Some(&reveal),
            morph: None,
        };
        let mut resolved =
            ResolvedPathGeometry::new(&RendererInputs::default(), geometry, MAX_CACHE_BYTES)
                .unwrap();
        let result = resolved
            .prepare_centerline(
                "source",
                geometry,
                identity(),
                FrameSample::integer(0),
                None,
                budget(&HashSet::new()),
            )
            .unwrap();
        // This oracle has two ten-unit subpaths; reveal must not change the lattice's input.
        assert_eq!(result.polylines.len(), 2);
        assert_eq!(result.polylines[0].points, [[0.0, 0.0], [10.0, 0.0]]);
        assert_eq!(result.polylines[1].points, [[20.0, 5.0], [20.0, 15.0]]);
        assert_eq!((result.reveal.start, result.reveal.end), (0.25, 0.75));
        assert_eq!(result.control_visits, 0);
        assert!(result.capacity_bytes() >= 4 * std::mem::size_of::<[f64; 2]>());
    }

    #[test]
    fn malformed_dormant_svg_morph_target_is_resolved_before_sampling() {
        let source = source();
        let morph = rve_scene::VectorMorph {
            target: VectorSource::SvgPath {
                asset: "missing".into(),
                path_id: "path".into(),
            },
            keyframes: vec![rve_scene::VectorMorphKeyframe {
                frame: 10,
                progress: 0.0,
                easing: rve_scene::Easing::Linear,
            }],
        };
        let geometry = PathGeometryRef {
            source: &source,
            reveal: None,
            morph: Some(&morph),
        };
        assert!(matches!(
            ResolvedPathGeometry::new(&RendererInputs::default(), geometry, MAX_CACHE_BYTES),
            Err(RenderError::InputSnapshot(_))
        ));
    }

    #[test]
    fn centerline_admits_before_boil_plan_growth_and_keeps_all_phase_bits() {
        let source = source();
        let geometry = PathGeometryRef {
            source: &source,
            reveal: None,
            morph: None,
        };
        let mut resolved =
            ResolvedPathGeometry::new(&RendererInputs::default(), geometry, MAX_CACHE_BYTES)
                .unwrap();
        let modifier = rve_scene::LineBoil {
            path_id: "path".into(),
            drawing_rate_hz: rve_scene::FrameRate {
                numerator: 2,
                denominator: 1,
            },
            amplitude: [0.5, 0.5],
            seed: 7,
            point_ids: vec!["a".into(), "b".into(), "c".into(), "d".into()],
        };
        let context = BoilContext {
            modifier: &modifier,
            fps: rve_scene::FrameRate {
                numerator: 1,
                denominator: 1,
            },
            scene_seed: 1,
            visual_seed: 2,
            role: crate::vector_boil::BoilRole::Source,
        };
        let retained = HashSet::new();
        let mut denied = budget(&retained);
        denied.remaining_cache = 0;
        assert!(
            resolved
                .prepare_centerline(
                    "source",
                    geometry,
                    identity(),
                    FrameSample::integer(0),
                    Some(context),
                    denied
                )
                .is_err()
        );
        assert!(resolved.boil_plan.is_none());
        let zero = resolved
            .prepare_centerline(
                "source",
                geometry,
                identity(),
                FrameSample::integer(0),
                Some(context),
                budget(&retained),
            )
            .unwrap();
        let high = resolved
            .prepare_centerline(
                "source",
                geometry,
                identity(),
                FrameSample::integer(1 << 63),
                Some(context),
                budget(&retained),
            )
            .unwrap();
        let plan = resolved.boil_plan.as_ref().unwrap();
        assert_eq!(
            plan.state(context, FrameSample::integer(1 << 63))
                .unwrap()
                .phase,
            1_u128 << 64
        );
        // The two phases have identical low 64 bits but must produce distinct drawings.
        assert_ne!(zero.polylines, high.polylines);
        assert_eq!(high.control_visits, 4);
        assert!(Arc::ptr_eq(
            zero.boil_plan.as_ref().unwrap(),
            high.boil_plan.as_ref().unwrap()
        ));
    }
}

#[cfg(test)]
mod sparse_raster_tests {
    use super::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> PreparedFill {
        PreparedFill {
            rule: FillRule::NonZero,
            contours: vec![vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)]],
        }
    }

    fn shape(fills: Vec<PreparedFill>) -> PreparedVector {
        PreparedVector {
            fills,
            gpu_fills: None,
            normalization_work: 0,
            normalized_vertices: 0,
            bytes: 0,
            boil_plan: None,
        }
    }

    #[test]
    fn sparse_spans_preserve_holes_clipping_and_alpha_rounding() {
        // Exercise gaps within and across rows, multiple paints and stale scratch.
        let mut holes = rect(-1., 1., 6., 4.);
        holes.rule = FillRule::EvenOdd;
        holes.contours.extend(rect(1., 2., 3., 2.).contours);
        holes.contours.extend(rect(7., 1., 4., 1.).contours);
        let v = shape(vec![holes, rect(5.5, 6., 1., 1.), rect(5.5, 6., 1., 1.)]);
        let mut mask = tiny_skia::Mask::new(9, 8).unwrap();
        let mut scratch = [f32::NAN; 72];
        for _ in 0..2 {
            let bounds = raster(&v, &mut mask, &mut scratch, &mut 0).unwrap();
            assert_eq!(bounds, [0, 9, 1, 7]);
            for (i, alpha) in mask.data().iter().enumerate() {
                let (x, y) = (i % 9, i / 9);
                let expected = match (x, y) {
                    (5..=6, 6) => 192,
                    (1..=3, 2..=3) => 0,
                    (0..=4, 1..=4) | (7.., 1) => 255,
                    _ => 0,
                };
                assert_eq!(*alpha, expected, "{x},{y}");
            }
        }
        assert_eq!(
            raster(
                &shape(vec![rect(20., 1., 2., 3.)]),
                &mut mask,
                &mut scratch,
                &mut 0
            )
            .unwrap(),
            [0; 4]
        );
        assert!(mask.data().iter().all(|&v| v == 0));
    }
}
