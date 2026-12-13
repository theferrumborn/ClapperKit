//! Ordered procedural pigment deposition from bounded immutable centerline plans.

use crate::vector::{CenterlineBudget, PreparedCenterline, ResolvedPathGeometry};
use crate::vector_boil::{BoilContext, BoilPlan};
use crate::{Affine, RenderError, RendererInputs};
use rve_scene::{BrushStroke, FrameSample, VectorSource};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub(super) const TILE_SIZE: u32 = 32;
pub(super) const MAX_POTENTIAL_DABS: usize = 4096;
pub(super) const MAX_TILE_REFERENCES: usize = 1_048_576;
const MAX_CACHE_BYTES: usize = 32 * 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 256;

pub(super) struct BrushDab {
    // Affine coefficient order is a,b,c,d,tx,ty, mapping device points to a unit nib.
    pub device_to_nib: [f32; 6],
    pub pigment: [f32; 4],
}

pub(super) struct PreparedBrushGrain {
    pub device_to_local: [f32; 6],
    pub amount: f32,
    pub cell_size: f32,
    pub seed: u32,
}

pub(super) struct PreparedBrush {
    pub dabs: Vec<BrushDab>,
    pub tile_offsets: Vec<u32>,
    pub tile_indices: Vec<u32>,
    pub tiles: [u32; 2],
    pub target_size: [u32; 2],
    pub grain: PreparedBrushGrain,
    pub hardness: f32,
    pub boil_plan: Option<Arc<BoilPlan>>,
    pub(super) potential_dabs: usize,
    pub(super) control_visits: usize,
    pub(super) prepare_work: u64,
    pub(super) raster_work: u64,
}

fn map(matrix: [f32; 6], x: f32, y: f32) -> [f32; 2] {
    [
        matrix[0] * x + matrix[2] * y + matrix[4],
        matrix[1] * x + matrix[3] * y + matrix[5],
    ]
}

// Upper 24 bits and a power-of-two divisor are exactly representable in f32.
fn corner(seed: u32, x: i32, y: i32) -> f32 {
    let mut value =
        seed ^ (x as u32).wrapping_mul(0x9e37_79b9) ^ (y as u32).wrapping_mul(0x85eb_ca6b);
    value ^= value >> 16;
    value = value.wrapping_mul(0x7feb_352d);
    value ^= value >> 15;
    value = value.wrapping_mul(0x846c_a68b);
    value ^= value >> 16;
    (value >> 8) as f32 * (1.0 / 16_777_216.0)
}

impl PreparedBrushGrain {
    fn factor(&self, x: f32, y: f32) -> f32 {
        if self.amount == 0.0 {
            return 1.0;
        }
        let local = map(self.device_to_local, x, y);
        let px = local[0] / self.cell_size;
        let py = local[1] / self.cell_size;
        let bx = px.floor();
        let by = py.floor();
        // Preparation bounds every device sample and leaves a full cell for each neighbor.
        let ix = bx as i32;
        let iy = by as i32;
        let fx = px - bx;
        let fy = py - by;
        let a = corner(self.seed, ix, iy);
        let b = corner(self.seed, ix + 1, iy);
        let c = corner(self.seed, ix, iy + 1);
        let d = corner(self.seed, ix + 1, iy + 1);
        let top = a + (b - a) * fx;
        let bottom = c + (d - c) * fx;
        // Bilinear value noise is continuous across lattice edges, including negative cells.
        let noise = top + (bottom - top) * fy;
        1.0 - self.amount * noise
    }
}

impl PreparedBrush {
    pub fn capacity_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + 2 * std::mem::size_of::<usize>()
            + self.dabs.capacity() * std::mem::size_of::<BrushDab>()
            + (self.tile_offsets.capacity() + self.tile_indices.capacity())
                * std::mem::size_of::<u32>()
    }

    pub fn pixel(&self, x: u32, y: u32) -> [f32; 4] {
        if x >= self.target_size[0] || y >= self.target_size[1] {
            return [0.0; 4];
        }
        let tile = (y / TILE_SIZE * self.tiles[0] + x / TILE_SIZE) as usize;
        let start = self.tile_offsets[tile] as usize;
        let end = self.tile_offsets[tile + 1] as usize;
        if start == end {
            return [0.0; 4];
        }
        let samples = [[0.25, 0.25], [0.75, 0.25], [0.25, 0.75], [0.75, 0.75]];
        let grain = samples.map(|offset| {
            self.grain
                .factor(x as f32 + offset[0], y as f32 + offset[1])
        });
        let mut result = [0.0; 4];
        for &index in &self.tile_indices[start..end] {
            let dab = &self.dabs[index as usize];
            let mut coverage = 0.0;
            for (sample, offset) in samples.iter().enumerate() {
                let nib = map(
                    dab.device_to_nib,
                    x as f32 + offset[0],
                    y as f32 + offset[1],
                );
                let radius = (nib[0] * nib[0] + nib[1] * nib[1]).sqrt();
                let tip = if radius >= 1.0 {
                    0.0
                } else if self.hardness == 1.0 {
                    1.0
                } else {
                    ((1.0 - radius) / (1.0 - self.hardness)).clamp(0.0, 1.0)
                };
                coverage += tip * grain[sample];
            }
            let alpha = dab.pigment[3] * (coverage * 0.25);
            // Filter each dab first, then deposit in authored order; overlap is not max coverage.
            for (channel, output) in result.iter_mut().enumerate() {
                let source = if channel == 3 {
                    alpha
                } else {
                    dab.pigment[channel] * alpha
                };
                *output = source + *output * (1.0 - alpha);
            }
        }
        result
    }

    pub fn digest(&self) -> blake3::Hash {
        let mut hash = blake3::Hasher::new();
        hash.update(b"rve-procedural-brush-prepared-v1");
        for value in self.target_size.into_iter().chain(self.tiles) {
            hash.update(&value.to_le_bytes());
        }
        hash.update(&self.hardness.to_bits().to_le_bytes());
        for values in [&self.tile_offsets, &self.tile_indices] {
            hash.update(&(values.len() as u64).to_le_bytes());
            for value in values {
                hash.update(&value.to_le_bytes());
            }
        }
        hash.update(&(self.dabs.len() as u64).to_le_bytes());
        for dab in &self.dabs {
            for value in dab.device_to_nib.into_iter().chain(dab.pigment) {
                hash.update(&value.to_bits().to_le_bytes());
            }
        }
        hash.update(&self.grain.amount.to_bits().to_le_bytes());
        if self.grain.amount != 0.0 {
            for value in self.grain.device_to_local {
                hash.update(&value.to_bits().to_le_bytes());
            }
            hash.update(&self.grain.cell_size.to_bits().to_le_bytes());
            hash.update(&self.grain.seed.to_le_bytes());
        }
        hash.finalize()
    }

    #[cfg(test)]
    pub(crate) fn from_test_parts(
        dabs: Vec<BrushDab>,
        tile_offsets: Vec<u32>,
        tile_indices: Vec<u32>,
        tiles: [u32; 2],
        target_size: [u32; 2],
        grain: PreparedBrushGrain,
        hardness: f32,
    ) -> Self {
        Self {
            potential_dabs: dabs.len(),
            dabs,
            tile_offsets,
            tile_indices,
            tiles,
            target_size,
            grain,
            hardness,
            boil_plan: None,
            control_visits: 0,
            prepare_work: 0,
            raster_work: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_pigment_is_linear_source_over_and_whole_overlap_accumulates() {
        let brush = PreparedBrush::from_test_parts(
            vec![
                BrushDab {
                    device_to_nib: [0.0; 6],
                    pigment: [1.0, 0.0, 0.0, 0.5],
                },
                BrushDab {
                    device_to_nib: [0.0; 6],
                    pigment: [0.0, 0.0, 1.0, 0.5],
                },
            ],
            vec![0, 2],
            vec![0, 1],
            [1, 1],
            [1, 1],
            PreparedBrushGrain {
                device_to_local: [0.0; 6],
                amount: 0.0,
                cell_size: 1.0,
                seed: 0,
            },
            1.0,
        );
        assert_eq!(brush.pixel(0, 0), [0.25, 0.0, 0.5, 0.75]);
        let mut reverse = brush;
        reverse.tile_indices.reverse();
        assert_eq!(reverse.pixel(0, 0), [0.5, 0.0, 0.25, 0.75]);
        assert_eq!(reverse.pixel(1, 0), [0.0; 4]);
    }
}

#[derive(Clone, Copy)]
pub(super) struct BrushContext {
    pub scene_seed: u64,
    pub visual_seed: u64,
}

pub(super) struct BrushBudget<'a> {
    pub remaining: usize,
    pub retained_brushes: &'a HashSet<usize>,
    pub retained_boil_plans: &'a HashSet<usize>,
}

struct CachedBrush {
    stroke: BrushStroke,
    geometry: ResolvedPathGeometry,
    prepared: Option<(blake3::Hash, Arc<PreparedBrush>)>,
    bytes: usize,
}

#[derive(Default)]
pub(super) struct BrushCache {
    entries: HashMap<String, CachedBrush>,
    bytes: usize,
    allocated: bool,
}

fn limit() -> RenderError {
    RenderError::ResourceLimit("brush cache/preparation storage (32 MiB)")
}
fn add(values: &[usize]) -> Result<usize, RenderError> {
    values
        .iter()
        .try_fold(0usize, |sum, value| sum.checked_add(*value))
        .ok_or_else(limit)
}
fn mul(count: usize, size: usize) -> Result<usize, RenderError> {
    count.checked_mul(size).ok_or_else(limit)
}
fn work_add(total: &mut u64, value: u64) -> Result<(), RenderError> {
    *total = total
        .checked_add(value)
        .filter(|value| *value <= 1_000_000_000)
        .ok_or(RenderError::ResourceLimit(
            "brush preparation/raster work (1000000000)",
        ))?;
    Ok(())
}
fn source_storage(source: &VectorSource) -> Result<usize, RenderError> {
    match source {
        VectorSource::Inline { path } => mul(
            path.commands.len(),
            std::mem::size_of::<rve_scene::vector::PathCommand>(),
        ),
        VectorSource::SvgPath { asset, path_id } => add(&[asset.len(), path_id.len()]),
    }
}
fn stroke_storage(stroke: &BrushStroke) -> Result<usize, RenderError> {
    add(&[
        source_storage(&stroke.source)?,
        stroke.reveal.as_ref().map_or(Ok(0), |track| {
            mul(
                track.keyframes.len(),
                std::mem::size_of::<rve_scene::VectorRevealKeyframe>(),
            )
        })?,
        stroke.morph.as_ref().map_or(Ok(0), |track| {
            add(&[
                source_storage(&track.target)?,
                mul(
                    track.keyframes.len(),
                    std::mem::size_of::<rve_scene::VectorMorphKeyframe>(),
                )?,
            ])
        })?,
    ])
}
fn validate_material(stroke: &BrushStroke) -> Result<(), RenderError> {
    let maximum = rve_scene::ResourceLimits::default().max_abs_coordinate;
    if [stroke.width, stroke.spacing, stroke.grain.cell_size]
        .into_iter()
        .any(|value| !value.is_finite() || value <= 0.0 || value > maximum)
        || [
            stroke.opacity,
            stroke.pigment_variation,
            stroke.jitter,
            stroke.tip.hardness,
            stroke.grain.amount,
        ]
        .into_iter()
        .any(|value| !value.is_finite() || !(0.0..=1.0).contains(&value))
        || !stroke.tip.aspect.is_finite()
        || !(0.25..=4.0).contains(&stroke.tip.aspect)
        || !stroke.tip.angle_deg.is_finite()
        || !(-360.0..=360.0).contains(&stroke.tip.angle_deg)
    {
        return Err(crate::vector::error("invalid brush material parameters"));
    }
    Ok(())
}

fn state_hash(
    stroke: &BrushStroke,
    key: &str,
    affine: Affine,
    sample: FrameSample,
    boil: Option<BoilContext<'_>>,
    context: BrushContext,
    target_size: [u32; 2],
) -> Result<blake3::Hash, RenderError> {
    let geometry = stroke.path_geometry();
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
    let mut hash = blake3::Hasher::new();
    hash.update(b"rve-brush-effective-state-v1");
    for value in [
        affine.a,
        affine.b,
        affine.c,
        affine.d,
        affine.x,
        affine.y,
        reveal.start,
        reveal.end,
        morph,
    ] {
        hash.update(&value.to_bits().to_le_bytes());
    }
    for value in target_size {
        hash.update(&value.to_le_bytes());
    }
    if stroke.jitter != 0.0 || stroke.pigment_variation != 0.0 || stroke.grain.amount != 0.0 {
        hash.update(&random_base(key, stroke.seed, context).finalize().as_bytes()[..]);
    }
    hash.update(&[u8::from(boil.is_some())]);
    if let Some(boil) = boil {
        // Admission includes dormant bindings/rates; phase uses all 128 bits, never a raw frame.
        boil.modifier
            .validate_parameters(&rve_scene::ResourceLimits::default())
            .map_err(crate::vector::error)?;
        hash.update(crate::vector_boil::admission_signature(boil, key).as_bytes());
        if boil.modifier.is_active() {
            let phase = boil
                .fps
                .sample_ticks_floor_rational(sample, boil.modifier.drawing_rate_hz)
                .map_err(crate::vector::error)?;
            hash.update(&phase.to_le_bytes());
        }
    }
    Ok(hash.finalize())
}

impl BrushCache {
    // Cleared HashMaps retain buckets; reserve ownership headroom after the first allocation too.
    pub fn is_empty(&self) -> bool {
        !self.allocated
    }

    fn control_bytes() -> Result<usize, RenderError> {
        mul(
            2 * MAX_CACHE_ENTRIES,
            std::mem::size_of::<(String, CachedBrush)>() + 16,
        )
    }
    fn make_room(&mut self, local: usize, extra: usize) -> Result<(), RenderError> {
        let peak = add(&[local, extra, Self::control_bytes()?])?;
        if peak > MAX_CACHE_BYTES {
            return Err(limit());
        }
        if self
            .bytes
            .checked_add(peak)
            .is_none_or(|bytes| bytes > MAX_CACHE_BYTES)
        {
            self.entries.clear();
            self.bytes = 0;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn get(
        &mut self,
        inputs: &RendererInputs,
        key: &str,
        stroke: &BrushStroke,
        affine: Affine,
        sample: FrameSample,
        boil: Option<BoilContext<'_>>,
        context: BrushContext,
        target_size: [u32; 2],
        budget: BrushBudget<'_>,
    ) -> Result<Arc<PreparedBrush>, RenderError> {
        validate_material(stroke)?;
        if target_size.contains(&0) {
            return Err(RenderError::InvalidGeometry);
        }
        let state = state_hash(stroke, key, affine, sample, boil, context, target_size)?;
        if let Some(entry) = self
            .entries
            .get(key)
            .filter(|entry| &entry.stroke == stroke)
            && let Some((old, prepared)) = &entry.prepared
            && *old == state
        {
            check_prepared_budget(prepared, &budget)?;
            return Ok(Arc::clone(prepared));
        }
        let old = self.entries.remove(key);
        if let Some(old) = &old {
            self.bytes = self.bytes.checked_sub(old.bytes).ok_or_else(limit)?;
        }
        let mut entry = if let Some(mut old) = old.filter(|entry| &entry.stroke == stroke) {
            // Release this cache's old instant before compiler/scratch growth; external Arcs remain
            // charged by prepared-frame identity, even if this entry is replaced or evicted.
            old.prepared = None;
            old.bytes = entry_storage(&old, key.len())?;
            old
        } else {
            let own = add(&[
                std::mem::size_of::<CachedBrush>(),
                key.len(),
                stroke_storage(stroke)?,
            ])?;
            let resolution = ResolvedPathGeometry::reservation(stroke.path_geometry())?;
            self.make_room(own, resolution)?;
            if add(&[own, resolution])? > budget.remaining {
                return Err(limit());
            }
            let geometry = ResolvedPathGeometry::new(
                inputs,
                stroke.path_geometry(),
                (MAX_CACHE_BYTES - self.bytes - own - Self::control_bytes()?)
                    .min(budget.remaining - own),
            )?;
            let mut entry = CachedBrush {
                stroke: stroke.clone(),
                geometry,
                prepared: None,
                bytes: 0,
            };
            entry.bytes = entry_storage(&entry, key.len())?;
            entry
        };
        self.make_room(entry.bytes, 0)?;
        let prepare = |entry: &mut CachedBrush, free: usize| {
            entry.geometry.prepare_centerline(
                key,
                stroke.path_geometry(),
                affine,
                sample,
                boil,
                CenterlineBudget {
                    remaining_cache: free,
                    remaining_prepared: budget.remaining.saturating_sub(entry.bytes),
                    retained_boil_plans: budget.retained_boil_plans,
                },
            )
        };
        let free = MAX_CACHE_BYTES - self.bytes - entry.bytes - Self::control_bytes()?;
        let centerline = match prepare(&mut entry, free) {
            Err(RenderError::ResourceLimit("brush centerline temporary storage"))
                if !self.entries.is_empty() =>
            {
                self.entries.clear();
                self.bytes = 0;
                let free = MAX_CACHE_BYTES - entry.bytes - Self::control_bytes()?;
                prepare(&mut entry, free)?
            }
            result => result?,
        };
        entry.bytes = entry_storage(&entry, key.len())?;
        let centerline_bytes = centerline.capacity_bytes();
        let plan_bytes =
            unretained_plan_bytes(centerline.boil_plan.as_ref(), budget.retained_boil_plans);
        let prepared = prepare_brush(
            stroke,
            key,
            affine,
            context,
            target_size,
            &centerline,
            |bytes| {
                self.make_room(entry.bytes, add(&[centerline_bytes, bytes])?)?;
                if add(&[centerline_bytes, plan_bytes, bytes])? > budget.remaining {
                    return Err(limit());
                }
                Ok(())
            },
        )?;
        drop(centerline);
        let prepared = Arc::new(prepared);
        check_prepared_budget(&prepared, &budget)?;
        entry.prepared = Some((state, Arc::clone(&prepared)));
        entry.bytes = entry_storage(&entry, key.len())?;
        self.make_room(entry.bytes, 0)?;
        if self.entries.len() >= MAX_CACHE_ENTRIES {
            self.entries.clear();
            self.bytes = 0;
        }
        self.bytes = add(&[self.bytes, entry.bytes])?;
        self.entries.insert(key.to_owned(), entry);
        self.allocated = true;
        Ok(prepared)
    }
}

fn entry_storage(entry: &CachedBrush, key_bytes: usize) -> Result<usize, RenderError> {
    add(&[
        std::mem::size_of::<CachedBrush>(),
        key_bytes,
        stroke_capacity(&entry.stroke)?,
        entry.geometry.capacity_bytes(),
        entry
            .prepared
            .as_ref()
            .map_or(0, |(_, prepared)| prepared.capacity_bytes()),
    ])
}
fn source_capacity(source: &VectorSource) -> Result<usize, RenderError> {
    match source {
        VectorSource::Inline { path } => mul(
            path.commands.capacity(),
            std::mem::size_of::<rve_scene::vector::PathCommand>(),
        ),
        VectorSource::SvgPath { asset, path_id } => add(&[asset.capacity(), path_id.capacity()]),
    }
}
fn stroke_capacity(stroke: &BrushStroke) -> Result<usize, RenderError> {
    add(&[
        source_capacity(&stroke.source)?,
        stroke.reveal.as_ref().map_or(Ok(0), |track| {
            mul(
                track.keyframes.capacity(),
                std::mem::size_of::<rve_scene::VectorRevealKeyframe>(),
            )
        })?,
        stroke.morph.as_ref().map_or(Ok(0), |track| {
            add(&[
                source_capacity(&track.target)?,
                mul(
                    track.keyframes.capacity(),
                    std::mem::size_of::<rve_scene::VectorMorphKeyframe>(),
                )?,
            ])
        })?,
    ])
}

fn unretained_plan_bytes(plan: Option<&Arc<BoilPlan>>, retained: &HashSet<usize>) -> usize {
    plan.filter(|plan| !retained.contains(&(Arc::as_ptr(plan) as usize)))
        .map_or(0, |plan| plan.capacity_bytes())
}
fn check_prepared_budget(
    prepared: &Arc<PreparedBrush>,
    budget: &BrushBudget<'_>,
) -> Result<(), RenderError> {
    let bytes = if budget
        .retained_brushes
        .contains(&(Arc::as_ptr(prepared) as usize))
    {
        0
    } else {
        prepared.capacity_bytes()
    };
    if add(&[
        bytes,
        unretained_plan_bytes(prepared.boil_plan.as_ref(), budget.retained_boil_plans),
    ])? > budget.remaining
    {
        return Err(limit());
    }
    Ok(())
}

fn random_base(key: &str, seed: u64, context: BrushContext) -> blake3::Hasher {
    let mut hash = blake3::Hasher::new();
    hash.update(b"rve-brush-random-v1");
    hash.update(&context.scene_seed.to_le_bytes());
    hash.update(&context.visual_seed.to_le_bytes());
    hash.update(&seed.to_le_bytes());
    hash.update(&(key.len() as u64).to_le_bytes());
    hash.update(key.as_bytes());
    hash
}
fn random_unit(base: &blake3::Hasher, subpath: usize, ordinal: usize, channel: u8) -> f64 {
    let mut hash = base.clone();
    hash.update(b"dab");
    hash.update(&(subpath as u64).to_le_bytes());
    hash.update(&(ordinal as u64).to_le_bytes());
    hash.update(&[channel]);
    let digest = hash.finalize();
    let word = u64::from_le_bytes(digest.as_bytes()[..8].try_into().expect("fixed hash word"));
    (word >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0)
}

fn inverse(affine: Affine) -> Result<[f64; 6], RenderError> {
    let determinant = affine.a * affine.d - affine.b * affine.c;
    if !determinant.is_finite() || determinant == 0.0 {
        return Err(RenderError::InvalidGeometry);
    }
    let inverse = [
        affine.d / determinant,
        -affine.b / determinant,
        -affine.c / determinant,
        affine.a / determinant,
        (affine.c * affine.y - affine.d * affine.x) / determinant,
        (affine.b * affine.x - affine.a * affine.y) / determinant,
    ];
    if inverse.iter().any(|value| !value.is_finite()) {
        return Err(RenderError::InvalidGeometry);
    }
    Ok(inverse)
}
fn rounded(values: [f64; 6]) -> Result<[f32; 6], RenderError> {
    let values = values.map(|value| {
        let value = value as f32;
        if value == 0.0 { 0.0 } else { value }
    });
    if values.iter().any(|value| !value.is_finite()) {
        return Err(RenderError::InvalidGeometry);
    }
    Ok(values)
}
fn grain(
    stroke: &BrushStroke,
    inverse: [f64; 6],
    base: &blake3::Hasher,
    target: [u32; 2],
) -> Result<PreparedBrushGrain, RenderError> {
    if stroke.grain.amount == 0.0 {
        return Ok(PreparedBrushGrain {
            device_to_local: [0.0; 6],
            amount: 0.0,
            cell_size: 1.0,
            seed: 0,
        });
    }
    let matrix = rounded(inverse)?;
    let cell_size = stroke.grain.cell_size as f32;
    if !cell_size.is_finite() || cell_size <= 0.0 {
        return Err(RenderError::InvalidGeometry);
    }
    for [a, c, tx] in [
        [matrix[0], matrix[2], matrix[4]],
        [matrix[1], matrix[3], matrix[5]],
    ] {
        // The whole output domain includes tile padding and outside-nib grain samples.
        let bound = (f64::from(a).abs() * (f64::from(target[0] as f32) + 1.0)
            + f64::from(c).abs() * (f64::from(target[1] as f32) + 1.0)
            + f64::from(tx).abs())
            / f64::from(cell_size);
        if !bound.is_finite() || bound > 1_048_574.0 {
            return Err(crate::vector::error(
                "brush grain coordinates exceed signed lattice range",
            ));
        }
    }
    let mut hash = base.clone();
    hash.update(b"grain");
    let seed = u32::from_le_bytes(
        hash.finalize().as_bytes()[..4]
            .try_into()
            .expect("fixed hash word"),
    );
    Ok(PreparedBrushGrain {
        device_to_local: matrix,
        amount: stroke.grain.amount as f32,
        cell_size,
        seed,
    })
}

fn nib_matrix(
    inverse: [f64; 6],
    point: [f64; 2],
    tangent: [f64; 2],
    stroke: &BrushStroke,
) -> Result<[f32; 6], RenderError> {
    let angle = tangent[1].atan2(tangent[0]) + stroke.tip.angle_deg.to_radians();
    let (sin, cos) = angle.sin_cos();
    let rx = stroke.width * 0.5 * stroke.tip.aspect;
    let ry = stroke.width * 0.5;
    let [a, b, c, d, tx, ty] = inverse;
    let matrix = rounded([
        (cos * a + sin * b) / rx,
        (-sin * a + cos * b) / ry,
        (cos * c + sin * d) / rx,
        (-sin * c + cos * d) / ry,
        (cos * (tx - point[0]) + sin * (ty - point[1])) / rx,
        (-sin * (tx - point[0]) + cos * (ty - point[1])) / ry,
    ])?;
    let determinant =
        f64::from(matrix[0]) * f64::from(matrix[3]) - f64::from(matrix[1]) * f64::from(matrix[2]);
    if !determinant.is_finite() || determinant == 0.0 {
        return Err(RenderError::InvalidGeometry);
    }
    Ok(matrix)
}

fn dab_bounds(matrix: [f32; 6], target: [u32; 2]) -> Result<[u32; 4], RenderError> {
    let [a, b, c, d, tx, ty] = matrix.map(f64::from);
    let determinant = a * d - b * c;
    if !determinant.is_finite() || determinant == 0.0 {
        return Err(RenderError::InvalidGeometry);
    }
    // Bound the actual rounded kernel evaluation, then invert its enlarged nib rectangle.
    // gamma(3) covers each term's multiplication/addition path in a three-term affine row.
    let unit = 1.0 / 16_777_216.0;
    let gamma = 3.0 * unit / (1.0 - 3.0 * unit);
    let w = f64::from(target[0] as f32) + 1.0;
    let h = f64::from(target[1] as f32) + 1.0;
    let nx = 1.0 + gamma * (a.abs() * w + c.abs() * h + tx.abs()) + 1e-6;
    let ny = 1.0 + gamma * (b.abs() * w + d.abs() * h + ty.abs()) + 1e-6;
    let center = [
        (c * ty - d * tx) / determinant,
        (b * tx - a * ty) / determinant,
    ];
    let extent = [
        (d.abs() * nx + c.abs() * ny) / determinant.abs() + 1.0,
        (b.abs() * nx + a.abs() * ny) / determinant.abs() + 1.0,
    ];
    if center
        .into_iter()
        .chain(extent)
        .any(|value| !value.is_finite())
    {
        return Err(RenderError::InvalidGeometry);
    }
    Ok([
        (center[0] - extent[0])
            .floor()
            .clamp(0.0, f64::from(target[0])) as u32,
        (center[1] - extent[1])
            .floor()
            .clamp(0.0, f64::from(target[1])) as u32,
        (center[0] + extent[0])
            .ceil()
            .clamp(0.0, f64::from(target[0])) as u32,
        (center[1] + extent[1])
            .ceil()
            .clamp(0.0, f64::from(target[1])) as u32,
    ])
}
fn tile_rect(bounds: [u32; 4]) -> Option<[u32; 4]> {
    (bounds[0] < bounds[2] && bounds[1] < bounds[3]).then(|| {
        [
            bounds[0] / TILE_SIZE,
            bounds[1] / TILE_SIZE,
            (bounds[2] - 1) / TILE_SIZE + 1,
            (bounds[3] - 1) / TILE_SIZE + 1,
        ]
    })
}

fn path_length(line: &rve_scene::vector::Polyline) -> Result<f64, RenderError> {
    let mut length = 0.0;
    for pair in line.points.windows(2) {
        length += (pair[1][0] - pair[0][0]).hypot(pair[1][1] - pair[0][1]);
        if !length.is_finite() {
            return Err(RenderError::InvalidGeometry);
        }
    }
    Ok(length)
}
fn dab_count(length: f64, closed: bool, spacing: f64) -> Result<usize, RenderError> {
    if length == 0.0 {
        return Ok(0);
    }
    if !length.is_finite() || length < 0.0 || !spacing.is_finite() || spacing <= 0.0 {
        return Err(RenderError::InvalidGeometry);
    }
    // Division can round across an integer even when ordinal*spacing equals the endpoint.
    // Test the exact represented lattice used below, with one bounded sentinel for admission.
    for ordinal in 0..=MAX_POTENTIAL_DABS {
        let distance = ordinal as f64 * spacing;
        if if closed {
            distance >= length
        } else {
            distance > length
        } {
            return Ok(ordinal);
        }
    }
    Err(RenderError::ResourceLimit(
        "brush potential dabs (4096 per stroke)",
    ))
}

#[allow(clippy::too_many_arguments)]
fn prepare_brush(
    stroke: &BrushStroke,
    key: &str,
    affine: Affine,
    context: BrushContext,
    target: [u32; 2],
    centerline: &PreparedCenterline,
    mut admit: impl FnMut(usize) -> Result<(), RenderError>,
) -> Result<PreparedBrush, RenderError> {
    let mut potential = 0usize;
    let mut total_length = 0.0;
    let mut prepare_work = centerline.flatten_work as u64;
    for line in &centerline.polylines {
        let length = path_length(line)?;
        work_add(
            &mut prepare_work,
            (line.points.len() as u64)
                .checked_mul(4)
                .ok_or_else(limit)?,
        )?;
        potential = potential
            .checked_add(dab_count(length, line.closed, stroke.spacing)?)
            .filter(|count| *count <= MAX_POTENTIAL_DABS)
            .ok_or(RenderError::ResourceLimit(
                "brush potential dabs (4096 per stroke)",
            ))?;
        total_length += length;
        if !total_length.is_finite() {
            return Err(RenderError::InvalidGeometry);
        }
    }
    if total_length <= 0.0 {
        return Err(crate::vector::error(
            "brush requires a positive-length path",
        ));
    }
    let tiles = [target[0].div_ceil(TILE_SIZE), target[1].div_ceil(TILE_SIZE)];
    let tile_count = mul(tiles[0] as usize, tiles[1] as usize)?;
    let dab_bytes = mul(potential, std::mem::size_of::<BrushDab>())?;
    let bounds_bytes = mul(potential, std::mem::size_of::<[u32; 4]>())?;
    let counts_bytes = mul(tile_count, std::mem::size_of::<u32>())?;
    let offsets_bytes = mul(
        tile_count.checked_add(1).ok_or_else(limit)?,
        std::mem::size_of::<u32>(),
    )?;
    let fixed = add(&[
        std::mem::size_of::<PreparedBrush>(),
        2 * std::mem::size_of::<usize>(),
        dab_bytes,
        offsets_bytes,
    ])?;
    let scratch = add(&[bounds_bytes, counts_bytes])?;
    admit(add(&[fixed, scratch])?)?;
    let base = random_base(key, stroke.seed, context);
    let inverse = inverse(affine)?;
    let grain = grain(stroke, inverse, &base, target)?;
    let mut dabs = Vec::with_capacity(potential);
    let mut bounds = Vec::with_capacity(potential);
    let mut counts = vec![0_u32; tile_count];
    let mut references = 0usize;
    let mut global_start = 0.0;
    for (subpath, line) in centerline.polylines.iter().enumerate() {
        let length = path_length(line)?;
        let count = dab_count(length, line.closed, stroke.spacing)?;
        let mut segment = 0usize;
        let mut segment_start = 0.0;
        for ordinal in 0..count {
            let distance = (ordinal as f64 * stroke.spacing).min(length);
            // Carry distance across corners; Move boundaries begin a new, independent lattice.
            let segment_length = loop {
                let pair = line
                    .points
                    .get(segment..segment + 2)
                    .ok_or(RenderError::InvalidGeometry)?;
                let segment_length = (pair[1][0] - pair[0][0]).hypot(pair[1][1] - pair[0][1]);
                if segment_length > 0.0 && distance <= segment_start + segment_length {
                    break segment_length;
                }
                segment_start += segment_length;
                segment += 1;
            };
            let a = line.points[segment];
            let b = line.points[segment + 1];
            let t = ((distance - segment_start) / segment_length).clamp(0.0, 1.0);
            let mut point = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            if stroke.jitter != 0.0 {
                for (axis, value) in point.iter_mut().enumerate() {
                    *value += (random_unit(&base, subpath, ordinal, axis as u8) * 2.0 - 1.0)
                        * stroke.width
                        * stroke.jitter;
                }
            }
            let matrix = nib_matrix(inverse, point, [b[0] - a[0], b[1] - a[1]], stroke)?;
            let bounds_one = dab_bounds(matrix, target)?;
            let mut pigment = [1.0_f32; 4];
            if stroke.pigment_variation != 0.0 {
                for (channel, value) in pigment[..3].iter_mut().enumerate() {
                    *value = (1.0
                        - stroke.pigment_variation
                            * random_unit(&base, subpath, ordinal, channel as u8 + 2))
                        as f32;
                }
            }
            pigment[3] = stroke.opacity as f32;
            work_add(&mut prepare_work, 1024)?;
            let normalized = (global_start + distance) / total_length;
            let visible = centerline.reveal.start < centerline.reveal.end
                && normalized >= centerline.reveal.start
                && normalized <= centerline.reveal.end;
            // All potential matrices/randomness/bounds are validated before either visibility filter.
            if !visible {
                continue;
            }
            let Some(rect) = tile_rect(bounds_one) else {
                continue;
            };
            let candidate_refs = mul((rect[2] - rect[0]) as usize, (rect[3] - rect[1]) as usize)?;
            references = references
                .checked_add(candidate_refs)
                .filter(|count| *count <= MAX_TILE_REFERENCES)
                .ok_or(RenderError::ResourceLimit(
                    "brush tile references (1048576)",
                ))?;
            for y in rect[1]..rect[3] {
                for x in rect[0]..rect[2] {
                    let index = (y as usize) * tiles[0] as usize + x as usize;
                    counts[index] = counts[index].checked_add(1).ok_or_else(limit)?;
                }
            }
            dabs.push(BrushDab {
                device_to_nib: matrix,
                pigment,
            });
            bounds.push(rect);
        }
        global_start += length;
    }
    work_add(
        &mut prepare_work,
        (references as u64).checked_mul(4).ok_or_else(limit)?,
    )?;
    work_add(
        &mut prepare_work,
        (tile_count as u64).checked_mul(4).ok_or_else(limit)?,
    )?;
    let indices_bytes = mul(references, std::mem::size_of::<u32>())?;
    admit(add(&[fixed, scratch, indices_bytes])?)?;
    let mut offsets = Vec::with_capacity(tile_count + 1);
    offsets.push(0_u32);
    let mut raster_work = u64::from(target[0])
        .checked_mul(u64::from(target[1]))
        .and_then(|pixels| pixels.checked_mul(32))
        .filter(|work| *work <= 1_000_000_000)
        .ok_or_else(limit)?;
    let mut sum = 0_u32;
    for (index, count) in counts.iter_mut().enumerate() {
        let x = index % tiles[0] as usize;
        let y = index / tiles[0] as usize;
        let pixels = u64::from((target[0] - x as u32 * TILE_SIZE).min(TILE_SIZE))
            * u64::from((target[1] - y as u32 * TILE_SIZE).min(TILE_SIZE));
        work_add(
            &mut raster_work,
            pixels
                .checked_mul(u64::from(*count))
                .and_then(|work| work.checked_mul(4 * 64))
                .ok_or_else(limit)?,
        )?;
        if *count != 0 && grain.amount != 0.0 {
            work_add(&mut raster_work, pixels.checked_mul(512).ok_or_else(limit)?)?;
        }
        let next = sum.checked_add(*count).ok_or_else(limit)?;
        *count = sum;
        sum = next;
        offsets.push(sum);
    }
    let mut indices = vec![0_u32; references];
    // Fill by dab ordinal, so every CSR tile retains the authored deposition order.
    for (index, rect) in bounds.iter().enumerate() {
        for y in rect[1]..rect[3] {
            for x in rect[0]..rect[2] {
                let tile = y as usize * tiles[0] as usize + x as usize;
                indices[counts[tile] as usize] = index as u32;
                counts[tile] += 1;
            }
        }
    }
    let prepared = PreparedBrush {
        dabs,
        tile_offsets: offsets,
        tile_indices: indices,
        tiles,
        target_size: target,
        grain,
        hardness: stroke.tip.hardness as f32,
        boil_plan: centerline.boil_plan.clone(),
        potential_dabs: potential,
        control_visits: centerline.control_visits,
        prepare_work,
        raster_work,
    };
    // Check actual allocator capacities too; fixed-size reservations avoid implicit Vec growth.
    admit(add(&[
        prepared.capacity_bytes(),
        bounds.capacity() * std::mem::size_of::<[u32; 4]>(),
        counts.capacity() * std::mem::size_of::<u32>(),
    ])?)?;
    Ok(prepared)
}

#[cfg(test)]
mod preparation_tests {
    use super::*;
    use rve_scene::vector::{FillRule, PathCommand, Polyline, RevealRange, VectorPath};

    #[test]
    fn represented_lattice_endpoint_membership_does_not_use_rounded_division() {
        let closed_spacing = 2.8934627063525583e-8;
        let closed_length = 3.0 * closed_spacing;
        assert!(closed_length / closed_spacing > 3.0);
        assert_eq!(dab_count(closed_length, true, closed_spacing).unwrap(), 3);
        // Power-of-two scaling keeps the arithmetic adversary within authored coordinate bounds.
        let open_spacing = 90712863.24306759 / 1024.0;
        let open_length = 3.0 * open_spacing;
        assert!(open_length / open_spacing < 3.0);
        assert_eq!(dab_count(open_length, false, open_spacing).unwrap(), 4);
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
    fn stroke() -> BrushStroke {
        BrushStroke {
            source: VectorSource::Inline {
                path: VectorPath {
                    fill_rule: FillRule::NonZero,
                    commands: vec![
                        PathCommand::Move { to: [10.0, 10.0] },
                        PathCommand::Line { to: [28.0, 10.0] },
                    ],
                },
            },
            reveal: None,
            morph: None,
            width: 2.0,
            spacing: 6.0,
            tip: rve_scene::BrushTip {
                aspect: 1.0,
                angle_deg: 0.0,
                hardness: 1.0,
            },
            opacity: 0.5,
            pigment_variation: 0.0,
            jitter: 0.0,
            grain: rve_scene::BrushGrain {
                amount: 0.0,
                cell_size: 1.0,
            },
            seed: 1,
        }
    }
    fn line(points: &[[f64; 2]], closed: bool) -> Polyline {
        Polyline {
            points: points.to_vec(),
            closed,
        }
    }
    fn centerline(polylines: Vec<Polyline>, reveal: RevealRange) -> PreparedCenterline {
        PreparedCenterline {
            polylines,
            reveal,
            boil_plan: None,
            control_visits: 0,
            flatten_work: 0,
        }
    }
    fn build(stroke: &BrushStroke, centerline: &PreparedCenterline) -> PreparedBrush {
        prepare_brush(
            stroke,
            "owner/source",
            identity(),
            BrushContext {
                scene_seed: 2,
                visual_seed: 3,
            },
            [64, 64],
            centerline,
            |_| Ok(()),
        )
        .unwrap()
    }
    fn center(dab: &BrushDab) -> [f64; 2] {
        let [a, b, c, d, tx, ty] = dab.device_to_nib.map(f64::from);
        let determinant = a * d - b * c;
        [
            (c * ty - d * tx) / determinant,
            (b * tx - a * ty) / determinant,
        ]
    }
    fn assert_point(actual: [f64; 2], expected: [f64; 2]) {
        assert!(
            (actual[0] - expected[0]).abs() < 1e-5 && (actual[1] - expected[1]).abs() < 1e-5,
            "actual={actual:?}, expected={expected:?}"
        );
    }

    #[test]
    fn arc_lattice_carries_corner_residual_and_resets_at_move() {
        let geometry = centerline(
            vec![
                line(&[[10.0, 10.0], [14.0, 10.0], [14.0, 18.0]], false),
                line(&[[30.0, 10.0], [37.0, 10.0]], false),
            ],
            RevealRange::default(),
        );
        let prepared = build(&stroke(), &geometry);
        assert_eq!(prepared.potential_dabs, 5);
        for (dab, expected) in prepared.dabs.iter().zip([
            [10.0, 10.0],
            [14.0, 12.0],
            [14.0, 18.0],
            [30.0, 10.0],
            [36.0, 10.0],
        ]) {
            assert_point(center(dab), expected);
        }
        for window in prepared.tile_offsets.windows(2) {
            assert!(
                prepared.tile_indices[window[0] as usize..window[1] as usize]
                    .windows(2)
                    .all(|pair| pair[0] < pair[1])
            );
        }
    }

    #[test]
    fn closed_seam_deposits_once_and_zero_subpaths_do_not_add_dabs() {
        let geometry = centerline(
            vec![
                line(&[[2.0, 2.0], [2.0, 2.0]], false),
                line(
                    &[
                        [10.0, 10.0],
                        [16.0, 10.0],
                        [16.0, 16.0],
                        [10.0, 16.0],
                        [10.0, 10.0],
                    ],
                    true,
                ),
            ],
            RevealRange::default(),
        );
        let prepared = build(&stroke(), &geometry);
        assert_eq!(prepared.potential_dabs, 4);
        for (dab, expected) in
            prepared
                .dabs
                .iter()
                .zip([[10.0, 10.0], [16.0, 10.0], [16.0, 16.0], [10.0, 16.0]])
        {
            assert_point(center(dab), expected);
        }
    }

    #[test]
    fn reveal_selects_original_random_dabs_without_new_boundary_dabs() {
        let mut stroke = stroke();
        stroke.spacing = 3.0;
        stroke.jitter = 0.2;
        stroke.pigment_variation = 0.5;
        let points = [[10.0, 10.0], [28.0, 10.0]];
        let full = build(
            &stroke,
            &centerline(vec![line(&points, false)], RevealRange::default()),
        );
        let revealed = build(
            &stroke,
            &centerline(
                vec![line(&points, false)],
                RevealRange {
                    start: 0.25,
                    end: 0.75,
                },
            ),
        );
        assert_eq!(full.potential_dabs, 7);
        assert_eq!(revealed.potential_dabs, 7);
        assert_eq!(revealed.dabs.len(), 3);
        for (actual, expected) in revealed.dabs.iter().zip(&full.dabs[2..5]) {
            assert_eq!(actual.device_to_nib, expected.device_to_nib);
            assert_eq!(actual.pigment, expected.pigment);
        }
    }

    #[test]
    fn full_potential_limit_precedes_empty_reveal_and_offscreen_culling() {
        let mut stroke = stroke();
        stroke.spacing = 1.0;
        let empty = RevealRange {
            start: 0.0,
            end: 0.0,
        };
        let accepted = build(
            &stroke,
            &centerline(vec![line(&[[100.0, 10.0], [4195.0, 10.0]], false)], empty),
        );
        assert_eq!(accepted.potential_dabs, 4096);
        assert!(accepted.dabs.is_empty());
        assert_eq!(accepted.raster_work, 64 * 64 * 32);
        let excessive = centerline(vec![line(&[[100.0, 10.0], [4196.0, 10.0]], false)], empty);
        assert!(matches!(
            prepare_brush(
                &stroke,
                "key",
                identity(),
                BrushContext {
                    scene_seed: 0,
                    visual_seed: 0
                },
                [64, 64],
                &excessive,
                |_| Ok(())
            ),
            Err(RenderError::ResourceLimit(_))
        ));
        let point = centerline(vec![line(&[[5.0, 5.0]], false)], empty);
        assert!(
            prepare_brush(
                &stroke,
                "key",
                identity(),
                BrushContext {
                    scene_seed: 0,
                    visual_seed: 0
                },
                [64, 64],
                &point,
                |_| Ok(())
            )
            .is_err()
        );
    }

    #[test]
    fn cache_static_identity_ignores_raw_frame_and_inactive_seed_and_grain_cell() {
        let mut cache = BrushCache::default();
        let inputs = RendererInputs::default();
        let retained = HashSet::new();
        let budget = || BrushBudget {
            remaining: 128 * 1024 * 1024,
            retained_brushes: &retained,
            retained_boil_plans: &retained,
        };
        let context = BrushContext {
            scene_seed: 2,
            visual_seed: 3,
        };
        let mut stroke = stroke();
        assert!(cache.is_empty());
        let a = cache
            .get(
                &inputs,
                "owner/source",
                &stroke,
                identity(),
                FrameSample::integer(0),
                None,
                context,
                [64, 64],
                budget(),
            )
            .unwrap();
        let b = cache
            .get(
                &inputs,
                "owner/source",
                &stroke,
                identity(),
                FrameSample::integer(1 << 63),
                None,
                context,
                [64, 64],
                budget(),
            )
            .unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        assert!(!cache.is_empty());
        stroke.seed = 999;
        stroke.grain.cell_size = 1e-100;
        let c = cache
            .get(
                &inputs,
                "owner/source",
                &stroke,
                identity(),
                FrameSample::integer(1),
                None,
                BrushContext {
                    scene_seed: 99,
                    visual_seed: 88,
                },
                [64, 64],
                budget(),
            )
            .unwrap();
        assert_eq!(a.digest(), c.digest());
        cache.entries.clear();
        cache.bytes = 0;
        assert!(!cache.is_empty());
    }

    #[test]
    fn scratch_admission_and_whole_output_grain_range_are_enforced() {
        let stroke = stroke();
        let geometry = centerline(
            vec![line(&[[10.0, 10.0], [28.0, 10.0]], false)],
            RevealRange::default(),
        );
        let mut calls = 0;
        let result = prepare_brush(
            &stroke,
            "key",
            identity(),
            BrushContext {
                scene_seed: 0,
                visual_seed: 0,
            },
            [64, 64],
            &geometry,
            |_| {
                calls += 1;
                Err(limit())
            },
        );
        assert!(result.is_err());
        assert_eq!(calls, 1);
        let mut textured = stroke;
        textured.grain.amount = 0.5;
        textured.grain.cell_size = 1e-8;
        assert!(
            prepare_brush(
                &textured,
                "key",
                identity(),
                BrushContext {
                    scene_seed: 0,
                    visual_seed: 0
                },
                [64, 64],
                &geometry,
                |_| Ok(())
            )
            .is_err()
        );
    }

    #[test]
    fn rounded_matrix_bounds_enclose_transformed_coverage_under_reflection() {
        let mut stroke = stroke();
        stroke.width = 12.0;
        stroke.tip.aspect = 4.0;
        stroke.tip.angle_deg = 27.0;
        let affine = Affine {
            a: -1.3,
            b: 0.7,
            c: 0.4,
            d: 0.8,
            x: 38.0,
            y: 3.0,
        };
        let matrix =
            nib_matrix(inverse(affine).unwrap(), [10.0, 12.0], [1.0, 0.0], &stroke).unwrap();
        let bounds = dab_bounds(matrix, [96, 96]).unwrap();
        for y in 0..96 {
            for x in 0..96 {
                for [dx, dy] in [[0.25, 0.25], [0.75, 0.25], [0.25, 0.75], [0.75, 0.75]] {
                    let nib = map(matrix, x as f32 + dx, y as f32 + dy);
                    if nib[0] * nib[0] + nib[1] * nib[1] < 1.0 {
                        assert!(x >= bounds[0] && x < bounds[2] && y >= bounds[1] && y < bounds[3]);
                    }
                }
            }
        }
    }
}
